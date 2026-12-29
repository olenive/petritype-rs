//! What [`build`](NetBuilder::build) checks a net's declarations for,
//! in the order its docs give, and the net it makes of them.

use std::collections::HashSet;

use crate::amount_arcs::{AmountArcDoes, DeclaredAmount};
use crate::arc::{ArcKind, Count, Does};
use crate::erased::RoutingProblem;
use crate::error::{BuildError, FunctionRefusal, FunctionUse, Named, NetError};
use crate::filter::{Comparison, Filter};
use crate::guard::GuardInfo;
use crate::ids::{FiringId, PlaceId, TransitionId};
use crate::index::KeyIndex;
use crate::nested::forget_inner_events;
use crate::net::Net;
use crate::place::{PlaceSlot, Window};
use crate::priority::PriorityInfo;
use crate::transition::{Amount, ArgSource, Batch, TransitionSlot};

use super::cycles::Node;
use super::{DuplicateKey, GroupProblem, NetBuilder};

impl NetBuilder {
    /// Resolves each transition's tries, wait between tries and
    /// switched-off-when-failed, its own, else the net's, else the default,
    /// each on its own, and refuses what cannot be: 0 tries, a wait on a
    /// transition of 1 try or on a net none of whose transitions has more,
    /// and a wait that cannot be one.
    fn resolve_tries(&mut self) -> Result<(), BuildError> {
        if self.tries == Some(0) {
            return Err(BuildError::InvalidTries {
                transition: None,
                tries: 0,
            });
        }
        if let Some(slot) = self.transitions.iter().find(|slot| slot.tries == Some(0)) {
            return Err(BuildError::InvalidTries {
                transition: Some(slot.name.clone()),
                tries: 0,
            });
        }
        let net_tries = self.tries.unwrap_or(1);
        // A firing with no function cannot fail, whatever its net sets.
        let tries_of = |slot: &crate::transition::TransitionSlot| {
            let net_tries = if slot.function.is_none() {
                1
            } else {
                net_tries
            };
            slot.tries.unwrap_or(net_tries)
        };
        if let Some(slot) = self
            .transitions
            .iter()
            .find(|slot| slot.wait_between_tries.is_some() && tries_of(slot) == 1)
        {
            return Err(BuildError::WaitWithoutTries {
                transition: Some(slot.name.clone()),
            });
        }
        if self.wait_between_tries.is_some()
            && self.transitions.iter().all(|slot| tries_of(slot) == 1)
        {
            return Err(BuildError::WaitWithoutTries { transition: None });
        }
        let waits = std::iter::once((None, self.wait_between_tries.as_ref())).chain(
            self.transitions
                .iter()
                .map(|slot| (Some(&slot.name), slot.wait_between_tries.as_ref())),
        );
        for (transition, wait) in waits {
            let Some(wait) = wait else {
                continue;
            };
            let refused = |refusal| BuildError::WaitRefused {
                transition: transition.cloned(),
                refusal: Box::new(refusal),
            };
            if let Some(function) = wait.function_info() {
                if !function.takes_try_number() {
                    return Err(refused(crate::timing::TimingRefusal::NotAWait {
                        name: function.name().to_owned(),
                    }));
                }
                crate::guard::find_asked(
                    function.name(),
                    function.asks(),
                    &function.handed,
                    None,
                    &self.places,
                    &self.params,
                )
                .map_err(|refusal| refused(crate::timing::TimingRefusal::Function(refusal)))?;
            }
            wait.check(&self.params).map_err(refused)?;
        }
        let net_wait = self.wait_between_tries.clone();
        let net_switch = self.switched_off_when_failed.unwrap_or(false);
        for slot in &mut self.transitions {
            let tries = tries_of(slot);
            slot.tries = Some(tries);
            slot.wait_between_tries = (tries > 1).then(|| {
                slot.wait_between_tries
                    .take()
                    .or_else(|| net_wait.clone())
                    .unwrap_or_else(|| {
                        crate::timing::Timing::doubling(std::time::Duration::from_secs(1))
                    })
            });
            let net_switch = net_switch && !slot.function.is_none();
            slot.switched_off_when_failed.get_or_insert(net_switch);
        }
        Ok(())
    }
}

impl NetBuilder {
    /// Each designer's function given to the net, by its name, with where
    /// it is given and what tells it from another: the selector, the
    /// priorities, the timings, the net-time deadlines, the waits between
    /// tries, the placement functions and the binding functions, each in
    /// transition order, then transition by transition its guards and its
    /// arcs' filters. Of two under one name the later is refused, so the
    /// order is the Python library's.
    fn designers(&self) -> Vec<(&str, FunctionUse, Designed<'_>)> {
        fn timed(function: &crate::timing::TimingFunction) -> (&str, Designed<'_>) {
            let designed = Designed::Timing(function.function, function.asks());
            (function.name(), designed)
        }
        let mut found = Vec::new();
        if let Some(selector) = &self.selector {
            let designed = Designed::Selector(selector.function);
            found.push((selector.name(), FunctionUse::NetSelector, designed));
        }
        for slot in &self.transitions {
            if let Some(function) = slot.priority.function() {
                let designed = Designed::Priority(function.function, function.asks());
                let transition = slot.name.clone();
                let given = FunctionUse::PriorityOf { transition };
                found.push((function.name(), given, designed));
            }
        }
        for slot in &self.transitions {
            if let Some(function) = slot.timing.as_ref().and_then(|each| each.function_info()) {
                let (name, designed) = timed(function);
                let transition = slot.name.clone();
                found.push((name, FunctionUse::TimingOf { transition }, designed));
            }
        }
        for slot in &self.transitions {
            let deadline = slot.net_time_deadline.as_ref();
            if let Some(function) = deadline.and_then(|each| each.function_info()) {
                let (name, designed) = timed(function);
                let transition = slot.name.clone();
                found.push((name, FunctionUse::DeadlineOf { transition }, designed));
            }
        }
        // The net's before those of the transitions, which hold it too.
        let net_wait = self.wait_between_tries.as_ref();
        if let Some(function) = net_wait.and_then(|each| each.function_info()) {
            let (name, designed) = timed(function);
            found.push((name, FunctionUse::NetWait, designed));
        }
        for slot in &self.transitions {
            let wait = slot.wait_between_tries.as_ref();
            if let Some(function) = wait.and_then(|each| each.function_info()) {
                let (name, designed) = timed(function);
                let transition = slot.name.clone();
                found.push((name, FunctionUse::WaitOf { transition }, designed));
            }
        }
        for slot in &self.transitions {
            if let Some((name, function)) = &slot.placement_function {
                let transition = slot.name.clone();
                let given = FunctionUse::PlacementOf { transition };
                found.push((name.as_str(), given, Designed::Placement(*function)));
            }
        }
        for slot in &self.transitions {
            // A standard binding function has no function of its own.
            let binding = slot.binding_function.as_ref();
            if let Some(function) = binding.filter(|function| !function.is_standard()) {
                let (asks, gives) = (function.asks(), function.gives());
                let designed = Designed::Binding(function.type_id(), asks, gives);
                let transition = slot.name.clone();
                let given = FunctionUse::BindingFunctionOf { transition };
                found.push((function.own_name(), given, designed));
            }
        }
        for slot in &self.transitions {
            let guards = slot.guard.iter().flat_map(|guard| guard.designers());
            for (name, (function, asks)) in guards {
                let transition = slot.name.clone();
                let given = FunctionUse::GuardOf { transition };
                found.push((name, given, Designed::Guard(function, asks)));
            }
            for (arc, filter) in slot.input_names.iter().zip(&slot.filters) {
                let filters = filter.iter().flat_map(|filter| filter.designers());
                for (name, function) in filters {
                    let given = FunctionUse::FilterOf {
                        transition: slot.name.clone(),
                        arc: arc.clone(),
                    };
                    found.push((name, given, Designed::Filter(function)));
                }
            }
        }
        found
    }

    /// Checks the declarations and produces the net.
    ///
    /// The fresh net holds the seeded marking, an empty event log, and every
    /// counter at zero: nothing has happened to it yet.
    ///
    /// # Errors
    ///
    /// The first problem found, the checks made in this order.
    ///
    /// First, the first thing wrong with a port or an option given to one:
    /// [`BuildError::NoSuchPort`] or [`BuildError::PortTypeMismatch`] for a
    /// [`port_of`](NetBuilder::port_of) that named no port or the wrong
    /// type, [`BuildError::PortIsSubnetPlace`] for a
    /// [`port`](NetBuilder::port) given a port of a subnet place, and
    /// [`BuildError::PortOption`] for a [`key`](NetBuilder::key), a
    /// [`style`](NetBuilder::style) or another option that says what a
    /// place is, given to such a port. Then
    /// [`BuildError::QuantitativePlaceRefused`] for the first
    /// [quantitative place](NetBuilder::quantitative_place) whose declaration
    /// contradicts itself, telling every reason. Then the names:
    /// [`BuildError::EmptyName`] for the first name
    /// given as the empty string, of a place, a subnet place, a key, a
    /// transition, a group, a control, a parameter or a
    /// template or an arc; then [`BuildError::DuplicatePlaceName`] if two
    /// places share a name (a port's place is named by its subnet place and
    /// its port, and does not count). Then the places' options:
    /// [`BuildError::NotNested`] if a place given a
    /// [`stepping`](NetBuilder::stepping) rule holds no nets, and
    /// [`BuildError::DuplicateKeyName`] for the first key declared under a
    /// name its place has already. Then a subnet whose net cannot come under
    /// this net's clock, [`BuildError::InFlight`]. Then the places' limits,
    /// place by place: [`BuildError::InvalidPlaceLimit`] for a limit on a
    /// subnet place, a [capacity](NetBuilder::capacity) of 0 or a
    /// [minimum](NetBuilder::minimum) above the capacity, and
    /// [`BuildError::InitialMarkingOverCapacity`] for more seeds than the
    /// capacity, a port's own counted for its place here.
    ///
    /// Then each transition in declaration order, and for each:
    /// [`BuildError::DuplicateTransitionName`] if an earlier one has its
    /// name; [`BuildError::DuplicateArcName`] if two of its input arcs, or
    /// two of its output arcs, share a name;
    /// [`BuildError::InputNamedAsParam`] if an input arc is named as a
    /// parameter of the net is;
    /// [`BuildError::InvalidCount`] for an arc with a weight of 0;
    /// [`BuildError::ArcOnSubnetPlace`] if it has an arc on a subnet
    /// place, which the typed API already refuses when it compiles;
    /// [`BuildError::ArcCannotSharePlace`] if it reads one place through
    /// two reset arcs or two survey arcs; then, arc by arc,
    /// [`BuildError::FilterRefused`] for what its filter cannot ask of its
    /// place; then, arc by arc, [`BuildError::ReachOnArcThatDoesNotTake`] for
    /// an arc that does not take and names ports it reaches,
    /// [`BuildError::ReachIntoNoNets`] for an arc that names ports it
    /// [reaches](crate::TakeArc::reaching) on a place whose tokens carry no
    /// nets, and [`BuildError::EmptyReachName`] for a port named by the empty
    /// string; [`BuildError::CancelsReservedOnArcThatDoesNotTake`] and
    /// [`BuildError::CancelsReservedInNoNets`] for an arc that cancels what is
    /// reserved and reads, or takes from a place that holds no nets; then [`BuildError::GuardRefused`] for what its guard cannot ask
    /// of its arcs; then [`BuildError::DuplicateOutputPlace`] if two of its
    /// output arcs into one place both carry new tokens or both pass on one
    /// input arc; then, output arc by output arc,
    /// [`BuildError::InvalidOutputCount`] for a count, a least or a most no
    /// firing can keep to,
    /// [`BuildError::OutputNamesNoTakingArc`] for an
    /// input arc named that is not one of its arcs that take, and
    /// [`BuildError::OutputDoesNotFit`] where the transition function's
    /// type gives another number of tokens, or new tokens to an arc that
    /// passes on; and last, its arcs against their places' capacities, for
    /// what would leave the transition never enabled: input arc by input
    /// arc, [`BuildError::InvalidCount`] for a read arc of more than its
    /// place's capacity, or a take arc of more than the capacity less the
    /// place's minimum, alone or with the take arcs before it on that
    /// place, and [`BuildError::InvalidAtLeast`] for a survey arc whose
    /// least is above the capacity, or a reset arc whose least is above the
    /// capacity less the minimum; and then output arc by output arc,
    /// [`BuildError::InvalidOutputCount`] for an arc into a place with a
    /// capacity that has no most, or an exact count or a most above the
    /// capacity: a number, as many as an input arc that takes a number
    /// above it, or as many as a reset arc whose least is above it, which
    /// no firing could reserve room for; and then, place by place, the same
    /// for its output arcs into one place whose mosts are above the
    /// capacity together, the first declared of them named. An inhibitor
    /// arc is not judged against a capacity. Then, over the net,
    /// [`BuildError::StandardFunctionName`] for a designer's filter, guard
    /// or placement function named as a standard function is, and
    /// [`BuildError::DuplicateFunctionName`] if two different designer's
    /// functions share a name.
    ///
    /// Then [`BuildError::DuplicateControlName`] if two
    /// [controls](NetBuilder::control) share a name, and then the
    /// [groups](NetBuilder::group): [`BuildError::DuplicateGroupName`] if
    /// two share a name, and then, for the first node put in a group
    /// wrongly, [`BuildError::PlaceInTwoGroups`] or
    /// [`BuildError::TransitionInTwoGroups`] for one put in a second group
    /// and [`BuildError::PortInGroup`] for a port of a subnet place.
    ///
    /// Then the parameters: [`BuildError::DuplicateParamName`] if two were
    /// given one name, with the `serde` feature
    /// `BuildError::ParamNotSerializable` for the first whose value a save
    /// does not keep, and [`BuildError::MissingParam`] or
    /// [`BuildError::ParamTypeMismatch`] if a transition asks with a
    /// [`Param<T>`](crate::Param) for a name the net was not given, or for
    /// one at another type: the first offender in transition order, then in
    /// the order the inputs were written.
    ///
    /// Then the real-time limits: [`BuildError::InvalidRealTimeLimit`] for
    /// a limit of zero, or one the clock cannot count to, the net's
    /// default first and then each transition's own; then
    /// [`BuildError::InvalidRecheckInterval`], and
    /// [`BuildError::InvalidClockRate`] and
    /// [`BuildError::InvalidClockStart`] for the net's clock.
    ///
    /// Then, for the first transition whose function
    /// [routes](crate::RoutedOutput) its outputs by type and cannot,
    /// [`BuildError::UnroutableOutput`], [`BuildError::AmbiguousOutput`] or
    /// [`BuildError::UnreachableOutput`].
    ///
    /// Last, only if they were asked for,
    /// [`BuildError::SourceTransition`] from
    /// [`assert_no_source_transitions`](NetBuilder::assert_no_source_transitions)
    /// and [`BuildError::Cycle`] from
    /// [`assert_acyclic`](NetBuilder::assert_acyclic). And as the seeds go
    /// in, [`BuildError::SeedKeyRefused`] for the first seeded token whose
    /// key its place refuses.
    pub fn build(mut self) -> Result<Net, BuildError> {
        // A port asked for wrongly first: the handle it gave out names a
        // stand-in, which every later check would only stumble on.
        if let Some(problem) = self.port_problem.take() {
            return Err(problem);
        }
        crate::quantity_place::settle_all(&mut self.places)?;
        // No name is the empty string: before the duplicates, since a name
        // given twice as "" is a duplicate as well.
        if let Some(what) = self.empty_name() {
            return Err(BuildError::EmptyName { what });
        }
        let mut seen = HashSet::with_capacity(self.places.len());
        // A window is named by its subnet place and its port, so its name
        // is unique among its subnet's ports, not among this net's places.
        for slot in self.places.iter().filter(|slot| slot.meta.window.is_none()) {
            if !seen.insert(slot.meta.name.as_str()) {
                return Err(BuildError::DuplicatePlaceName {
                    name: slot.meta.name.clone(),
                });
            }
        }
        if let Some(place) = self.not_nested {
            return Err(BuildError::NotNested {
                place: self.places[place.0 as usize].meta.name.clone(),
            });
        }
        if let Some(DuplicateKey { place, name }) = self.duplicate_key {
            return Err(BuildError::DuplicateKeyName {
                place: self.places[place.0 as usize].meta.name.clone(),
                name: name.to_owned(),
            });
        }
        // A subnet comes under this net's clock, which no net with a firing
        // reserved or in flight does; a seed's nets are refused so as they
        // go in, below.
        for slot in &self.places {
            if let Some(subnet) = &slot.subnet
                && let Err(refusal) = subnet.net.check_landed_in_tree()
            {
                return Err(under_no_clock(&slot.meta.name, refusal));
            }
        }
        self.check_limits()?;
        crate::amount_arcs::settle_all(&mut self.transitions, &self.places, &self.params)
            .map_err(|reasons| BuildError::AmountArcsRefused { reasons })?;
        // What each output arc declares, which the limits of the arcs they
        // follow are judged against; checked with the rest of it below.
        for (slot, declared) in self.transitions.iter_mut().zip(&self.declared) {
            for (at, declared) in declared.iter().enumerate() {
                slot.output_counts[at] =
                    crate::reach::declared_count(declared).unwrap_or(crate::arc::OutputCount::ONE);
                slot.passes_on[at].clone_from(&declared.passes_on);
            }
        }
        let reasons: Vec<String> = self
            .transitions
            .iter()
            .flat_map(|slot| {
                let stands = |name: &str| crate::arc_limits::as_it_stands(&self.params, name);
                crate::arc_limits::contradictions(slot, stands)
            })
            .map(|contradiction| contradiction.why)
            .collect();
        if !reasons.is_empty() {
            return Err(BuildError::ArcLimitsRefused { reasons });
        }
        for slot in &mut self.transitions {
            crate::arc_limits::settle_mosts(slot, &self.params);
        }

        let mut seen = HashSet::with_capacity(self.transitions.len());
        // Each transition's guard checked, found below with its other
        // checks and kept once every transition has passed.
        let mut guards = Vec::with_capacity(self.transitions.len());
        // Each transition's binding function checked, kept as its guard is.
        let mut bindings = Vec::with_capacity(self.transitions.len());
        let mut priorities: Vec<Vec<crate::guard::AskedInput>> =
            Vec::with_capacity(self.transitions.len());
        let mut outputs = Vec::with_capacity(self.transitions.len());
        let mut reach_rules = Vec::with_capacity(self.transitions.len());
        let mut wholes = Vec::with_capacity(self.transitions.len());
        for (index, slot) in self.transitions.iter().enumerate() {
            if !seen.insert(slot.name.as_str()) {
                return Err(BuildError::DuplicateTransitionName {
                    name: slot.name.clone(),
                });
            }
            // An arc is known by its transition, its direction and its
            // name.
            let of_amounts = |input| {
                let arcs = slot.amounts.iter().flat_map(|amounts| &amounts.arcs);
                arcs.filter(move |arc| arc.does.is_input() == input)
                    .map(|arc| &arc.name)
            };
            let of_tokens = slot.input_names.iter();
            let inputs: Vec<&String> = of_tokens.chain(of_amounts(true)).collect();
            let of_tokens = slot.output_names.iter();
            let outputs_named = of_tokens.chain(of_amounts(false)).collect();
            for (direction, names) in [("input", &inputs), ("output", &outputs_named)] {
                if let Some((_, name)) = names
                    .iter()
                    .enumerate()
                    .find(|&(at, name)| names[..at].contains(name))
                {
                    return Err(BuildError::DuplicateArcName {
                        transition: slot.name.clone(),
                        direction,
                        name: (*name).clone(),
                    });
                }
            }
            // An input's name and a parameter's are both names a
            // definition lists a transition's inputs by.
            if let Some(name) = inputs
                .iter()
                .find(|name| self.params.iter().any(|param| param.name == ***name))
            {
                return Err(BuildError::InputNamedAsParam {
                    transition: slot.name.clone(),
                    name: (*name).clone(),
                });
            }
            // A count of 0, which no input arc can have, before anything is
            // asked of the places.
            if let Some((&(_, kind), name)) = slot
                .inputs
                .iter()
                .zip(&slot.input_names)
                .find(|((_, kind), _)| kind.count == Count::Number(0))
            {
                let why = if kind.inhibits() {
                    "an inhibitor arc's count is 1 or more, since no place holds fewer tokens \
                     than none"
                } else {
                    "a take or a read arc's list_of is 1 or more"
                };
                return Err(BuildError::InvalidCount {
                    transition: slot.name.clone(),
                    arc: name.clone(),
                    count: 0,
                    why: why.to_owned(),
                });
            }
            // A subnet place holds no tokens, so an arc on it would read
            // or write nothing. The typed API cannot name one (a
            // `SubnetRef` is no `PlaceRef`), so this is the defence behind
            // that.
            if let Some(place) = slot
                .inputs
                .iter()
                .map(|(place, _)| place)
                .chain(&slot.outputs)
                .find(|place| self.places[place.0 as usize].meta.subnet)
            {
                return Err(BuildError::ArcOnSubnetPlace {
                    transition: slot.name.clone(),
                    place: self.places[place.0 as usize].meta.name.clone(),
                });
            }
            batch_refusal(slot)?;
            // At most one reset arc and one survey arc on a place.
            crate::sharing::check(slot, &self.places)?;
            for (((place, kind), name), filter) in
                slot.inputs.iter().zip(&slot.input_names).zip(&slot.filters)
            {
                let Some(filter) = filter else {
                    continue;
                };
                let refused = |refusal| BuildError::FilterRefused {
                    transition: slot.name.clone(),
                    arc: name.clone(),
                    refusal: Box::new(refusal),
                };
                // A filter over all stands alone on an arc that takes or
                // reads all, and nowhere else.
                let alone = matches!(kind.count, Count::All { .. }) && !kind.inhibits();
                filter
                    .refusal(alone)
                    .and_then(|()| {
                        filter.refusal_on(&self.places[place.0 as usize].meta, &self.params)
                    })
                    .map_err(refused)?;
            }
            // A reach is declared by an arc that takes, into the nets a
            // place's tokens carry, so a place that holds none has nothing
            // to reach, and a name is not empty. Each entry declares what the
            // transition function puts there as an output arc does, checked
            // as one is.
            for (((place, kind), name), reach) in slot
                .inputs
                .iter()
                .zip(&slot.input_names)
                .zip(slot.reaches.iter())
            {
                if reach.is_empty() {
                    continue;
                }
                let meta = &self.places[place.0 as usize].meta;
                if !kind.consumes() {
                    return Err(BuildError::ReachOnArcThatDoesNotTake {
                        transition: slot.name.clone(),
                        arc: name.clone(),
                        place: meta.name.clone(),
                    });
                }
                if meta.nested.is_none() {
                    return Err(BuildError::ReachIntoNoNets {
                        transition: slot.name.clone(),
                        place: meta.name.clone(),
                    });
                }
                if reach.iter().any(|reach| reach.place.is_empty()) {
                    return Err(BuildError::EmptyReachName {
                        transition: slot.name.clone(),
                        place: meta.name.clone(),
                    });
                }
            }
            // An arc that cancels what is reserved takes, from a place whose
            // tokens carry nets.
            for (((place, kind), name), _) in slot
                .inputs
                .iter()
                .zip(&slot.input_names)
                .zip(&slot.cancels_reserved)
                .filter(|(_, cancels)| **cancels)
            {
                let meta = &self.places[place.0 as usize].meta;
                let (transition, arc, place) = (slot.name.clone(), name.clone(), meta.name.clone());
                if !kind.consumes() {
                    return Err(BuildError::CancelsReservedOnArcThatDoesNotTake {
                        transition,
                        arc,
                        place,
                    });
                }
                if meta.nested.is_none() {
                    return Err(BuildError::CancelsReservedInNoNets {
                        transition,
                        arc,
                        place,
                    });
                }
            }
            reach_rules.push(super::outputs::resolve_reaches(slot)?);
            // The guard's pairs, which the search looks up by the index,
            // and what its designer's guards ask for.
            guards.push(
                crate::guard::check(slot, &self.places, &self.params).map_err(|refusal| {
                    BuildError::GuardRefused {
                        transition: slot.name.clone(),
                        refusal: Box::new(refusal),
                    }
                })?,
            );
            // What its binding function asks for and the arcs it decides.
            bindings.push(
                crate::binding_function::check(
                    slot,
                    &self.places,
                    &self.params,
                    reach_rules.last().map_or(&[][..], Vec::as_slice),
                )
                .map_err(|refusal| BuildError::BindingFunctionRefused {
                    transition: slot.name.clone(),
                    refusal: Box::new(refusal),
                })?,
            );
            // The priority: a finite number, or a function asked of what
            // the transition's arcs and the net's parameters hand it.
            priorities.push(match &slot.priority {
                PriorityInfo::Function(function) => {
                    let refused = |refusal| BuildError::PriorityRefused {
                        transition: slot.name.clone(),
                        refusal: Box::new(refusal),
                    };
                    if function.asks().is_empty() {
                        return Err(refused(FunctionRefusal::HandedNothing {
                            function: function.name().to_owned(),
                        }));
                    }
                    crate::guard::find_asked(
                        function.name(),
                        function.asks(),
                        &function.handed,
                        Some(slot),
                        &self.places,
                        &self.params,
                    )
                    .map_err(refused)?
                }
                PriorityInfo::Number(number) if number.is_finite() => Vec::new(),
                _ => {
                    return Err(BuildError::InvalidPriority {
                        transition: slot.name.clone(),
                    });
                }
            });
            // Output arcs into one place each carry something else, so that
            // each token lands along one arc: at most one of new tokens, and
            // at most one passing on each input arc.
            let declared = &self.declared[index];
            for (at, &place) in slot.outputs.iter().enumerate() {
                let passes_on = &declared[at].passes_on;
                if let Some(first) = (0..at).find(|&before| {
                    slot.outputs[before] == place && declared[before].passes_on == *passes_on
                }) {
                    return Err(BuildError::DuplicateOutputPlace {
                        transition: slot.name.clone(),
                        place: self.places[place.0 as usize].meta.name.clone(),
                        arcs: [
                            slot.output_names[first].clone(),
                            slot.output_names[at].clone(),
                        ],
                        passes_on: passes_on.clone(),
                    });
                }
            }
            let resolved =
                super::outputs::resolve(slot, &self.declared[index], &self.shapes[index])?;
            wholes.push(super::outputs::whole_arcs(slot, &self.declared[index]));
            // The input arcs against their places' limits, arc by arc.
            if let Some(refusal) =
                (0..slot.inputs.len()).find_map(|at| never_present(slot, at, &self.places))
            {
                return Err(refusal);
            }
            // An arc into a place with a capacity has room reserved for its
            // most, so it must have one, and one the place can hold: as many
            // as an input arc that takes a number is that number, and as many
            // as a reset arc is at least its least.
            // A batch firing needs the room of its least times, each
            // number multiplied by it.
            let least = slot.batch.map(|batch| batch.at_least);
            let times = u128::from(least.unwrap_or(1));
            for ((at, resolved), place) in resolved.iter().enumerate().zip(&slot.outputs) {
                let meta = &self.places[place.0 as usize].meta;
                let Some(capacity) = meta.capacity else {
                    continue;
                };
                let batch_needs = |most: u32| {
                    format!(
                        "a batch firing of the transition does it at least {} times, so it needs \
                         room there for {}, and the transition could never be enabled",
                        least.unwrap_or(1),
                        u128::from(most) * times
                    )
                };
                let remedy = match resolved.rule.at_most {
                    None => String::from(
                        "declare a most, a number or as many as an input arc took, so that each \
                         firing can reserve room there",
                    ),
                    Some(Amount::Number(most))
                        if least.is_some() && u128::from(most) * times > u128::from(capacity) =>
                    {
                        batch_needs(most)
                    }
                    Some(Amount::Number(most)) if most > capacity => format!(
                        "a firing needs room there for {most}, so the transition could never be \
                         enabled"
                    ),
                    Some(Amount::Took(arc)) => {
                        match (slot.inputs[arc].1.count.weight(), slot.inputs[arc].1.count) {
                            (Some(most), _)
                                if least.is_some()
                                    && u128::from(most) * times > u128::from(capacity) =>
                            {
                                format!(
                                    "{} takes {most} a time; {}",
                                    slot.input_names[arc],
                                    batch_needs(most)
                                )
                            }
                            (Some(most), _) if most > capacity => format!(
                                "{} takes {most}, so a firing needs room there for {most}, and the \
                             transition could never be enabled",
                                slot.input_names[arc]
                            ),
                            (_, Count::All { at_least, .. }) if at_least > capacity => format!(
                                "{} takes at least {at_least}, so a firing needs room there for at \
                             least {at_least}, and the transition could never be enabled",
                                slot.input_names[arc]
                            ),
                            _ => continue,
                        }
                    }
                    Some(_) => continue,
                };
                return Err(BuildError::InvalidOutputCount {
                    transition: slot.name.clone(),
                    arc: slot.output_names[at].clone(),
                    why: format!(
                        "carries {} into place {:?}, which has a capacity of {capacity}: {remedy}",
                        resolved.count.carries(resolved.passes_on.as_deref()),
                        meta.name
                    ),
                });
            }
            // The output arcs into one place with a capacity together: a
            // firing reserves room for the sum of their mosts.
            if let Some(refusal) = never_room_together(slot, &resolved, &self.places) {
                return Err(refusal);
            }
            // Two arcs of all left to the default that share a room.
            let decides = bindings
                .last()
                .and_then(Option::as_deref)
                .map_or(&[][..], |binding| &binding.decides[..]);
            if let Some(refusal) = room_shared_by_default(slot, &resolved, decides, &self.places) {
                return Err(refusal);
            }
            outputs.push(resolved);
        }
        for ((((((slot, checked), binding), asked), resolved), reach_rules), whole) in self
            .transitions
            .iter_mut()
            .zip(guards)
            .zip(bindings)
            .zip(priorities)
            .zip(outputs)
            .zip(reach_rules)
            .zip(wholes)
        {
            crate::arc_limits::settle(slot, &self.params);
            slot.pins = checked.pins;
            slot.whole = whole;
            slot.asked = checked.asked;
            slot.chosen_by_binding_function = (0..slot.inputs.len())
                .map(|arc| {
                    binding
                        .as_ref()
                        .is_some_and(|binding| binding.decides.contains(&arc))
                })
                .collect();
            slot.binding = binding;
            slot.priority_asked = asked;
            for (at, resolved) in resolved.into_iter().enumerate() {
                slot.output_counts[at] = resolved.count;
                slot.passes_on[at] = resolved.passes_on;
                slot.output_rules[at] = resolved.rule;
            }
            // A most in a reach bounds which token the arc takes, in a net
            // with a capacity there; an entry that states a removal alone
            // reserves nothing. A least removed bounds it in any net.
            slot.reach_room = reach_rules
                .iter()
                .flatten()
                .any(crate::transition::OutputRule::reserves_room);
            slot.reach_removes = slot
                .reaches
                .iter()
                .flatten()
                .any(|reach| reach.removes_least() > 0);
            slot.reach_rules = reach_rules.into();
            // Each designer's filter an arc carries, with the arc's place.
            let carried: Vec<_> = slot
                .inputs
                .iter()
                .zip(&slot.filters)
                .flat_map(|(&(place, _), filter)| {
                    let functions = filter.iter().flat_map(crate::Filter::function_ids);
                    functions.map(move |function| (place, function))
                })
                .collect();
            slot.repeats_a_filter =
                (1..carried.len()).any(|at| carried[..at].contains(&carried[at]));
            slot.limited = crate::limits::concerns(&self.places, slot) || slot.reach_room;
            slot.frees_room = slot.inputs.iter().any(|&(place, kind)| {
                kind.consumes() && self.places[place.0 as usize].meta.capacity.is_some()
            });
        }
        // The places without a capacity whose level a binding function of
        // this net reads: a landing that lets go of tokens out of one marks
        // its readers, as one out of a window or a port may mark those of a
        // net inside or around.
        let levels_read: Vec<PlaceId> = self
            .transitions
            .iter()
            .flat_map(crate::kept::levels_read)
            .collect();
        for slot in &mut self.transitions {
            slot.frees_levels = slot.inputs.iter().any(|&(place, kind)| {
                let meta = &self.places[place.0 as usize].meta;
                kind.consumes()
                    && meta.capacity.is_none()
                    && (meta.window.is_some() || meta.port || levels_read.contains(&place))
            });
        }

        // A designer's filter, guard, placement function, priority, timing or
        // selector is known by its name on the wire and in a drawing, so one
        // name stands for one function in a net.
        let mut named = std::collections::HashMap::new();
        for (name, given, function) in self.designers() {
            let timing = matches!(function, Designed::Timing(..));
            let binding = matches!(function, Designed::Binding(..));
            if STANDARD.contains(&name)
                || Comparison::named(name).is_some()
                || (timing && STANDARD_TIMINGS.contains(&name))
                || (binding && STANDARD_BINDING_FUNCTIONS.contains(&name))
            {
                return Err(BuildError::StandardFunctionName {
                    name: name.to_owned(),
                });
            }
            match named.entry(name) {
                std::collections::hash_map::Entry::Vacant(free) => {
                    free.insert((given, function));
                }
                std::collections::hash_map::Entry::Occupied(taken) => {
                    let (first, theirs) = taken.get();
                    if let Some(why) = function.differs_from(theirs, &given, first) {
                        return Err(BuildError::DuplicateFunctionName {
                            name: name.to_owned(),
                            given: Box::new(given),
                            first: Box::new(first.clone()),
                            why,
                        });
                    }
                }
            }
        }

        let mut seen = HashSet::with_capacity(self.controls.len());
        for control in &self.controls {
            if !seen.insert(control.name()) {
                return Err(BuildError::DuplicateControlName {
                    name: control.name().to_owned(),
                });
            }
        }
        // A launch or a cancel control's node: a transition that waits for
        // its launch.
        for control in &self.controls {
            let Some(transition) = control.reservations_of() else {
                continue;
            };
            match self.transitions.get(transition.0 as usize) {
                Some(slot) if slot.waits_for_launch => {}
                found => {
                    let cancels = control.action() == Some(crate::control::Action::Cancel);
                    let control = control.name().to_owned();
                    let transition = found.map_or_else(
                        || format!("{transition:?}"),
                        |slot| format!("transition {:?}", slot.name),
                    );
                    return Err(if cancels {
                        BuildError::CancelControlNode {
                            control,
                            transition,
                        }
                    } else {
                        BuildError::LaunchControlNode {
                            control,
                            transition,
                        }
                    });
                }
            }
        }

        // The groups, a naming matter like the controls: a name two groups
        // share, then the first node put in a group wrongly.
        let mut seen = HashSet::with_capacity(self.groups.len());
        for name in &self.groups {
            if !seen.insert(name.as_str()) {
                return Err(BuildError::DuplicateGroupName { name: name.clone() });
            }
        }
        if let Some(problem) = self.group_problem {
            return Err(self.group_error(problem));
        }

        // The parameters, in the same spirit: a name given twice is a
        // naming mistake like a duplicate place name, and a parameter asked
        // for that the net lacks, or at another type, is a parameter's
        // version of a dangling arc. Both come before routing, which is the
        // subtlest check of the three.
        let mut seen = HashSet::with_capacity(self.params.len());
        for slot in &self.params {
            if !seen.insert(slot.name.as_str()) {
                return Err(BuildError::DuplicateParamName {
                    name: slot.name.clone(),
                });
            }
        }
        #[cfg(feature = "serde")]
        for slot in &self.params {
            if let Some(not_kept) = (slot.form.not_kept)(&*slot.value) {
                return Err(BuildError::ParamNotSerializable {
                    net: format!("{:?}", self.net),
                    name: slot.name.clone(),
                    why: not_kept.why,
                });
            }
        }
        for slot in &self.transitions {
            for arg in &slot.args {
                let ArgSource::Param {
                    name,
                    type_id,
                    type_name,
                } = arg
                else {
                    continue;
                };
                let Some(param) = crate::param::param_slot(&self.params, name) else {
                    return Err(BuildError::MissingParam {
                        transition: slot.name.clone(),
                        name: name.clone(),
                    });
                };
                if param.type_id != *type_id {
                    return Err(BuildError::ParamTypeMismatch {
                        transition: slot.name.clone(),
                        name: name.clone(),
                        asked: type_name,
                        has: param.type_name,
                    });
                }
            }
        }

        // The selector, asked of parameters alone.
        if let Some(selector) = &self.selector {
            crate::guard::find_asked(
                selector.name(),
                selector.asks(),
                &selector.handed,
                None,
                &self.places,
                &self.params,
            )
            .map_err(|refusal| BuildError::SelectorRefused {
                refusal: Box::new(refusal),
            })?;
        }

        // The real-time limits: each is a duration the clock can count to,
        // never zero, so that every firing ends in a known time. The net's
        // default first, then each transition's own; then each transition
        // keeps to its own, else to the net's, else to the library's.
        let limits = std::iter::once((None, self.real_time_limit)).chain(
            self.transitions
                .iter()
                .map(|slot| (Some(&slot.name), slot.real_time_limit)),
        );
        for (transition, limit) in limits {
            if let Some(limit) = limit
                && (limit.is_zero() || !crate::firing::countable(limit))
            {
                return Err(BuildError::InvalidRealTimeLimit {
                    transition: transition.cloned(),
                    limit,
                });
            }
        }
        // An interval to ask an outside reading again after: one the clock
        // counts to, and not zero, which would ask without end.
        if let Some(slot) = self.transitions.iter().find(|slot| {
            slot.external
                .as_ref()
                .and_then(|external| external.recheck_every)
                .is_some_and(|every| every.is_zero() || !crate::firing::countable(every))
        }) {
            return Err(BuildError::InvalidRecheckInterval {
                transition: slot.name.clone(),
                interval: slot
                    .external
                    .as_ref()
                    .and_then(|external| external.recheck_every)
                    .unwrap_or_default(),
            });
        }
        // Each timing and each net-time deadline: its fixed arguments, the
        // parameters it reads, and a designer's function's asks, of
        // parameters alone.
        for slot in &self.transitions {
            let timing = slot.timing.as_ref().map(|timing| {
                let refused: fn(String, crate::timing::TimingRefusal) -> BuildError =
                    |transition, refusal| BuildError::TimingRefused {
                        transition,
                        refusal: Box::new(refusal),
                    };
                (timing, refused)
            });
            let deadline = slot.net_time_deadline.as_ref().map(|deadline| {
                let refused: fn(String, crate::timing::TimingRefusal) -> BuildError =
                    |transition, refusal| BuildError::DeadlineRefused {
                        transition,
                        refusal: Box::new(refusal),
                    };
                (deadline, refused)
            });
            for (timing, refused) in timing.into_iter().chain(deadline) {
                let refused = |refusal| refused(slot.name.clone(), refusal);
                if timing.is_wait_alone() {
                    return Err(refused(crate::timing::TimingRefusal::WaitAlone {
                        timing: timing.to_string(),
                    }));
                }
                timing.check(&self.params).map_err(refused)?;
                if let Some(function) = timing.function_info() {
                    crate::guard::find_asked(
                        function.name(),
                        function.asks(),
                        &function.handed,
                        None,
                        &self.places,
                        &self.params,
                    )
                    .map_err(|refusal| refused(crate::timing::TimingRefusal::Function(refusal)))?;
                }
            }
        }
        if self.clock.refused_rate().is_some() {
            return Err(BuildError::InvalidClockRate);
        }
        if let Some(start) = self.clock.refused_start() {
            return Err(BuildError::InvalidClockStart { start });
        }
        // Auto-concurrency: at least one firing may be in flight, or the
        // transition could never fire.
        if let Some(slot) = self
            .transitions
            .iter()
            .find(|slot| slot.auto_concurrency == 0)
        {
            return Err(BuildError::InvalidAutoConcurrency {
                transition: slot.name.clone(),
            });
        }
        // Per thread: at least one transition function shares a thread, and
        // an inline function, which uses none, shares none.
        for slot in &self.transitions {
            if slot.per_thread == 0 {
                return Err(BuildError::InvalidPerThread {
                    transition: slot.name.clone(),
                });
            }
            if slot.inline && slot.per_thread != 1 {
                return Err(BuildError::PerThreadInline {
                    transition: slot.name.clone(),
                    per_thread: slot.per_thread,
                });
            }
            async_refused(slot)?;
        }
        let default = self
            .real_time_limit
            .unwrap_or(crate::DEFAULT_REAL_TIME_LIMIT);
        for slot in &mut self.transitions {
            slot.real_time_limit.get_or_insert(default);
        }
        self.resolve_tries()?;

        // Routing last: a net whose transitions are not yet distinct or
        // whose arcs are wrong has a more basic problem to report first.
        // Each transition resolved its own table when it was declared, and
        // a transition function with a placement function said whether it
        // returns a `Placement`; this is where the index an output arc was
        // known by becomes its name and its place's.
        for (index, problem) in self.routing.iter().enumerate() {
            let Some(problem) = problem else {
                continue;
            };
            let slot = &self.transitions[index];
            let transition = slot.name.clone();
            return Err(match *problem {
                RoutingProblem::Unroutable { type_name } => BuildError::UnroutableOutput {
                    transition,
                    type_name,
                },
                RoutingProblem::Ambiguous {
                    type_name,
                    ref outputs,
                } => BuildError::AmbiguousOutput {
                    transition,
                    type_name,
                    arcs: outputs
                        .iter()
                        .map(|&at| slot.output_names[at].clone())
                        .collect(),
                },
                RoutingProblem::Unreachable { output } => BuildError::UnreachableOutput {
                    transition,
                    arc: slot.output_names[output].clone(),
                    place: self.places[slot.outputs[output].0 as usize]
                        .meta
                        .name
                        .clone(),
                },
                RoutingProblem::TransitionFunctionGivesPlacement => {
                    BuildError::TransitionFunctionGivesPlacement { transition }
                }
            });
        }

        // The opt-in checks last: a net that is wired wrongly has a more
        // basic problem to report than one that is wired for ever. The
        // per-transition complaint comes before the whole-net one, being the
        // easier of the two to act on.
        if self.assert_no_source_transitions {
            for slot in &self.transitions {
                // A reset arc with no least consumes, but may take nothing: only an arc that
                // always takes a token, or an amount, makes a firing pay for itself.
                let mut inputs = slot.inputs.iter();
                if !inputs.any(|(_, kind)| kind.always_consumes())
                    && !slot
                        .amount_arcs(AmountArcDoes::Take)
                        .any(DeclaredAmount::always_takes)
                {
                    return Err(BuildError::SourceTransition {
                        transition: slot.name.clone(),
                    });
                }
            }
        }
        if self.assert_acyclic
            && let Some(path) = self.find_cycle()
        {
            return Err(BuildError::Cycle { path });
        }

        let params = self.params;

        // Which transitions reach each subnet through its windows: while one
        // of them is in flight, the subnet takes no turn. An inhibitor arc
        // holds nothing and writes nothing, so it reaches no subnet.
        for (index, transition) in self.transitions.iter().enumerate() {
            let amounts = transition.amounts.iter().flat_map(|amounts| &amounts.arcs);
            let amounts = amounts.filter(|arc| arc.does != AmountArcDoes::Inhibit);
            let reached: Vec<Window> = transition
                .inputs
                .iter()
                .filter(|(_, kind)| !kind.inhibits())
                .map(|(place, _)| place)
                .chain(&transition.outputs)
                .chain(amounts.map(|arc| &arc.place))
                .filter_map(|place| self.places[place.0 as usize].meta.window)
                .collect();
            for window in reached {
                let subnet = self.places[window.subnet.0 as usize]
                    .subnet
                    .as_mut()
                    .expect("a window's place holds a subnet");
                let id = TransitionId::new(index as u32);
                if !subnet.through.contains(&id) {
                    subnet.through.push(id);
                }
            }
        }

        // The entries of the reach of each arc that takes from a window:
        // its subnet checks a net arriving at the port against them as
        // against its own arcs, whichever net it arrives by.
        for transition in &self.transitions {
            for (arc, &(place, kind)) in transition.inputs.iter().enumerate() {
                let Some(window) = self.places[place.0 as usize].meta.window else {
                    continue;
                };
                let (true, Some(reaches), Some(rules)) = (
                    kind.consumes(),
                    transition.reaches.get(arc),
                    transition.reach_rules.get(arc),
                ) else {
                    continue;
                };
                let subnet = &mut self.places[window.subnet.0 as usize]
                    .subnet
                    .as_mut()
                    .expect("a window's place holds a subnet")
                    .net;
                for (reach, rule) in reaches.iter().zip(rules.iter()) {
                    subnet.reached_around.push(crate::reach::ReachedAround {
                        port: window.port,
                        transition: transition.name.clone(),
                        arc: transition.input_names[arc].clone(),
                        place: reach.place.clone(),
                        no_most: rule.at_most.is_none(),
                    });
                }
            }
        }

        let holds_nets = self.places.iter().any(|slot| {
            slot.meta.window.is_none() && (slot.meta.nested.is_some() || slot.meta.subnet)
        });
        let kept = crate::kept::Kept::new(&self.places, &self.transitions, &params);
        let mut net = Net {
            holds_nets,
            id: self.net,
            exposed: self.exposed,
            held: None,
            shield: None,
            inside: false,
            abandoned: Vec::new(),
            unreleased: Vec::new(),
            loaned: Vec::new(),
            elsewhere: Vec::new(),
            around: None,
            stand_in: false,
            places: self.places,
            transitions: self.transitions,
            params,
            next_token_id: 0,
            next_firing: FiringId::FIRST,
            topology_counter: 0,
            state_counter: 0,
            selector: self.selector,
            tie_break: self.tie_break,
            clock: crate::clock::NetClock::new(&self.clock),
            thread_starter: crate::firing::start_thread,
            wake: None,
            wake_lent: None,
            last_pick: None,
            ring_cursor: None,
            holds: Vec::new(),
            held_still: None,
            resettable: self.resettable,
            label_limit: self.label_limit,
            observation: crate::observe::Observation::default(),
            controls: self.controls,
            groups: self.groups,
            // Filled by the seeds below, which go in through the one
            // insertion path like every other token.
            index: KeyIndex::new(),
            keys_due: crate::one_call::KeysDue::default(),
            failed_beside: Vec::new(),
            own_change: Default::default(),
            landing_took: None,
            kept,
            #[cfg(feature = "serde")]
            stamp: None,
            #[cfg(feature = "serde")]
            templates: self.templates,
            reached_around: Vec::new(),
        };
        // The tokens a subnet brings to its ports start this net too: each
        // is asked what a seed is, against the arcs of both nets that take
        // from the port.
        for index in 0..net.places.len() {
            let place = PlaceId(index as u32);
            if net.places[index].meta.window.is_none() {
                continue;
            }
            let refused = crate::net::slot_of(&net.places, place)
                .into_iter()
                .flat_map(|slot| slot.tokens.iter())
                .find_map(|(_, value)| net.admit_reach(place, value).err());
            if let Some(refusal) = refused {
                return Err(starts_without_most(&net.places[index].meta.name, refusal));
            }
        }
        for (index, tokens) in self.seeds.into_iter().enumerate() {
            let place = PlaceId(index as u32);
            let nested = net.places[index].meta.nested;
            for mut token in tokens {
                // Whatever a seeded token's inner nets logged while they were
                // being set up is setup too (DESIGN §4.1).
                if let Some(nested) = nested {
                    forget_inner_events(nested, &mut token);
                }
                // `insert_erased`, not `push_erased`: the initial marking is
                // where the net starts, not a change to report.
                match net.insert_erased(place, token, "<seed>") {
                    Ok(_) => {}
                    Err(NetError::KeyRefused { refused, .. }) => {
                        let crate::KeyRefused { name, key, why, .. } = *refused;
                        return Err(BuildError::SeedKeyRefused {
                            place: name,
                            key: key.to_owned(),
                            why,
                        });
                    }
                    Err(refusal @ NetError::InFlight { .. }) => {
                        return Err(under_no_clock(&net.places[index].meta.name, refusal));
                    }
                    Err(
                        refusal @ (NetError::ReachWithoutMost { .. }
                        | NetError::ReachesAnAmount { .. }),
                    ) => {
                        return Err(starts_without_most(&net.places[index].meta.name, refusal));
                    }
                    Err(NetError::NetsShareName { place, name, .. }) => {
                        return Err(BuildError::NetsShareName { place, name });
                    }
                    Err(other) => {
                        panic!("a seed is checked against its place's type by the builder: {other}")
                    }
                }
            }
        }
        // Its subnets and the nets its seeds carry go by its clock.
        net.share_clock_within();
        // Its timed transitions are noted as it is made.
        net.note_waits();
        Ok(net)
    }

    // ----- internals ------------------------------------------------------

    /// The build error a recorded group problem is, with every name filled
    /// in.
    /// The first place whose limits no net can keep to, in declaration
    /// order: a limit kept as a problem as it was declared, a capacity of 0,
    /// a minimum above the capacity, or more seeds than the capacity, those
    /// of a port's own net counted for its window.
    fn check_limits(&mut self) -> Result<(), BuildError> {
        if let Some(problem) = self.limit_problem.take() {
            return Err(problem);
        }
        for (slot, seeds) in self.places.iter().zip(&self.seeds) {
            let meta = &slot.meta;
            let Some(capacity) = meta.capacity else {
                continue;
            };
            let invalid = |why: String| BuildError::InvalidPlaceLimit {
                place: meta.name.clone(),
                why,
            };
            // A window's limits are its port's, checked in its own net.
            let already = match meta.window {
                Some(window) => self.places[window.subnet.0 as usize]
                    .subnet
                    .as_ref()
                    .map_or(0, |subnet| {
                        subnet.net.places[window.port.0 as usize].tokens.len()
                    }),
                None if capacity == 0 => {
                    return Err(invalid(String::from(
                        "declares a capacity of 0: a capacity is 1 or more",
                    )));
                }
                None if meta.minimum > capacity => {
                    return Err(invalid(format!(
                        "declares a minimum of {}, above its capacity of {capacity}",
                        meta.minimum
                    )));
                }
                None => 0,
            };
            let tokens = already + seeds.len();
            if tokens > capacity as usize {
                return Err(BuildError::InitialMarkingOverCapacity {
                    place: meta.name.clone(),
                    capacity,
                    tokens,
                });
            }
        }
        Ok(())
    }

    fn group_error(&self, problem: GroupProblem) -> BuildError {
        let group = |index: u32| self.groups[index as usize].clone();
        match problem {
            GroupProblem::Twice {
                node: Node::Place(place),
                first,
                second,
            } => BuildError::PlaceInTwoGroups {
                place: self.places[place as usize].meta.name.clone(),
                first: group(first),
                second: group(second),
            },
            GroupProblem::Twice {
                node: Node::Transition(transition),
                first,
                second,
            } => BuildError::TransitionInTwoGroups {
                transition: self.transitions[transition as usize].name.clone(),
                first: group(first),
                second: group(second),
            },
            GroupProblem::Port { place, group: at } => {
                let meta = &self.places[place.0 as usize].meta;
                let subnet = meta
                    .window
                    .map(|window| self.places[window.subnet.0 as usize].meta.name.clone())
                    .unwrap_or_default();
                BuildError::PortInGroup {
                    place: meta.name.clone(),
                    subnet,
                    group: group(at),
                }
            }
        }
    }

    /// What the first name given as the empty string names, in the order
    /// [`BuildError::EmptyName`] gives: places and subnet places, keys,
    /// transitions, arcs, the designer's filters and guards, priorities,
    /// timings and net-time deadlines, the selector, groups, controls,
    /// parameters, templates. A
    /// port's place is named by its subnet, whose own build refused an empty
    /// name, and is passed over.
    fn empty_name(&self) -> Option<Named> {
        let own = || self.places.iter().filter(|slot| slot.meta.window.is_none());
        if let Some(slot) = own().find(|slot| slot.meta.name.is_empty()) {
            return Some(if slot.meta.subnet {
                Named::SubnetPlace
            } else {
                Named::Place
            });
        }
        if let Some(place) = self.empty_key {
            return Some(Named::Key {
                place: self.places[place.0 as usize].meta.name.clone(),
            });
        }
        if self.transitions.iter().any(|slot| slot.name.is_empty()) {
            return Some(Named::Transition);
        }
        if let Some(slot) = self.transitions.iter().find(|slot| {
            slot.input_names
                .iter()
                .chain(&slot.output_names)
                .chain(slot.amounts.iter().flat_map(|amounts| amounts.names()))
                .any(String::is_empty)
        }) {
            return Some(Named::Arc {
                transition: slot.name.clone(),
            });
        }
        if let Some(slot) = self.transitions.iter().find(|slot| {
            let filters = slot.filters.iter().flatten().flat_map(Filter::designers);
            let guards = slot.guard.iter().flat_map(GuardInfo::designers);
            filters
                .map(|(name, _)| name)
                .chain(guards.map(|(name, _)| name))
                .any(str::is_empty)
        }) {
            return Some(Named::Function {
                transition: slot.name.clone(),
            });
        }
        for slot in &self.transitions {
            let empty = |timing: &Option<crate::timing::Timing>| {
                timing
                    .as_ref()
                    .and_then(crate::timing::Timing::function_info)
                    .is_some_and(|function| function.name().is_empty())
            };
            let transition = || slot.name.clone();
            if slot
                .placement_function
                .as_ref()
                .is_some_and(|(name, _)| name.is_empty())
            {
                return Some(Named::PlacementOf {
                    transition: transition(),
                });
            }
            if slot
                .binding_function
                .as_ref()
                .is_some_and(|function| function.own_name().is_empty())
            {
                return Some(Named::BindingFunctionOf {
                    transition: transition(),
                });
            }
            if slot
                .priority
                .function()
                .is_some_and(|function| function.name().is_empty())
            {
                return Some(Named::PriorityOf {
                    transition: transition(),
                });
            }
            if empty(&slot.timing) {
                return Some(Named::TimingOf {
                    transition: transition(),
                });
            }
            if empty(&slot.net_time_deadline) {
                return Some(Named::DeadlineOf {
                    transition: transition(),
                });
            }
            if empty(&slot.wait_between_tries) {
                return Some(Named::WaitOf {
                    transition: transition(),
                });
            }
        }
        if self
            .wait_between_tries
            .as_ref()
            .and_then(crate::timing::Timing::function_info)
            .is_some_and(|function| function.name().is_empty())
        {
            return Some(Named::NetWait);
        }
        if self
            .selector
            .as_ref()
            .is_some_and(|selector| selector.name().is_empty())
        {
            return Some(Named::NetSelector);
        }
        if self.groups.iter().any(String::is_empty) {
            return Some(Named::Group);
        }
        if self
            .controls
            .iter()
            .any(|control| control.name().is_empty())
        {
            return Some(Named::Control);
        }
        if let Some(slot) = self.params.iter().find(|slot| slot.name.is_empty()) {
            return Some(Named::Parameter {
                type_name: slot.type_name,
            });
        }
        #[cfg(feature = "serde")]
        if self.templates.names().any(str::is_empty) {
            return Some(Named::Template);
        }
        None
    }
}

/// The standard functions' names beside the comparisons', which no
/// designer's function may take.
const STANDARD: [&str; 6] = [
    "one_of",
    "all_of",
    "absent",
    "present",
    "nothing_in_flight_inside",
    "same_key",
];

/// The standard timings' names, which no designer's timing may take; a
/// designer's function of another kind may.
const STANDARD_TIMINGS: [&str; 4] = ["after", "every", "daily_at", "doubling"];

/// The names of the standard binding functions, which no designer's binding
/// function takes.
const STANDARD_BINDING_FUNCTIONS: [&str; 4] = [
    "as_much_as_fits",
    "declaration_order",
    "even_shares",
    crate::binding_function::CUT_TO_LIMITS,
];

/// A designer's function as the one-name rule tells two apart: its kind,
/// the type of the function, and what it asks for where that is declared
/// beside it. Two under one name that differ in any of these are two
/// functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Designed<'a> {
    Filter((std::any::TypeId, std::any::TypeId, bool)),
    Guard(std::any::TypeId, &'a [String]),
    Priority(std::any::TypeId, &'a [String]),
    Selector(std::any::TypeId),
    Timing(std::any::TypeId, &'a [String]),
    Placement(std::any::TypeId),
    Binding(std::any::TypeId, &'a [String], &'a [String]),
}

impl Designed<'_> {
    /// Why this function, of `given`, is another than `theirs`, of `first`,
    /// in words that follow `but`; `None` where the two are one function.
    fn differs_from(
        &self,
        theirs: &Designed<'_>,
        given: &FunctionUse,
        first: &FunctionUse,
    ) -> Option<String> {
        if self == theirs {
            return None;
        }
        let another = || Some(String::from("is another function"));
        if self.function() != theirs.function() {
            return another();
        }
        let (kind, their_kind) = (given.kind(), first.kind());
        if kind != their_kind {
            return Some(format!(
                "it is a {kind} where that is a {their_kind}, and so another function"
            ));
        }
        let ((asks, gives), (their_asks, their_gives)) = (self.names(), theirs.names());
        let (does, mine, others) = if asks == their_asks {
            ("gives", gives, their_gives)
        } else {
            ("asks for", asks, their_asks)
        };
        if mine == others {
            // One generic function asked of two types of token.
            return another();
        }
        Some(format!(
            "it {does} {mine:?} where that {does} {others:?}, and so is another function"
        ))
    }

    /// The type of the function itself, whatever it is given as.
    fn function(&self) -> std::any::TypeId {
        match *self {
            Designed::Filter((function, ..))
            | Designed::Guard(function, _)
            | Designed::Priority(function, _)
            | Designed::Selector(function)
            | Designed::Timing(function, _)
            | Designed::Placement(function)
            | Designed::Binding(function, ..) => function,
        }
    }

    /// The names it asks for and those it gives, where they are declared
    /// beside it.
    fn names(&self) -> (&[String], &[String]) {
        match *self {
            Designed::Guard(_, asks) | Designed::Priority(_, asks) | Designed::Timing(_, asks) => {
                (asks, &[])
            }
            Designed::Binding(_, asks, gives) => (asks, gives),
            Designed::Filter(_) | Designed::Selector(_) | Designed::Placement(_) => (&[], &[]),
        }
    }
}

/// [`BuildError::InFlight`] for `place`, given a net that `refusal`, a
/// [`NetError::InFlight`], says has a firing reserved or in flight.
fn under_no_clock(place: &str, refusal: NetError) -> BuildError {
    match refusal {
        NetError::InFlight {
            transition,
            name,
            firing,
            path,
            reserved,
            between_tries,
            names,
            ..
        } => BuildError::InFlight {
            place: place.to_owned(),
            transition,
            name,
            firing,
            path,
            reserved,
            between_tries,
            names,
        },
        other => unreachable!("only a firing reserved or in flight is refused: {other}"),
    }
}

/// What a transition that fires in batches is refused for, if anything: a
/// bound of 0 or a least above the most; a binding function; then, arc by arc,
/// an arc that takes all, a reach, and an arc that takes one token and declares
/// no list; then no arc that takes a number of tokens or an amount at all. What
/// it may not declare of amounts is told as its arcs are settled
/// ([`settle_all`](crate::amount_arcs::settle_all)).
fn batch_refusal(transition: &TransitionSlot) -> Result<(), BuildError> {
    let Some(batch) = transition.batch else {
        return Ok(());
    };
    let declared = 1..=Batch::LARGEST;
    if !declared.contains(&batch.at_least)
        || (batch.at_most).is_some_and(|most| !declared.contains(&most) || most < batch.at_least)
    {
        return Err(BuildError::InvalidBatch {
            transition: transition.name.clone(),
            at_least: batch.at_least,
            at_most: batch.at_most,
        });
    }
    if let Some(refusal) = crate::binding_function::refused_on_batch(transition) {
        return Err(BuildError::BindingFunctionRefused {
            transition: transition.name.clone(),
            refusal: Box::new(refusal),
        });
    }
    let refused = |arc: Option<&String>, why: String| BuildError::BatchRefused {
        transition: transition.name.clone(),
        arc: arc.cloned(),
        why,
    };
    for ((&(_, kind), name), reach) in transition
        .inputs
        .iter()
        .zip(&transition.input_names)
        .zip(transition.reaches.iter())
    {
        if kind.takes_every() {
            return Err(refused(
                Some(name),
                format!(
                    "its arc {name:?} takes every token: an arc of a batch transition takes a \
                     number, declared with list_of, for each time"
                ),
            ));
        }
        if !reach.is_empty() {
            return Err(refused(
                Some(name),
                format!(
                    "its arc {name:?} reaches into the nets its tokens carry: a batch \
                     transition declares no reach"
                ),
            ));
        }
        if kind.does == Does::Take && kind.count == Count::One {
            return Err(refused(
                Some(name),
                format!(
                    "its arc {name:?} takes one token and declares no list: declare list_of(1), \
                     so that its function is handed a list of a token for each time"
                ),
            ));
        }
    }
    if !transition
        .inputs
        .iter()
        .any(|&(_, kind)| kind.does == Does::Take && matches!(kind.count, Count::Number(_)))
        && !crate::amount_arcs::takes_an_amount(transition)
    {
        return Err(refused(
            None,
            String::from(
                "takes no number of tokens and no amount: its times are counted in the tokens or \
                 the amounts each time takes, so declare an arc that takes a number, a TakeArc \
                 with list_of, or a fixed amount, take(n) on the place's handle",
            ),
        ));
    }
    Ok(())
}

/// The refusal owed to the input arc at `at` of `transition` where its
/// place has a capacity and never holds what the arc needs present, so that
/// the transition could never be enabled. A read or a survey arc leaves
/// every token where it is, so it needs its count or its least present,
/// which is no more than the capacity. A take or a reset arc leaves the
/// place's minimum, so the place gives no more than the capacity less the
/// minimum: to a take arc, what it takes with the take arcs before it on
/// that place, and to a reset arc its least. Beside a read or an arc of all
/// before it on its place, an arc needs present what they take there with
/// the arcs before it, and the larger of the minimum and what they read
/// ([`never_present_together`]). An inhibitor arc needs nothing present.
fn never_present(
    transition: &TransitionSlot,
    at: usize,
    places: &[PlaceSlot],
) -> Option<BuildError> {
    let (place, kind) = transition.inputs[at];
    let meta = &places[place.0 as usize].meta;
    let capacity = meta.capacity?;
    let takes_a_number = |kind: ArcKind| kind.does == Does::Take && kind.count.weight().is_some();
    if !kind.inhibits()
        && transition.inputs[..at].iter().any(|&(other, other_kind)| {
            other == place
                && !other_kind.inhibits()
                && !(takes_a_number(kind) && takes_a_number(other_kind))
        })
    {
        return never_present_together(transition, at, places);
    }
    let gives = capacity.saturating_sub(meta.minimum);
    let tokens = |n: u32| if n == 1 { "token" } else { "tokens" };
    let keeps = match meta.minimum {
        0 => String::new(),
        minimum => format!(" and keeps {minimum}"),
    };
    let to_read = |n: u32| {
        format!(
            "place {:?} has a capacity of {capacity}, so it never holds {n} {} to read, and the \
             transition could never be enabled",
            meta.name,
            tokens(n)
        )
    };
    let to_give = |n: u32| {
        format!(
            "place {:?} has a capacity of {capacity}{keeps}, so it never has {n} {} to give, and \
             the transition could never be enabled",
            meta.name,
            tokens(n)
        )
    };
    let count = |count: u32, why: String| BuildError::InvalidCount {
        transition: transition.name.clone(),
        arc: transition.input_names[at].clone(),
        count,
        why,
    };
    let least = |at_least: u32, why: String| BuildError::InvalidAtLeast {
        transition: transition.name.clone(),
        arc: transition.input_names[at].clone(),
        at_least,
        why,
    };
    // The take arcs before it on its place, each with its number, and the
    // words that name them: none, one, or several between them.
    let before: Vec<(&str, u32)> = transition.inputs[..at]
        .iter()
        .zip(&transition.input_names)
        .filter_map(|(&(other, kind), name)| match kind.count.weight() {
            Some(n) if other == place && kind.does == Does::Take => Some((name.as_str(), n)),
            _ => None,
        })
        .collect();
    let taken_before: u64 = before.iter().map(|&(_, n)| u64::from(n)).sum();
    let others = |a_time: &str| {
        let names: Vec<String> = before.iter().map(|(name, _)| format!("{name:?}")).collect();
        match names.as_slice() {
            [] => None,
            [one] => Some(format!("arc {one}, which takes {taken_before}{a_time}")),
            [first @ .., last] => Some(format!(
                "arcs {} and {last}, which take {taken_before} between them{a_time}",
                first.join(", ")
            )),
        }
    };
    // A batch firing takes its arcs' numbers once for each time, at least
    // its least, with the take arcs before it on that place.
    if let (Some(batch), Does::Take, Some(n)) = (transition.batch, kind.does, kind.count.weight()) {
        let together = u128::from(u64::from(n) + taken_before) * u128::from(batch.at_least);
        if together <= u128::from(gives) {
            return None;
        }
        let with = others(" a time")
            .map_or_else(String::new, |others| format!("together with {others}, "));
        return Some(count(
            n,
            format!(
                "{with}a batch firing of the transition does it at least {} times, so it takes \
                 {together} tokens from place {:?}, which has a capacity of {capacity}{keeps}, so \
                 it never has {together} to give, and the transition could never be enabled",
                batch.at_least, meta.name
            ),
        ));
    }
    match (kind.does, kind.count, kind.count.weight()) {
        (Does::Read, _, Some(n)) if n > capacity => Some(count(n, to_read(n))),
        (Does::Read, Count::All { at_least, .. }, _) if at_least > capacity => {
            Some(least(at_least, to_read(at_least)))
        }
        (Does::Take, Count::All { at_least, .. }, _) if at_least > gives => {
            Some(least(at_least, to_give(at_least)))
        }
        (Does::Take, _, Some(n)) if n > gives => Some(count(n, to_give(n))),
        (Does::Take, _, Some(n)) => {
            // Several take arcs on one place are each within the limits
            // alone, and need what they take together present.
            let together = u64::from(n) + taken_before;
            if together <= u64::from(gives) {
                return None;
            }
            let others = others("").expect("one arc alone is within the limits");
            Some(count(
                n,
                format!(
                    "together with {others}, the transition takes {together} tokens from place \
                     {:?}, which has a capacity of {capacity}{keeps}, so it never has {together} \
                     to give, and the transition could never be enabled",
                    meta.name
                ),
            ))
        }
        _ => None,
    }
}

/// The refusal owed to two arcs of all of `transition` that its binding
/// function, deciding the arcs `decides`, leaves to the default, where
/// output arcs into one place with a capacity, a window's its port's,
/// follow the numbers of both, passing their tokens on or carrying as many
/// new ones (`places.md` 11): how the default would share that room
/// between them is not settled. Named by the first such place in output
/// order, and the first two such arcs in declaration order. One arc of all
/// followed by several output arcs into one place is not refused.
fn room_shared_by_default(
    transition: &TransitionSlot,
    resolved: &[super::outputs::Resolved],
    decides: &[usize],
    places: &[PlaceSlot],
) -> Option<BuildError> {
    let left: Vec<usize> = (0..transition.inputs.len())
        .filter(|&arc| transition.inputs[arc].1.takes_every() && !decides.contains(&arc))
        .collect();
    if left.len() < 2 {
        return None;
    }
    // Each place with a capacity, by its first output arc, and the arcs
    // left to the default whose numbers output arcs into it follow.
    let mut feeding: Vec<(PlaceId, Vec<usize>)> = Vec::new();
    for (resolved, &place) in resolved.iter().zip(&transition.outputs) {
        let Some(Amount::Took(arc)) = resolved.rule.at_most else {
            continue;
        };
        if !left.contains(&arc) || places[place.0 as usize].meta.capacity.is_none() {
            continue;
        }
        match feeding.iter_mut().find(|(at, _)| *at == place) {
            Some((_, arcs)) if !arcs.contains(&arc) => arcs.push(arc),
            Some(_) => {}
            None => feeding.push((place, vec![arc])),
        }
    }
    let (place, mut arcs) = feeding.into_iter().find(|(_, arcs)| arcs.len() > 1)?;
    arcs.sort_unstable();
    let meta = &places[place.0 as usize].meta;
    Some(BuildError::ArcsOfAllShareRoom {
        transition: transition.name.clone(),
        arcs: arcs[..2]
            .iter()
            .map(|&arc| transition.input_names[arc].clone())
            .collect(),
        capped: [arcs[0], arcs[1]].map(|arc| transition.inputs[arc].1.at_most().is_some()),
        place: meta.name.clone(),
        capacity: meta.capacity.unwrap_or(0),
        binding_function: transition
            .binding_function
            .as_ref()
            .map(|function| function.own_name().to_owned()),
    })
}

/// The refusal owed to the output arcs of `transition` into one place with
/// a capacity whose mosts together are above it: a firing reserves room for
/// their sum (`places.md` 8), so the transition could never be enabled. Each
/// most as the arc-by-arc check reads it, a fixed number for each time of a
/// batch firing of its least, and as many as a reset arc its least. Named
/// by the first declared of the arcs, the places in the order of their
/// first arcs. An arc with no most is refused before.
fn never_room_together(
    transition: &TransitionSlot,
    resolved: &[super::outputs::Resolved],
    places: &[PlaceSlot],
) -> Option<BuildError> {
    let least = transition.batch.map(|batch| batch.at_least);
    let times = u128::from(least.unwrap_or(1));
    for (first, &place) in transition.outputs.iter().enumerate() {
        if transition.outputs[..first].contains(&place) {
            continue;
        }
        let meta = &places[place.0 as usize].meta;
        let Some(capacity) = meta.capacity else {
            continue;
        };
        let into: Vec<usize> = (first..transition.outputs.len())
            .filter(|&at| transition.outputs[at] == place)
            .collect();
        if into.len() < 2 {
            continue;
        }
        let most = |at: usize| match resolved[at].rule.at_most {
            Some(Amount::Number(most)) => u128::from(most) * times,
            Some(Amount::Took(arc)) => match transition.inputs[arc].1.count {
                Count::All { at_least, .. } => u128::from(at_least),
                count => u128::from(count.weight().unwrap_or(1)) * times,
            },
            None => 0,
        };
        let sum: u128 = into.iter().map(|&at| most(at)).sum();
        if sum <= u128::from(capacity) {
            continue;
        }
        let parts: Vec<String> = into
            .iter()
            .map(|&at| format!("{} along {:?}", most(at), transition.output_names[at]))
            .collect();
        let (parts, last) = parts.split_at(parts.len() - 1);
        let others: Vec<String> = into[1..]
            .iter()
            .map(|&at| format!("{:?}", transition.output_names[at]))
            .collect();
        let (others, last_other) = others.split_at(others.len() - 1);
        let others = if others.is_empty() {
            last_other[0].clone()
        } else {
            format!("{} and {}", others.join(", "), last_other[0])
        };
        let batch = least.map_or_else(String::new, |least| {
            format!(" at a batch firing's least of {least} times")
        });
        return Some(BuildError::InvalidOutputCount {
            transition: transition.name.clone(),
            arc: transition.output_names[first].clone(),
            why: format!(
                "and {others} carry up to {sum} tokens in all into place {:?}{batch}, {} and {}, \
                 which has a capacity of {capacity}: a firing reserves room there for their sum, \
                 so the transition could never be enabled",
                meta.name,
                parts.join(", "),
                last[0]
            ),
        });
    }
    None
}

/// [`never_present`] for the arc at `at` of `transition` beside a read or
/// an arc of all before it on its place: the arcs on the place up to it
/// take `n` there, a fixed number for each time of a batch firing of its
/// least and a reset arc its least, and read `r`, a survey arc its least,
/// once; the place must hold `n` and the larger of `r` and its minimum.
fn never_present_together(
    transition: &TransitionSlot,
    at: usize,
    places: &[PlaceSlot],
) -> Option<BuildError> {
    let (place, kind) = transition.inputs[at];
    let meta = &places[place.0 as usize].meta;
    let capacity = u128::from(meta.capacity?);
    let times = u128::from(transition.batch.map_or(1, |batch| batch.at_least));
    let (mut takes, mut reads) = (0u128, 0u128);
    let mut others: Vec<String> = Vec::new();
    for (arc, &(other, other_kind)) in transition.inputs[..=at].iter().enumerate() {
        if other != place || other_kind.inhibits() {
            continue;
        }
        let (number, what) = match other_kind.count {
            Count::All { at_least, .. } => (at_least, "all, at least "),
            count => (count.weight().unwrap_or(1), ""),
        };
        let does = match other_kind.does {
            Does::Take => {
                takes += u128::from(number)
                    * if other_kind.count.weight().is_some() {
                        times
                    } else {
                        1
                    };
                "takes"
            }
            _ => {
                reads += u128::from(number);
                "reads"
            }
        };
        if arc < at {
            others.push(format!(
                "{:?} ({does} {what}{number})",
                transition.input_names[arc]
            ));
        }
    }
    let left = reads.max(u128::from(meta.minimum));
    let need = takes + left;
    if need <= capacity {
        return None;
    }
    let others = match others.as_slice() {
        [one] => format!("arc {one}"),
        [first @ .., last] => format!("arcs {} and {last}", first.join(", ")),
        [] => unreachable!("another arc is on the place"),
    };
    let batch = transition.batch.map_or_else(String::new, |batch| {
        format!(
            ", a batch firing doing the transition at least {} times,",
            batch.at_least
        )
    });
    let what = match (takes, left) {
        (_, 0) => format!("takes {takes} from place {:?}", meta.name),
        (0, _) => format!("needs {left} in place {:?} to read", meta.name),
        _ => format!(
            "takes {takes} from place {:?} and needs {left} left there {}",
            meta.name,
            if reads >= u128::from(meta.minimum) {
                "to read"
            } else {
                "to keep its minimum"
            }
        ),
    };
    let why = format!(
        "together with {others}{batch} the transition {what}, but the place has a capacity of \
         {capacity}, so it never holds {need}, and the transition could never be enabled"
    );
    let (transition, arc) = (transition.name.clone(), transition.input_names[at].clone());
    Some(match kind.count {
        Count::All { at_least, .. } => BuildError::InvalidAtLeast {
            transition,
            arc,
            at_least,
            why,
        },
        count => BuildError::InvalidCount {
            transition,
            arc,
            count: count.weight().unwrap_or(1),
            why,
        },
    })
}

/// [`BuildError::ReachWithoutMost`] for a token `place` starts with, given
/// the [`NetError::ReachWithoutMost`] its arrival there was refused with,
/// [`BuildError::ReachesAnAmount`] for [`NetError::ReachesAnAmount`], or
/// [`BuildError::NetsShareName`] for [`NetError::NetsShareName`].
fn starts_without_most(place: &str, refusal: NetError) -> BuildError {
    match refusal {
        NetError::ReachWithoutMost {
            transition,
            arc,
            reached,
            capacity,
            ..
        } => BuildError::ReachWithoutMost {
            place: place.to_owned(),
            transition,
            arc,
            reached,
            capacity,
        },
        NetError::ReachesAnAmount {
            net,
            transition,
            arc,
            reached,
            ..
        } => BuildError::ReachesAnAmount {
            place: place.into(),
            net,
            transition,
            arc,
            reached,
        },
        // A port's token whose `nets` has come to give one name twice.
        NetError::NetsShareName { name, .. } => BuildError::NetsShareName {
            place: place.to_owned(),
            name,
        },
        other => unreachable!("only a reach is refused here: {other}"),
    }
}

/// Why an async function is refused when its net is built: declared
/// inline, a `per_thread` other than 1, or an arc that reaches into the nets
/// of the tokens it takes or cancels what is reserved there, which an async
/// function does not do yet. The first such arc in declaration order is
/// named.
fn async_refused(slot: &crate::transition::TransitionSlot) -> Result<(), BuildError> {
    if !slot.function.is_async() {
        return Ok(());
    }
    let refused = |arc: Option<&String>, why: &str| BuildError::AsyncRefused {
        transition: slot.name.clone(),
        arc: arc.cloned(),
        why: why.to_owned(),
    };
    if slot.inline {
        return Err(refused(
            None,
            "an async function is never inline: its task runs on the executor its net is handed",
        ));
    }
    if slot.per_thread != 1 {
        return Err(refused(
            None,
            "an async function takes no thread and uses none of the thread limit: leave \
             per_thread at 1",
        ));
    }
    let reaching = (0..slot.inputs.len())
        .find(|&arc| !slot.reaches[arc].is_empty() || slot.cancels_reserved[arc]);
    if let Some(arc) = reaching {
        return Err(refused(
            Some(&slot.input_names[arc]),
            "an async function does not yet reach into the nets of the tokens it takes, nor \
             cancel what is reserved there",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Lent;
    use crate::ids::PlaceRef;

    #[test]
    fn duplicate_names_are_rejected() {
        let mut b = NetBuilder::new();
        let _ = b.place::<u32>("Same");
        let _ = b.place::<String>("Same");
        let error = b.build().unwrap_err();
        assert!(matches!(error, BuildError::DuplicatePlaceName { ref name } if name == "Same"));
    }

    /// An arc on a subnet place cannot be written with the typed API, since
    /// a `SubnetRef` is no `PlaceRef`, so the check behind that is asked
    /// with a handle made in here.
    #[test]
    fn an_arc_on_a_subnet_place_is_refused() {
        use crate::TakeArc;
        for output in [false, true] {
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            let level = b.subnet_place("Level 3", NetBuilder::new().build().unwrap());
            let forged = PlaceRef::<u32>::new(b.id(), level.id());
            if output {
                b.transition(
                    "Stuff",
                    (TakeArc::new(inbox).named("inbox"),),
                    (forged.named("forged").passing_on("inbox"),),
                    |n: Lent<u32>| (n.pass_on(),),
                );
            } else {
                b.transition(
                    "Rob",
                    (TakeArc::new(forged).named("forged"),),
                    (inbox.named("inbox").passing_on("forged"),),
                    |n: Lent<u32>| (n.pass_on(),),
                );
            }
            let error = b.build().expect_err("a subnet place holds no tokens");
            assert!(
                matches!(&error, BuildError::ArcOnSubnetPlace { place, .. } if place == "Level 3"),
                "{error}"
            );
        }
    }

    /// An arc that reads may not cancel what is reserved, which the typed
    /// API refuses when it compiles, so the check behind that is asked with
    /// a read arc described by hand.
    #[test]
    fn a_cancel_of_what_is_reserved_on_an_arc_that_does_not_take_is_refused() {
        use crate::arc::{InputArc, InputSpec};
        use crate::erased::ErasedCursor;
        use crate::sealed::ArcSealed;
        use crate::{ArcKind, Count, Does, Net};

        /// A read arc that declares it cancels what is reserved.
        struct CancellingRead(PlaceRef<Net>);

        impl ArcSealed for CancellingRead {
            type Arg<'a> = &'a Net;

            fn extract<'a>(_inputs: &mut ErasedCursor<'a, '_>) -> &'a Net {
                unreachable!("the net is refused before it fires")
            }

            fn describe(&self, out: &mut Vec<InputSpec>) {
                out.push(InputSpec::Arc {
                    name: "garage".to_owned(),
                    place: self.0.id(),
                    kind: ArcKind {
                        does: Does::Read,
                        count: Count::One,
                    },
                    net: self.0.net(),
                    filter: None,
                    reaches: Vec::new(),
                    cancels_reserved: true,
                    at_least: None,
                    at_most: None,
                });
            }
        }

        impl InputArc for CancellingRead {}

        let mut b = NetBuilder::new();
        let garages = b.place_nested::<Net>("Garages");
        b.transition("Look", (CancellingRead(garages),), (), |_: &Net| ());
        let error = b.build().expect_err("a read arc cancels nothing");
        assert!(
            matches!(
                &error,
                BuildError::CancelsReservedOnArcThatDoesNotTake { transition, arc, place }
                    if transition == "Look" && arc == "garage" && place == "Garages"
            ),
            "{error}"
        );
    }

    /// A reach on an arc that does not take cannot be written with the
    /// typed API, since only the take arcs have `reaching`, so the check
    /// behind that is asked with a read arc described by hand.
    #[test]
    fn a_reach_on_an_arc_that_does_not_take_is_refused() {
        use crate::arc::{InputArc, InputSpec};
        use crate::erased::ErasedCursor;
        use crate::sealed::ArcSealed;
        use crate::{ArcKind, Count, Does, Net};

        /// A read arc that names a port it reaches.
        struct ReachingRead(PlaceRef<Net>);

        impl ArcSealed for ReachingRead {
            type Arg<'a> = &'a Net;

            fn extract<'a>(_inputs: &mut ErasedCursor<'a, '_>) -> &'a Net {
                unreachable!("the net is refused before it fires")
            }

            fn describe(&self, out: &mut Vec<InputSpec>) {
                out.push(InputSpec::Arc {
                    name: "garage".to_owned(),
                    place: self.0.id(),
                    kind: ArcKind {
                        does: Does::Read,
                        count: Count::One,
                    },
                    net: self.0.net(),
                    filter: None,
                    reaches: vec![crate::Reach::from("Bay")],
                    cancels_reserved: false,
                    at_least: None,
                    at_most: None,
                });
            }
        }

        impl InputArc for ReachingRead {}

        let mut b = NetBuilder::new();
        let garages = b.place_nested::<Net>("Garages");
        b.transition("Look", (ReachingRead(garages),), (), |_: &Net| ());
        let error = b.build().expect_err("a read arc reaches no port");
        assert!(
            matches!(
                &error,
                BuildError::ReachOnArcThatDoesNotTake { transition, arc, place }
                    if transition == "Look" && arc == "garage" && place == "Garages"
            ),
            "{error}"
        );
    }

    /// An arc of tokens on a quantitative place cannot be written with the typed
    /// API, since a `QuantityRef` is no `PlaceRef`, so the check behind that is
    /// asked with handles made in here.
    #[test]
    fn every_arc_of_tokens_on_a_quantitative_place_is_refused_at_once() {
        use crate::{InhibitorArc, ReadArc, TakeArc};

        let mut b = NetBuilder::new();
        let keg = b.quantitative_place::<f64>("Keg");
        b.port(keg);
        let cellar = b.build().expect("a cellar");

        let mut b = NetBuilder::new();
        let water = b.quantitative_place::<f64>("Water");
        let cellar = b.subnet_place("Cellar", cellar);
        let mixed = b.place::<f64>("Mixed");
        let forged = |place| PlaceRef::<f64>::new(b.id(), place);
        let (water, keg) = (forged(water.id()), forged(PlaceId(cellar.id().0 + 1)));
        b.transition(
            "Mix",
            (
                TakeArc::new(water).named("water"),
                ReadArc::new(keg).named("keg"),
            ),
            (mixed.named("mixed"), water.named("back")),
            |water: Lent<f64>, keg: &f64| (*water, *keg),
        )
        .inhibitor(InhibitorArc::new(water).named("full"));
        assert_eq!(
            b.build().expect_err("they are arcs of tokens").to_string(),
            [
                ("input arc \"water\"", "place \"Water\""),
                (
                    "input arc \"keg\"",
                    "port \"Keg\" of subnet place \"Cellar\""
                ),
                ("input arc \"full\"", "place \"Water\""),
                ("output arc \"back\"", "place \"Water\"")
            ]
            .map(|(arc, on)| format!(
                "{arc} of transition \"Mix\" on {on}: it declares no amount, and the place holds a \
                 number and no tokens: declare one, with {} on the place's handle",
                if arc.starts_with("input") {
                    "take, read, survey or inhibit_from"
                } else {
                    "put"
                }
            ))
            .join("; also, ")
        );
    }

    #[test]
    fn seeds_are_numbered_in_place_order() {
        let mut b = NetBuilder::new();
        let first = b.place::<u32>("First");
        let second = b.place::<u32>("Second");
        b.seed(second, [10, 11]);
        b.seed(first, [1]);
        let net = b.build().unwrap();

        let ids: Vec<_> = net
            .tokens(first.id())
            .chain(net.tokens(second.id()))
            .map(|(id, _)| id)
            .collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
        assert_eq!(net.count(first.id()), 1);
        assert_eq!(net.count(second.id()), 2);
    }
}
