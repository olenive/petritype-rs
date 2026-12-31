//! What [`build`](NetBuilder::build) checks a net's declarations for,
//! in the order its docs give, and the net it makes of them.

use std::collections::HashSet;

use crate::amount_arcs::{AmountArcDoes, DeclaredAmount};
use crate::arc::{ArcKind, Count, Does};
use crate::completion::CompletionCriterion;
use crate::erased::RoutingProblem;
use crate::error::{
    BindingFunctionRefusal, BuildError, CriterionRefusal, FunctionRefusal, FunctionUse,
    GuardRefusal, Named, NetError,
};
use crate::filter::{Comparison, Filter};
use crate::guard::GuardInfo;
use crate::ids::{FiringId, PlaceId, TransitionId};
use crate::index::KeyIndex;
use crate::keys::{ShownNetKeys, ShowsNetKeys};
use crate::nested::forget_inner_events;
use crate::net::{Net, arc_meta};
use crate::net_keys::NetKey;
use crate::place::{ErasedToken, PlaceSlot, Window};
use crate::priority::PriorityInfo;
use crate::quantity_place::AnyAmount;
use crate::transition::{Amount, ArgSource, Batch, OutputRule, TransitionSlot};

use super::faults::{At, Faults, OfNet, OfPlace, OfTransition, Part};
use super::outputs::Refused;
use super::{NetBuilder, empty_name};

impl NetBuilder {
    /// Each designer's function given to the net, by its name, with where
    /// it is given, by its words and in the declaration, and what tells it from
    /// another: the selector, the priorities, the timings, the net-time
    /// deadlines, the waits between tries, the placement functions and the
    /// binding functions, each in transition order, then transition by transition
    /// its guards and its arcs' filters, and last the filters of the completion
    /// criteria. Of two under one name the refusal names
    /// the later here first, so the order is the Python library's.
    fn designers(&self) -> Vec<(&str, FunctionUse, At, Designed<'_>)> {
        use OfTransition as Of;
        fn timed(function: &crate::timing::TimingFunction) -> (&str, Designed<'_>) {
            let designed = Designed::Timing(function.function, function.asks());
            (function.name(), designed)
        }
        let slots = || (0u32..).zip(&self.transitions);
        let mut found = Vec::new();
        if let Some(selector) = &self.selector {
            let designed = Designed::Selector(selector.function);
            let given = FunctionUse::NetSelector;
            found.push((selector.name(), given, At::Net(OfNet::Selector), designed));
        }
        for (index, slot) in slots() {
            if let Some(function) = slot.priority.function() {
                let designed = Designed::Priority(function.function, function.asks());
                let transition = slot.name.clone();
                let given = FunctionUse::PriorityOf { transition };
                let at = At::Transition(index, Of::Priority);
                found.push((function.name(), given, at, designed));
            }
        }
        for (index, slot) in slots() {
            if let Some(function) = slot.timing.as_ref().and_then(|each| each.function_info()) {
                let (name, designed) = timed(function);
                let transition = slot.name.clone();
                let given = FunctionUse::TimingOf { transition };
                found.push((name, given, At::Transition(index, Of::Timing), designed));
            }
        }
        for (index, slot) in slots() {
            let deadline = slot.net_time_deadline.as_ref();
            if let Some(function) = deadline.and_then(|each| each.function_info()) {
                let (name, designed) = timed(function);
                let transition = slot.name.clone();
                let given = FunctionUse::DeadlineOf { transition };
                let at = At::Transition(index, Of::NetTimeDeadline);
                found.push((name, given, at, designed));
            }
        }
        // The net's before those of the transitions, which hold it too.
        let net_wait = self.wait_between_tries.as_ref();
        if let Some(function) = net_wait.and_then(|each| each.function_info()) {
            let (name, designed) = timed(function);
            let at = At::Net(OfNet::WaitBetweenTries);
            found.push((name, FunctionUse::NetWait, at, designed));
        }
        for (index, slot) in slots() {
            let wait = slot.wait_between_tries.as_ref();
            if let Some(function) = wait.and_then(|each| each.function_info()) {
                let (name, designed) = timed(function);
                let transition = slot.name.clone();
                let given = FunctionUse::WaitOf { transition };
                let at = At::Transition(index, Of::WaitBetweenTries);
                found.push((name, given, at, designed));
            }
        }
        for (index, slot) in slots() {
            if let Some((name, function)) = &slot.placement_function {
                let transition = slot.name.clone();
                let given = FunctionUse::PlacementOf { transition };
                let at = At::Transition(index, Of::PlacementFunction);
                found.push((name.as_str(), given, at, Designed::Placement(*function)));
            }
        }
        for (index, slot) in slots() {
            // A standard binding function has no function of its own.
            let binding = slot.binding_function.as_ref();
            if let Some(function) = binding.filter(|function| !function.is_standard()) {
                let (asks, gives) = (function.asks(), function.gives());
                let designed = Designed::Binding(function.type_id(), asks, gives);
                let transition = slot.name.clone();
                let given = FunctionUse::BindingFunctionOf { transition };
                let at = At::Transition(index, Of::BindingFunction);
                found.push((function.own_name(), given, at, designed));
            }
        }
        for (index, slot) in slots() {
            let guards = slot.guard.iter().flat_map(|guard| guard.designers());
            for (name, (function, asks)) in guards {
                let transition = slot.name.clone();
                let given = FunctionUse::GuardOf { transition };
                let at = At::Transition(index, Of::Guard);
                found.push((name, given, at, Designed::Guard(function, asks)));
            }
            let arcs = (0u32..).zip(slot.input_names.iter().zip(&slot.filters));
            for (at, (arc, filter)) in arcs {
                let filters = filter.iter().flat_map(|filter| filter.designers());
                for (name, function) in filters {
                    let given = FunctionUse::FilterOf {
                        transition: slot.name.clone(),
                        arc: arc.clone(),
                    };
                    let at = At::Transition(index, Of::Input(at));
                    found.push((name, given, at, Designed::Filter(function)));
                }
            }
        }
        for (index, criterion) in (0u32..).zip(&self.criteria) {
            let filters = criterion.filter.iter().flat_map(Filter::designers);
            for (name, function) in filters {
                let given = FunctionUse::FilterOfCriterion {
                    place: self.places[criterion.place.0 as usize].meta.name.clone(),
                    subnet: self.subnet_of(criterion.place),
                };
                found.push((
                    name,
                    given,
                    At::Criterion(index),
                    Designed::Filter(function),
                ));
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
    /// Every fault the net has, in one error ([the faults of a
    /// net](BuildError#the-faults-of-a-net)): the first, with the others in its
    /// `also`, in the order declared. A name given as the empty string,
    /// [`BuildError::EmptyName`], and a designer's function named as a standard
    /// one or as another function is, [`BuildError::StandardFunctionName`] and
    /// [`BuildError::DuplicateFunctionName`], are told where they are given, of
    /// two functions at the later.
    ///
    /// 1. The net's own settings:
    ///    - its parameters: [`BuildError::DuplicateParamName`], and with the
    ///      `serde` feature `BuildError::ParamNotSerializable` for a value a save
    ///      does not keep;
    ///    - its templates, by their names, and its selector,
    ///      [`BuildError::SelectorRefused`];
    ///    - its wait between tries, [`BuildError::WaitRefused`] and
    ///      [`BuildError::WaitWithoutTries`], its real-time limit,
    ///      [`BuildError::InvalidRealTimeLimit`], and its tries,
    ///      [`BuildError::InvalidTries`];
    ///    - its clock: [`BuildError::InvalidClockRate`] and
    ///      [`BuildError::InvalidClockStart`];
    ///    - its groups, [`BuildError::DuplicateGroupName`], and its controls,
    ///      [`BuildError::DuplicateControlName`].
    /// 2. Its places, and for each:
    ///    - its name, [`BuildError::DuplicatePlaceName`] at the second of two (a
    ///      port's place is named by its subnet place and its port, and does not
    ///      count), and the net of a subnet place that cannot come under this
    ///      net's clock, [`BuildError::InFlight`];
    ///    - its limits: [`BuildError::InvalidPlaceLimit`] for a limit on a
    ///      subnet place, a [capacity](NetBuilder::capacity) of 0 or a
    ///      [minimum](NetBuilder::minimum) above the capacity, and
    ///      [`BuildError::QuantitativePlaceRefused`] for all that a
    ///      [quantitative place](NetBuilder::quantitative_place) declares wrongly;
    ///    - its keys, [`BuildError::DuplicateKeyName`], and whether its
    ///      nets are autonomous, [`BuildError::NotNested`];
    ///    - its ports: [`BuildError::NoSuchPort`] or
    ///      [`BuildError::PortTypeMismatch`] for a
    ///      [`port_of`](NetBuilder::port_of) that named no port or the wrong
    ///      type, [`BuildError::PortIsSubnetPlace`] for a
    ///      [`port`](NetBuilder::port) given a port of a subnet place, and
    ///      [`BuildError::PortOption`] for an option that says what a place is,
    ///      given to such a port;
    ///    - its group, [`BuildError::PlaceInTwoGroups`] and
    ///      [`BuildError::PortInGroup`];
    ///    - the tokens it starts with: [`BuildError::InitialMarkingOverCapacity`],
    ///      a port's own counted for its place here, and for each token
    ///      [`BuildError::InFlight`] and [`BuildError::NetsShareName`] of the nets
    ///      it carries, and [`BuildError::SeedKeyRefused`] for each key that
    ///      cannot be read.
    /// 3. Its transitions, and for each its settings:
    ///    - its name, [`BuildError::DuplicateTransitionName`] at the second of
    ///      two, and its group, [`BuildError::TransitionInTwoGroups`];
    ///    - its guard, [`BuildError::GuardRefused`], its priority,
    ///      [`BuildError::InvalidPriority`] and [`BuildError::PriorityRefused`],
    ///      its timing, [`BuildError::TimingRefused`], its net-time deadline,
    ///      [`BuildError::DeadlineRefused`], its wait between tries, as the
    ///      net's, and its binding function,
    ///      [`BuildError::BindingFunctionRefused`]; what one of them asks of an
    ///      arc is told at the arc, of several at the last;
    ///    - its transition function: [`BuildError::MissingParam`] or
    ///      [`BuildError::ParamTypeMismatch`] for a [`Param<T>`](crate::Param)
    ///      the net does not have, or has at another type,
    ///      [`BuildError::UnroutableOutput`], and
    ///      [`BuildError::TransitionFunctionGivesPlacement`];
    ///    - [`BuildError::InvalidRecheckInterval`]; its batch,
    ///      [`BuildError::InvalidBatch`] and [`BuildError::BatchRefused`]; its
    ///      real-time limit; [`BuildError::InvalidAutoConcurrency`]; a control
    ///      that launches or cancels its firings where it does not wait for its
    ///      launch, [`BuildError::LaunchControlNode`] and
    ///      [`BuildError::CancelControlNode`]; its tries, with a wait that none of
    ///      them follows; [`BuildError::AsyncRefused`] for an inline async
    ///      function; [`BuildError::InvalidPerThread`] and
    ///      [`BuildError::PerThreadInline`];
    ///    - only if it was asked for, [`BuildError::SourceTransition`] from
    ///      [`assert_no_source_transitions`](NetBuilder::assert_no_source_transitions).
    /// 4. Then each of its input arcs, what is wrong with one in the order of
    ///    what it declares:
    ///    - its name: [`BuildError::DuplicateArcName`] at the second of two of
    ///      one name, and [`BuildError::InputNamedAsParam`];
    ///    - its place, [`BuildError::ArcOnSubnetPlace`], which the typed API
    ///      already refuses when it compiles;
    ///    - how many it takes or reads: [`BuildError::InvalidCount`] for a weight
    ///      of 0; [`BuildError::ArcLimitsRefused`]; [`BuildError::BatchRefused`];
    ///      and what would leave the transition never enabled,
    ///      [`BuildError::InvalidCount`] for a read arc of more than its place's
    ///      capacity, or a take arc of more than the capacity less the place's
    ///      minimum, and [`BuildError::InvalidAtLeast`] for the like least of an
    ///      arc of all, alone or with the arcs before it on that place;
    ///    - which ones, [`BuildError::FilterRefused`];
    ///    - [`BuildError::CancelsReservedOnArcThatDoesNotTake`] and
    ///      [`BuildError::CancelsReservedInNoNets`];
    ///    - what it [reaches](crate::TakeArc::reaching):
    ///      [`BuildError::ReachOnArcThatDoesNotTake`],
    ///      [`BuildError::ReachIntoNoNets`], [`BuildError::EmptyReachName`],
    ///      [`BuildError::InvalidReach`], and [`BuildError::ReachWithoutMost`]
    ///      for a token its place starts with;
    ///    - [`BuildError::ArcCannotSharePlace`] at the second of two reset or two
    ///      survey arcs on one place.
    /// 5. Then each of its output arcs, in the same way:
    ///    - a name given twice;
    ///    - how many it carries: [`BuildError::InvalidOutputCount`] for a count, a
    ///      least or a most no firing can keep to, and for an arc into a place
    ///      with a capacity that has no most, or one above it, alone or with the
    ///      other arcs into that place; and [`BuildError::OutputNamesNoTakingArc`].
    ///      An inhibitor arc is not judged against a capacity;
    ///    - [`BuildError::DuplicateOutputPlace`] at the second of two that both
    ///      carry new tokens into one place, or both pass on one input arc, and
    ///      [`BuildError::ArcsOfAllShareRoom`];
    ///    - what the transition function gives it: [`BuildError::OutputDoesNotFit`]
    ///      where its type gives another number of tokens, or new tokens to an arc
    ///      that passes on, and [`BuildError::AmbiguousOutput`] and
    ///      [`BuildError::UnreachableOutput`] of a function that
    ///      [routes](crate::RoutedOutput) its outputs by type.
    /// 6. Then its completion criteria, and for each, in this order, its limits and its
    ///    filter: [`BuildError::CompletionCriterionRefused`].
    /// 7. Last, only if it was asked for, [`BuildError::Cycle`] from
    ///    [`assert_acyclic`](NetBuilder::assert_acyclic).
    ///
    /// Nothing is judged by what is refused for itself: an arc by a place that is
    /// not there or by a limit that is none, say, or an output arc by the number of
    /// an input arc that has none. The arcs of a transition on one place are judged
    /// together where none of them is refused alone.
    pub fn build(mut self) -> Result<Net, BuildError> {
        let mut faults = std::mem::take(&mut self.faults);
        faults.leave_out(&self.stand_ins);
        let unkept = self.check_settings(&mut faults);
        self.check_places(&mut faults);
        self.check_function_names(&mut faults);
        self.settle_arcs(&unkept, &mut faults);
        self.check_transition_names(&mut faults);
        let checked: Vec<Checked> = (0..self.transitions.len())
            .map(|index| self.check_transition(index, &unkept, &mut faults))
            .collect();
        // Each least as it stands, once what no firing could ever meet is judged:
        // one that is a net parameter may be set to one that fits.
        for slot in &mut self.transitions {
            crate::arc_limits::settle(slot, &self.params);
        }
        if self.assert_no_source_transitions {
            for (index, (slot, checked)) in (0u32..).zip(self.transitions.iter().zip(&checked)) {
                if NetBuilder::takes_nothing(slot, &checked.sound) {
                    let (transition, also) = (slot.name.clone(), Box::default());
                    let refused = BuildError::SourceTransition { transition, also };
                    faults.add(At::Transition(index, OfTransition::Source), refused);
                }
            }
        }
        self.check_criteria(&mut faults);
        if self.assert_acyclic
            && let Some(path) = self.find_cycle()
        {
            let also = Box::default();
            faults.add(At::Cycle, BuildError::Cycle { path, also });
        }
        let seeds = self.read_seeds(&checked, &mut faults);
        if let Some(refused) = faults.told() {
            return Err(refused);
        }
        self.settle_transitions(checked);
        Ok(self.make(seeds))
    }

    /// What is wrong with each completion criterion. None is judged by a place that is
    /// not there, which is told of the place.
    fn check_criteria(&self, faults: &mut Faults) {
        for (index, criterion) in (0u32..).zip(&self.criteria) {
            if self.stand_ins.contains(&criterion.place) {
                continue;
            }
            let mut refuse = |refusal| {
                faults.add(
                    At::Criterion(index),
                    self.criterion_refused(criterion, refusal),
                );
            };
            let CompletionCriterion {
                place,
                at_least,
                at_most,
                filter,
            } = criterion;
            if at_least.is_none() && at_most.is_none() {
                refuse(CriterionRefusal::NoLimit);
            }
            let limits = [("at_least", *at_least), ("at_most", *at_most)];
            let mut finite = true;
            for (limit, given) in limits {
                if let Some(AnyAmount::Real(real)) = given
                    && !real.is_finite()
                {
                    finite = false;
                    let given = AnyAmount::Real(real).to_string();
                    refuse(CriterionRefusal::NotFinite { limit, given });
                }
            }
            if let (true, Some(at_least), Some(at_most)) = (finite, *at_least, *at_most)
                // Both are of the place's own type.
                && match (at_least, at_most) {
                    (AnyAmount::Whole(least), AnyAmount::Whole(most)) => least > most,
                    (AnyAmount::Real(least), AnyAmount::Real(most)) => least > most,
                    _ => false,
                }
            {
                refuse(CriterionRefusal::LeastAboveMost { at_least, at_most });
            }
            let Some(filter) = filter else {
                continue;
            };
            if let Some(over_all) = filter.over_all() {
                let name = over_all.name().to_owned();
                refuse(CriterionRefusal::FilterOverAll { name });
                continue;
            }
            if filter.asks_inside() {
                refuse(CriterionRefusal::NothingInFlightInside);
                continue;
            }
            let meta = &self.places[place.0 as usize].meta;
            let refusals = filter.refusals(false).into_iter();
            for refusal in refusals.chain(filter.refusals_on(meta, &self.params)) {
                refuse(CriterionRefusal::Filter(refusal));
            }
            if filter.designers().iter().any(|(name, _)| name.is_empty()) {
                let on = crate::completion::on_place(&meta.name, self.subnet_of(*place).as_deref());
                faults.add(
                    At::Criterion(index),
                    empty_name(Named::CriterionFunction { on }),
                );
            }
        }
    }

    /// `refusal` of `criterion`, as a fault of the net.
    fn criterion_refused(
        &self,
        criterion: &CompletionCriterion,
        refusal: CriterionRefusal,
    ) -> BuildError {
        BuildError::CompletionCriterionRefused {
            place: self.places[criterion.place.0 as usize].meta.name.clone(),
            subnet: self.subnet_of(criterion.place),
            refusal: Box::new(refusal),
            also: Box::default(),
        }
    }

    /// The name of the subnet place whose port `place` is, if it is one.
    fn subnet_of(&self, place: PlaceId) -> Option<String> {
        let window = self.places[place.0 as usize].meta.window?;
        Some(self.places[window.subnet.0 as usize].meta.name.clone())
    }

    /// Whether arcs of tokens may stand on the place at `place`: one that is
    /// there, holds tokens and is no subnet place. What does not is told of the
    /// place or of the arc, and nothing else is judged by it.
    fn holds_tokens(&self, place: PlaceId) -> bool {
        let meta = &self.places[place.0 as usize].meta;
        !meta.subnet && meta.quantity.is_none() && !self.stand_ins.contains(&place)
    }

    /// What is wrong with the net's own settings. Gives the names of the parameters
    /// whose values are refused, since a save does not keep them, by which no arc's
    /// limit is judged.
    fn check_settings(&self, faults: &mut Faults) -> Vec<String> {
        #[cfg_attr(not(feature = "serde"), allow(unused_mut))]
        let mut unkept = Vec::new();
        let mut seen = HashSet::with_capacity(self.params.len());
        for slot in &self.params {
            let at = At::Net(OfNet::Params);
            if slot.name.is_empty() {
                let type_name = slot.type_name;
                faults.add(at, empty_name(Named::Parameter { type_name }));
            } else if !seen.insert(slot.name.as_str()) {
                let refused = BuildError::DuplicateParamName {
                    name: slot.name.clone(),
                    also: Box::default(),
                };
                faults.add(at, refused);
            }
            #[cfg(feature = "serde")]
            if let Some(not_kept) = (slot.form.not_kept)(&*slot.value) {
                unkept.push(slot.name.clone());
                let refused = BuildError::ParamNotSerializable {
                    net: format!("{:?}", self.net),
                    name: slot.name.clone(),
                    why: not_kept.why,
                    also: Box::default(),
                };
                faults.add(at, refused);
            }
        }
        #[cfg(feature = "serde")]
        if self.templates.names().any(str::is_empty) {
            faults.add(At::Net(OfNet::Template), empty_name(Named::Template));
        }
        // The selector, asked of parameters alone.
        if let Some(selector) = &self.selector {
            let at = At::Net(OfNet::Selector);
            if selector.name().is_empty() {
                faults.add(at, empty_name(Named::NetSelector));
            }
            let asked = crate::guard::find_asked(
                selector.name(),
                selector.asks(),
                &selector.handed,
                None,
                &self.places,
                &self.params,
            );
            for (_, refusal) in asked.err().into_iter().flatten() {
                let refused = BuildError::SelectorRefused {
                    refusal: Box::new(refusal),
                    also: Box::default(),
                };
                faults.add(at, refused);
            }
        }
        if let Some(wait) = &self.wait_between_tries {
            let at = At::Net(OfNet::WaitBetweenTries);
            self.check_wait(wait, None, |refused| faults.add(at, refused));
            let none_waits = || {
                let mut slots = self.transitions.iter();
                slots.all(|slot| self.tries_of(slot) == 1)
            };
            // Tries of 0 are told, and the wait is not judged by them.
            if self.tries != Some(0) && none_waits() {
                let at = match self.tries {
                    Some(_) => At::Net(OfNet::Tries),
                    None => at,
                };
                let refused = BuildError::WaitWithoutTries {
                    transition: None,
                    also: Box::default(),
                };
                faults.add(at, refused);
            }
        }
        if let Some(refused) = real_time_limit_refused(None, self.real_time_limit) {
            faults.add(At::Net(OfNet::RealTimeLimit), refused);
        }
        if self.tries == Some(0) {
            let refused = BuildError::InvalidTries {
                transition: None,
                tries: 0,
                also: Box::default(),
            };
            faults.add(At::Net(OfNet::Tries), refused);
        }
        if self.clock.refused_rate().is_some() {
            let also = Box::default();
            faults.add(At::Net(OfNet::Clock), BuildError::InvalidClockRate { also });
        }
        if let Some(start) = self.clock.refused_start() {
            let also = Box::default();
            let refused = BuildError::InvalidClockStart { start, also };
            faults.add(At::Net(OfNet::Clock), refused);
        }
        let mut seen = HashSet::with_capacity(self.groups.len());
        for name in &self.groups {
            let at = At::Net(OfNet::Groups);
            if name.is_empty() {
                faults.add(at, empty_name(Named::Group));
            } else if !seen.insert(name.as_str()) {
                let (name, also) = (name.clone(), Box::default());
                faults.add(at, BuildError::DuplicateGroupName { name, also });
            }
        }
        let mut seen = HashSet::with_capacity(self.controls.len());
        for control in &self.controls {
            let at = At::Net(OfNet::Controls);
            if control.name().is_empty() {
                faults.add(at, empty_name(Named::Control));
            } else if !seen.insert(control.name()) {
                let (name, also) = (control.name().to_owned(), Box::default());
                faults.add(at, BuildError::DuplicateControlName { name, also });
            }
            self.check_control(control, faults);
        }
        unkept
    }

    /// Refuses a launch or a cancel control whose node is no transition that
    /// waits for its launch.
    fn check_control(&self, control: &crate::control::Control, faults: &mut Faults) {
        let Some(transition) = control.reservations_of() else {
            return;
        };
        let found = self.transitions.get(transition.0 as usize);
        if found.is_some_and(|slot| slot.waits_for_launch) {
            return;
        }
        let at = match found {
            Some(_) => At::Transition(transition.0, OfTransition::WaitsForLaunch),
            None => At::Net(OfNet::Controls),
        };
        let cancels = control.action() == Some(crate::control::Action::Cancel);
        let control = control.name().to_owned();
        let transition = found.map_or_else(
            || format!("{transition:?}"),
            |slot| format!("transition {:?}", slot.name),
        );
        let also = Box::default();
        let refused = if cancels {
            BuildError::CancelControlNode {
                control,
                transition,
                also,
            }
        } else {
            BuildError::LaunchControlNode {
                control,
                transition,
                also,
            }
        };
        faults.add(at, refused);
    }

    /// Hands `refuse` each reason `wait`, the net's or that of `transition`, is
    /// no wait between tries.
    fn check_wait(
        &self,
        wait: &crate::timing::Timing,
        transition: Option<&str>,
        mut refuse: impl FnMut(BuildError),
    ) {
        use crate::timing::TimingRefusal;
        let mut refused = |refusal| {
            refuse(BuildError::WaitRefused {
                transition: transition.map(str::to_owned),
                refusal: Box::new(refusal),
                also: Box::default(),
            });
        };
        if let Some(function) = wait.function_info() {
            if !function.takes_try_number() {
                refused(TimingRefusal::NotAWait {
                    name: function.name().to_owned(),
                });
            }
            for refusal in self.timing_asks_refused(function) {
                refused(TimingRefusal::Function(refusal));
            }
        }
        for refusal in wait.check(&self.params) {
            refused(refusal);
        }
        if wait
            .function_info()
            .is_some_and(|function| function.name().is_empty())
        {
            refuse(empty_name(match transition {
                None => Named::NetWait,
                Some(transition) => Named::WaitOf {
                    transition: transition.to_owned(),
                },
            }));
        }
    }

    /// Why a designer's timing cannot be handed what it asks for, of parameters
    /// alone.
    fn timing_asks_refused(
        &self,
        function: &crate::timing::TimingFunction,
    ) -> impl Iterator<Item = FunctionRefusal> + use<> {
        let asked = crate::guard::find_asked(
            function.name(),
            function.asks(),
            &function.handed,
            None,
            &self.places,
            &self.params,
        );
        let refused = asked.err().into_iter().flatten();
        refused.map(|(_, refusal)| refusal)
    }

    /// How many tries the firings of the transition in `slot` have: its own, else
    /// the net's, else 1. A firing with no function cannot fail, whatever its
    /// net sets.
    fn tries_of(&self, slot: &TransitionSlot) -> u32 {
        let of_the_net = match slot.function.is_none() {
            true => 1,
            false => self.tries.unwrap_or(1),
        };
        slot.tries.unwrap_or(of_the_net)
    }

    /// What is wrong with each place, but for the tokens it starts with. The
    /// limits of one refused for them are taken away, so that nothing is judged
    /// by them.
    fn check_places(&mut self, faults: &mut Faults) {
        let of = |index: usize, of| At::Place(index as u32, of);
        let quantities = crate::quantity_place::settle_all(&mut self.places);
        for (index, refused) in quantities {
            if !self.stand_ins.contains(&PlaceId(index as u32)) {
                faults.add(of(index, OfPlace::Capacity), refused);
            }
            crate::quantity_place::without_limits(&mut self.places[index]);
        }
        let mut seen = HashSet::with_capacity(self.places.len());
        let mut unsound = Vec::new();
        for (index, slot) in self.places.iter().enumerate() {
            let meta = &slot.meta;
            if self.stand_ins.contains(&PlaceId(index as u32)) {
                unsound.push(index);
                continue;
            }
            // A window is named by its subnet place and its port, so its name
            // is unique among its subnet's ports, not among this net's places. A
            // quantitative place tells an empty name of itself.
            if meta.window.is_none() && meta.name.is_empty() {
                if meta.quantity.is_none() {
                    let what = if meta.subnet {
                        Named::SubnetPlace
                    } else {
                        Named::Place
                    };
                    faults.add(of(index, OfPlace::Name), empty_name(what));
                }
            } else if meta.window.is_none() && !seen.insert(meta.name.as_str()) {
                let (name, also) = (meta.name.clone(), Box::default());
                let refused = BuildError::DuplicatePlaceName { name, also };
                faults.add(of(index, OfPlace::Name), refused);
            }
            // A subnet comes under this net's clock, which no net with a firing
            // reserved or in flight does.
            if let Some(subnet) = &slot.subnet
                && let Err(refusal) = subnet.net().check_landed_in_tree()
            {
                faults.add(
                    of(index, OfPlace::Type),
                    under_no_clock(&meta.name, refusal),
                );
            }
            // A window's limits are its port's, checked in its own net.
            let Some(capacity) = meta.capacity else {
                continue;
            };
            let invalid = |why: String| BuildError::InvalidPlaceLimit {
                place: meta.name.clone(),
                why,
                also: Box::default(),
            };
            let already = match meta.window {
                Some(window) => {
                    let subnet = self.places[window.subnet.0 as usize].subnet.as_ref();
                    subnet.map_or(0, |subnet| {
                        subnet.net().places[window.port.0 as usize].tokens.len()
                    })
                }
                None if capacity == 0 => {
                    let why = "declares a capacity of 0: a capacity is 1 or more";
                    faults.add(of(index, OfPlace::Capacity), invalid(why.to_owned()));
                    unsound.push(index);
                    continue;
                }
                None if meta.minimum > capacity => {
                    let why = format!(
                        "declares a minimum of {}, above its capacity of {capacity}",
                        meta.minimum
                    );
                    faults.add(of(index, OfPlace::Minimum), invalid(why));
                    unsound.push(index);
                    0
                }
                None => 0,
            };
            let tokens = already + self.seeds[index].len();
            if tokens > capacity as usize {
                let refused = BuildError::InitialMarkingOverCapacity {
                    place: meta.name.clone(),
                    capacity,
                    tokens,
                    also: Box::default(),
                };
                faults.add(of(index, OfPlace::Tokens), refused);
            }
        }
        for index in unsound {
            let meta = &mut self.places[index].meta;
            (meta.capacity, meta.minimum) = (None, 0);
        }
    }

    /// Refuses the designers' functions named as a standard one, or as another
    /// function of the net: one name stands for one function in a net, by which
    /// the wire and a drawing know it.
    fn check_function_names(&self, faults: &mut Faults) {
        let mut named = std::collections::HashMap::new();
        for (name, given, at, function) in self.designers() {
            if name.is_empty() {
                continue; // told for that
            }
            let timing = matches!(function, Designed::Timing(..));
            let binding = matches!(function, Designed::Binding(..));
            if STANDARD.contains(&name)
                || Comparison::named(name).is_some()
                || (timing && STANDARD_TIMINGS.contains(&name))
                || (binding && STANDARD_BINDING_FUNCTIONS.contains(&name))
            {
                let refused = BuildError::StandardFunctionName {
                    name: name.to_owned(),
                    also: Box::default(),
                };
                faults.add(at, refused);
                continue;
            }
            match named.entry(name) {
                std::collections::hash_map::Entry::Vacant(free) => {
                    free.insert((given, at, function));
                }
                std::collections::hash_map::Entry::Occupied(taken) => {
                    let (first, first_at, theirs) = taken.get();
                    if let Some(why) = function.differs_from(theirs, &given, first) {
                        let refused = BuildError::DuplicateFunctionName {
                            name: name.to_owned(),
                            given: Box::new(given),
                            first: Box::new(first.clone()),
                            why,
                            also: Box::default(),
                        };
                        faults.add(at.max(*first_at), refused);
                    }
                }
            }
        }
    }

    /// Settles the numbers of the arcs of every transition, and tells what is
    /// wrong with those of amounts, and with the limits of those of all tokens. A
    /// batch whose least is refused is judged from here on as one of 1.
    fn settle_arcs(&mut self, unkept: &[String], faults: &mut Faults) {
        for (index, slot) in self.transitions.iter_mut().enumerate() {
            let at = |of| At::Transition(index as u32, of);
            if let Some(batch) = &mut slot.batch {
                let bounds = 1..=Batch::LARGEST;
                let most_fits = |most: u64| bounds.contains(&most) && most >= batch.at_least;
                if !bounds.contains(&batch.at_least)
                    || batch.at_most.is_some_and(|most| !most_fits(most))
                {
                    let refused = BuildError::InvalidBatch {
                        transition: slot.name.clone(),
                        at_least: batch.at_least,
                        at_most: batch.at_most,
                        also: Box::default(),
                    };
                    faults.add(at(OfTransition::Batch), refused);
                }
                if !bounds.contains(&batch.at_least) {
                    batch.at_least = 1;
                }
            }
            for (part, reason) in
                crate::amount_arcs::settle(slot, &self.places, (&self.params, unkept))
            {
                let refused = BuildError::AmountArcsRefused {
                    reasons: vec![reason],
                    also: Box::default(),
                };
                faults.add(at(part.of(slot)), refused);
            }
            // What each output arc declares, which the limits of the arcs they
            // follow are judged against; checked with the rest of it below.
            for (arc, declared) in self.declared[index].iter().enumerate() {
                slot.output_counts[arc] =
                    crate::reach::declared_count(declared).unwrap_or(crate::arc::OutputCount::ONE);
                slot.passes_on[arc].clone_from(&declared.passes_on);
            }
            crate::arc_limits::settle_mosts(slot, &self.params);
        }
    }

    /// Refuses the transitions with no name or with that of an earlier one.
    fn check_transition_names(&self, faults: &mut Faults) {
        let mut seen = HashSet::with_capacity(self.transitions.len());
        for (index, slot) in (0u32..).zip(&self.transitions) {
            let at = At::Transition(index, OfTransition::Name);
            if slot.name.is_empty() {
                faults.add(at, empty_name(Named::Transition));
            } else if !seen.insert(slot.name.as_str()) {
                let (name, also) = (slot.name.clone(), Box::default());
                faults.add(at, BuildError::DuplicateTransitionName { name, also });
            }
        }
    }

    /// The transition at `index` checked, and what is wrong with it told.
    fn check_transition(&self, index: usize, unkept: &[String], faults: &mut Faults) -> Checked {
        let slot = &self.transitions[index];
        let mut refused: Refused = Vec::new();
        self.check_transition_settings(index, &mut refused);
        let stands = |name: &str| crate::arc_limits::as_it_stands(&self.params, name);
        let limits = crate::arc_limits::of_each_arc(slot, stands);
        // The input arcs whose numbers are refused, by which nothing else is judged.
        let mut sound: Vec<bool> = (slot.inputs.iter())
            .map(|&(_, kind)| kind.count != Count::Number(0))
            .collect();
        for contradiction in &limits {
            if let Part::Input(arc) = contradiction.of {
                sound[arc] = false;
            }
        }
        let followed = crate::arc_limits::followed(slot, stands);
        let of_unkept = |name: &String| unkept.contains(name);
        for contradiction in limits.into_iter().chain(followed) {
            if contradiction.parameters.iter().any(of_unkept) {
                continue; // told of the parameter
            }
            let limits = BuildError::ArcLimitsRefused {
                reasons: vec![contradiction.why],
                also: Box::default(),
            };
            refused.push((contradiction.of, limits));
        }
        self.check_inputs(slot, &sound, &mut refused);
        let is_sound = |arc: usize| sound[arc];
        let reach_rules = super::outputs::resolve_reaches(slot, &is_sound, &mut refused);
        let functions = self.check_functions_of_arcs(slot, &reach_rules, &mut refused);
        let decides = match &functions.binding {
            Some(binding) => binding.decides.clone(),
            None => crate::binding_function::decided_as_declared(slot),
        };
        let outputs = self.check_outputs(index, &sound, &decides, &mut refused);
        for (part, refusal) in refused {
            faults.add(At::Transition(index as u32, part.of(slot)), refusal);
        }
        Checked {
            functions,
            outputs: outputs.into_iter().flatten().collect(),
            reach_rules,
            whole: super::outputs::whole_arcs(slot, &self.declared[index]),
            sound,
        }
    }

    /// What is wrong with the settings of the transition at `index`, but for what
    /// its functions ask of its arcs.
    fn check_transition_settings(&self, index: usize, refused: &mut Refused) {
        use OfTransition as Of;
        let slot = &self.transitions[index];
        let named = || slot.name.clone();
        let mut refuse = |of: Of, refusal: BuildError| refused.push((Part::Setting(of), refusal));
        // The functions named by the empty string, but for its arcs' filters.
        let unnamed = [
            (
                slot.placement_function
                    .as_ref()
                    .map(|(name, _)| name.as_str()),
                Of::PlacementFunction,
                Named::PlacementOf {
                    transition: named(),
                },
            ),
            (
                slot.binding_function.as_ref().map(|each| each.own_name()),
                Of::BindingFunction,
                Named::BindingFunctionOf {
                    transition: named(),
                },
            ),
            (
                slot.priority.function().map(|each| each.name()),
                Of::Priority,
                Named::PriorityOf {
                    transition: named(),
                },
            ),
            (
                timing_name(slot.timing.as_ref()),
                Of::Timing,
                Named::TimingOf {
                    transition: named(),
                },
            ),
            (
                timing_name(slot.net_time_deadline.as_ref()),
                Of::NetTimeDeadline,
                Named::DeadlineOf {
                    transition: named(),
                },
            ),
        ];
        for (name, of, what) in unnamed {
            if name.is_some_and(str::is_empty) {
                refuse(of, empty_name(what));
            }
        }
        let mut guards = slot.guard.iter().flat_map(GuardInfo::designers);
        if guards.any(|(name, _)| name.is_empty()) {
            let transition = named();
            refuse(Of::Guard, empty_name(Named::Function { transition }));
        }
        if let PriorityInfo::Number(number) = &slot.priority
            && !number.is_finite()
        {
            let (transition, also) = (named(), Box::default());
            refuse(
                Of::Priority,
                BuildError::InvalidPriority { transition, also },
            );
        }
        if let Some(timing) = &slot.timing {
            for refusal in self.timing_refused(timing) {
                let refusal = BuildError::TimingRefused {
                    transition: named(),
                    refusal: Box::new(refusal),
                    also: Box::default(),
                };
                refuse(Of::Timing, refusal);
            }
        }
        if let Some(deadline) = &slot.net_time_deadline {
            for refusal in self.timing_refused(deadline) {
                let refusal = BuildError::DeadlineRefused {
                    transition: named(),
                    refusal: Box::new(refusal),
                    also: Box::default(),
                };
                refuse(Of::NetTimeDeadline, refusal);
            }
        }
        if let Some(wait) = &slot.wait_between_tries {
            self.check_wait(wait, Some(&slot.name), |refusal| {
                refuse(Of::WaitBetweenTries, refusal);
            });
            if self.tries_of(slot) == 1 {
                let of = match slot.tries {
                    Some(_) => Of::Tries,
                    None => Of::WaitBetweenTries,
                };
                let refusal = BuildError::WaitWithoutTries {
                    transition: Some(named()),
                    also: Box::default(),
                };
                refuse(of, refusal);
            }
        }
        for arg in &slot.args {
            let ArgSource::Param {
                name,
                type_id,
                type_name,
            } = arg
            else {
                continue;
            };
            let refusal = match crate::param::param_slot(&self.params, name) {
                None => BuildError::MissingParam {
                    transition: named(),
                    name: name.clone(),
                    also: Box::default(),
                },
                Some(param) if param.type_id != *type_id => BuildError::ParamTypeMismatch {
                    transition: named(),
                    name: name.clone(),
                    asked: type_name,
                    has: param.type_name,
                    also: Box::default(),
                },
                Some(_) => continue,
            };
            refuse(Of::Function, refusal);
        }
        // An interval to ask an outside reading again after: one the clock
        // counts to, and not zero, which would ask without end.
        let recheck = slot.external.as_ref().and_then(|each| each.recheck_every);
        if let Some(interval) = recheck
            && (interval.is_zero() || !crate::firing::countable(interval))
        {
            let refusal = BuildError::InvalidRecheckInterval {
                transition: named(),
                interval,
                also: Box::default(),
            };
            refuse(Of::ExternalState, refusal);
        }
        if let Some(refusal) = real_time_limit_refused(Some(&slot.name), slot.real_time_limit) {
            refuse(Of::RealTimeLimit, refusal);
        }
        // At least one firing may be in flight, or the transition could never
        // fire.
        if slot.auto_concurrency == 0 {
            let (transition, also) = (named(), Box::default());
            let refusal = BuildError::InvalidAutoConcurrency { transition, also };
            refuse(Of::AutoConcurrency, refusal);
        }
        if slot.tries == Some(0) {
            let refusal = BuildError::InvalidTries {
                transition: Some(named()),
                tries: 0,
                also: Box::default(),
            };
            refuse(Of::Tries, refusal);
        }
        // At least one transition function shares a thread, and an inline
        // function, which uses none, shares none.
        if slot.per_thread == 0 {
            let (transition, also) = (named(), Box::default());
            refuse(
                Of::PerThread,
                BuildError::InvalidPerThread { transition, also },
            );
        } else if slot.inline && slot.per_thread != 1 && !slot.function.is_async() {
            let refusal = BuildError::PerThreadInline {
                transition: named(),
                per_thread: slot.per_thread,
                also: Box::default(),
            };
            refuse(Of::PerThread, refusal);
        }
        refused.extend(async_refused(slot, &self.places));
        refused.extend(batch_refused(slot));
    }

    /// Whether none of the arcs of the transition in `slot` always takes a token
    /// or an amount, so that a firing pays for nothing. A reset arc with no least
    /// consumes, but may take nothing. An arc whose number is not `sound` is taken
    /// to be one that does.
    fn takes_nothing(slot: &TransitionSlot, sound: &[bool]) -> bool {
        let mut inputs = slot.inputs.iter().zip(sound);
        let mut amounts = slot.amount_arcs(AmountArcDoes::Take);
        !inputs.any(|((_, kind), sound)| kind.always_consumes() || (kind.consumes() && !sound))
            && !amounts.any(DeclaredAmount::always_takes)
    }

    /// Each reason `timing` is no timing or net-time deadline: its fixed arguments,
    /// the parameters it reads, and a designer's function's asks.
    fn timing_refused(&self, timing: &crate::timing::Timing) -> Vec<crate::timing::TimingRefusal> {
        use crate::timing::TimingRefusal;
        if timing.is_wait_alone() {
            return vec![TimingRefusal::WaitAlone {
                timing: timing.to_string(),
            }];
        }
        let mut refused = timing.check(&self.params);
        if let Some(function) = timing.function_info() {
            let asks = self.timing_asks_refused(function);
            refused.extend(asks.map(TimingRefusal::Function));
        }
        refused
    }

    /// The arcs of `slot` that take from a place, or put into one, each by its
    /// name: those of tokens and then those of amounts.
    fn named_arcs(slot: &TransitionSlot, input: bool) -> Vec<(Part, &String)> {
        let of_tokens = match input {
            true => &slot.input_names,
            false => &slot.output_names,
        };
        let part = if input { Part::Input } else { Part::Output };
        let of_tokens = of_tokens.iter().enumerate();
        let amounts = slot.amounts.iter().flat_map(|amounts| &amounts.arcs);
        let amounts = (amounts.enumerate()).filter(|(_, arc)| arc.does.is_input() == input);
        of_tokens
            .map(|(at, name)| (part(at), name))
            .chain(amounts.map(|(at, arc)| (Part::Amount(at), &arc.name)))
            .collect()
    }

    /// Refuses the input arcs of `slot`, or its output arcs, with no name or with
    /// that of an earlier one: an arc is known by its transition, its direction
    /// and its name.
    fn check_arc_names(slot: &TransitionSlot, input: bool, refused: &mut Refused) {
        let named = NetBuilder::named_arcs(slot, input);
        for (at, &(part, name)) in named.iter().enumerate() {
            let transition = slot.name.clone();
            if name.is_empty() {
                refused.push((part, empty_name(Named::Arc { transition })));
            } else if named[..at].iter().any(|&(_, before)| before == name) {
                let twice = BuildError::DuplicateArcName {
                    transition,
                    direction: if input { "input" } else { "output" },
                    name: name.clone(),
                    also: Box::default(),
                };
                refused.push((part, twice));
            }
        }
    }

    /// What is wrong with the input arcs of `slot`, but for the entries of their
    /// reaches and what its functions ask of them. Nothing is judged by the number
    /// of one that is not `sound`.
    fn check_inputs(&self, slot: &TransitionSlot, sound: &[bool], refused: &mut Refused) {
        NetBuilder::check_arc_names(slot, true, refused);
        // An input's name and a parameter's are both names a
        // definition lists a transition's inputs by.
        for (part, name) in NetBuilder::named_arcs(slot, true) {
            if !name.is_empty() && self.params.iter().any(|param| param.name == *name) {
                let refusal = BuildError::InputNamedAsParam {
                    transition: slot.name.clone(),
                    name: name.clone(),
                    also: Box::default(),
                };
                refused.push((part, refusal));
            }
        }
        for (second, refusal) in crate::sharing::check(slot, &self.places) {
            refused.push((Part::Input(second), refusal));
        }
        // The places where an arc of the transition is refused by the place's
        // limits, or has no number: a later one there is judged alone.
        let mut judged: Vec<PlaceId> = Vec::new();
        for (arc, &(place, kind)) in slot.inputs.iter().enumerate() {
            let meta = arc_meta(&self.places, place);
            // A read arc may name a subnet place, and then reads the whole subnet.
            let on_a_subnet = self.places[place.0 as usize].meta.subnet;
            let whole = on_a_subnet && kind.does == Does::Read && kind.count == Count::One;
            let mut refuse = |refusal: BuildError| refused.push((Part::Input(arc), refusal));
            let (transition, name) = (&slot.name, &slot.input_names[arc]);
            if kind.count == Count::Number(0) {
                let why = if kind.inhibits() {
                    "an inhibitor arc's count is 1 or more, since no place holds fewer tokens \
                     than none"
                } else {
                    "a take or a read arc's list_of is 1 or more"
                };
                refuse(BuildError::InvalidCount {
                    transition: transition.clone(),
                    arc: name.clone(),
                    count: 0,
                    why: why.to_owned(),
                    also: Box::default(),
                });
            }
            // A subnet place holds no tokens, so any other arc on it would
            // read or write nothing. The typed API cannot make one (a
            // `SubnetRef` is no `PlaceRef`), so this is the defence behind
            // that.
            if on_a_subnet && !whole {
                refuse(BuildError::ArcOnSubnetPlace {
                    transition: transition.clone(),
                    place: meta.name.clone(),
                    also: Box::default(),
                });
            }
            let on_tokens = self.holds_tokens(place) || whole;
            if let Some(filter) = &slot.filters[arc] {
                // A filter over all stands alone on an arc that takes or
                // reads all, and nowhere else.
                let alone = matches!(kind.count, Count::All { .. }) && !kind.inhibits();
                let mut refusals = filter.refusals(alone);
                if on_tokens {
                    refusals.extend(filter.refusals_on(meta, &self.params));
                }
                for refusal in refusals {
                    refuse(BuildError::FilterRefused {
                        transition: transition.clone(),
                        arc: name.clone(),
                        refusal: Box::new(refusal),
                        also: Box::default(),
                    });
                }
                if filter.designers().iter().any(|(name, _)| name.is_empty()) {
                    let transition = transition.clone();
                    refuse(empty_name(Named::Function { transition }));
                }
            }
            // A reach is declared by an arc that takes, into the nets a
            // place's tokens carry, so a place that holds none has nothing
            // to reach, and a name is not empty.
            let reach = &slot.reaches[arc];
            if !reach.is_empty() {
                if !kind.consumes() {
                    refuse(BuildError::ReachOnArcThatDoesNotTake {
                        transition: transition.clone(),
                        arc: name.clone(),
                        place: meta.name.clone(),
                        also: Box::default(),
                    });
                } else if on_tokens && meta.nested.is_none() {
                    refuse(BuildError::ReachIntoNoNets {
                        transition: transition.clone(),
                        place: meta.name.clone(),
                        also: Box::default(),
                    });
                }
                if reach.iter().any(|reach| reach.place.is_empty()) {
                    refuse(BuildError::EmptyReachName {
                        transition: transition.clone(),
                        place: meta.name.clone(),
                        also: Box::default(),
                    });
                }
            }
            // An arc that cancels what is reserved takes, from a place whose
            // tokens carry nets.
            if slot.cancels_reserved[arc] {
                let (transition, arc) = (transition.clone(), name.clone());
                let (place, also) = (meta.name.clone(), Box::default());
                if !kind.consumes() {
                    refuse(BuildError::CancelsReservedOnArcThatDoesNotTake {
                        transition,
                        arc,
                        place,
                        also,
                    });
                } else if on_tokens && meta.nested.is_none() {
                    refuse(BuildError::CancelsReservedInNoNets {
                        transition,
                        arc,
                        place,
                        also,
                    });
                }
            }
            if !sound[arc] {
                judged.push(place);
            } else if let Some(refusal) =
                never_present(slot, arc, &self.places, judged.contains(&place))
            {
                refuse(refusal);
                judged.push(place);
            }
        }
    }

    /// The guard, the binding function and the priority of `slot`, each checked
    /// against what its arcs and the net's parameters hand it. What is refused of
    /// an arc is told at the arc, of several at the last, and not where one of
    /// them stands on a place that is not there.
    fn check_functions_of_arcs(
        &self,
        slot: &TransitionSlot,
        reach_rules: &[Vec<OutputRule>],
        refused: &mut Refused,
    ) -> Functions {
        let inputs = NetBuilder::named_arcs(slot, true);
        let outputs = NetBuilder::named_arcs(slot, false);
        let stands = |part: Part| match part {
            Part::Input(arc) => self.holds_tokens(slot.inputs[arc].0),
            Part::Output(arc) => self.holds_tokens(slot.outputs[arc]),
            Part::Setting(_) | Part::Amount(_) => true,
        };
        // Where a refusal of a setting that names these arcs is told.
        let told_at = |setting: OfTransition, names: &[String], with_outputs: bool| {
            let mut last = Part::Setting(setting);
            for name in names {
                let called = |arcs: &[(Part, &String)]| {
                    let found = arcs.iter().find(|&&(_, other)| other == name);
                    found.map(|&(part, _)| part)
                };
                let output = || called(&outputs).filter(|_| with_outputs);
                let Some(part) = called(&inputs).or_else(output) else {
                    continue;
                };
                if !stands(part) {
                    return None;
                }
                last = last.later(part, slot);
            }
            Some(last)
        };
        let guard = crate::guard::check(slot, &self.places, &self.params);
        let amount_arcs = || slot.amounts.iter().flat_map(|amounts| &amounts.arcs);
        let guard = guard.unwrap_or_else(|refusals| {
            for (arcs, refusal) in refusals {
                let follows = match &refusal {
                    // One of all is refused on a batch transition for that.
                    GuardRefusal::NotOneTokenATime { arc } => {
                        let at = slot.input_names.iter().position(|name| name == arc);
                        at.is_some_and(|at| slot.inputs[at].1.takes_every())
                    }
                    // One of an amount, which has no key, is told of the arc.
                    GuardRefusal::NoSuchArc { arc } => {
                        amount_arcs().any(|each| each.does.is_input() && each.name == *arc)
                    }
                    _ => false,
                };
                if follows {
                    continue;
                }
                let refusal = BuildError::GuardRefused {
                    transition: slot.name.clone(),
                    refusal: Box::new(refusal),
                    also: Box::default(),
                };
                let part = told_at(OfTransition::Guard, &arcs, false);
                refused.extend(part.map(|part| (part, refusal)));
            }
            crate::guard::Checked::default()
        });
        // One on a batch transition is refused with its batch.
        let binding = match slot.batch {
            Some(_) => Ok(None),
            None => crate::binding_function::check(slot, &self.places, &self.params, reach_rules),
        };
        let binding = binding.unwrap_or_else(|refusals| {
            for (arcs, refusal) in refusals {
                let follows = match &refusal {
                    // One that takes an amount is told of the arc.
                    BindingFunctionRefusal::NotAnArcOfAll { arc, .. } => amount_arcs()
                        .any(|each| each.does == AmountArcDoes::Take && each.name == *arc),
                    // What an arc names wrongly is told of the arc.
                    BindingFunctionRefusal::GivesUndecided { name, .. } => {
                        amount_arcs().any(|each| each.amount_name() == Some(name))
                    }
                    _ => false,
                };
                if follows {
                    continue;
                }
                let mut part = told_at(OfTransition::BindingFunction, &arcs, true);
                if let BindingFunctionRefusal::InputAndOutput { name, .. } = &refusal {
                    let output = outputs.iter().find(|&&(_, other)| other == name);
                    part = part.zip(output).map(|(_, &(output, _))| output);
                }
                let refusal = BuildError::BindingFunctionRefused {
                    transition: slot.name.clone(),
                    refusal: Box::new(refusal),
                    also: Box::default(),
                };
                refused.extend(part.map(|part| (part, refusal)));
            }
            None
        });
        let priority_asked = match &slot.priority {
            PriorityInfo::Function(function) => {
                let refusals = if function.asks().is_empty() {
                    let function = function.name().to_owned();
                    Err(vec![(
                        Vec::new(),
                        FunctionRefusal::HandedNothing { function },
                    )])
                } else {
                    crate::guard::find_asked(
                        function.name(),
                        function.asks(),
                        &function.handed,
                        Some(slot),
                        &self.places,
                        &self.params,
                    )
                };
                refusals.unwrap_or_else(|refusals| {
                    for (arcs, refusal) in refusals {
                        let refusal = BuildError::PriorityRefused {
                            transition: slot.name.clone(),
                            refusal: Box::new(refusal),
                            also: Box::default(),
                        };
                        let part = told_at(OfTransition::Priority, &arcs, false);
                        refused.extend(part.map(|part| (part, refusal)));
                    }
                    Vec::new()
                })
            }
            _ => Vec::new(),
        };
        Functions {
            guard,
            binding,
            priority_asked,
        }
    }

    /// What is wrong with the output arcs of the transition at `index`, whose
    /// binding function decides the input arcs `decides`; and each as the net keeps
    /// it, `None` for one refused. Nothing is judged by the number of an input arc
    /// that is not `sound`.
    fn check_outputs(
        &self,
        index: usize,
        sound: &[bool],
        decides: &[usize],
        refused: &mut Refused,
    ) -> Vec<Option<super::outputs::Resolved>> {
        let (slot, declared) = (&self.transitions[index], &self.declared[index]);
        NetBuilder::check_arc_names(slot, false, refused);
        let holds: Vec<bool> = (slot.outputs.iter())
            .map(|&place| self.holds_tokens(place))
            .collect();
        // The arcs that carry what an earlier one into their place does.
        let mut shared: Vec<usize> = Vec::new();
        for (at, &place) in slot.outputs.iter().enumerate() {
            let meta = &self.places[place.0 as usize].meta;
            if meta.subnet {
                let refusal = BuildError::ArcOnSubnetPlace {
                    transition: slot.name.clone(),
                    place: meta.name.clone(),
                    also: Box::default(),
                };
                refused.push((Part::Output(at), refusal));
            }
            // Output arcs into one place each carry something else, so that
            // each token lands along one arc: at most one of new tokens, and
            // at most one passing on each input arc.
            let passes_on = &declared[at].passes_on;
            let mut before = (0..at).filter(|_| holds[at]);
            let alike = |&before: &usize| {
                slot.outputs[before] == place && declared[before].passes_on == *passes_on
            };
            if let Some(first) = before.find(alike) {
                let refusal = BuildError::DuplicateOutputPlace {
                    transition: slot.name.clone(),
                    place: meta.name.clone(),
                    arcs: [
                        slot.output_names[first].clone(),
                        slot.output_names[at].clone(),
                    ],
                    passes_on: passes_on.as_deref().map(Box::from),
                    also: Box::default(),
                };
                refused.push((Part::Output(at), refusal));
                shared.push(at);
            }
        }
        let is_sound = |arc: usize| sound[arc];
        let shapes = (&self.shapes[index][..], &holds[..]);
        let resolved = super::outputs::resolve(slot, declared, shapes, &is_sound, refused);
        self.check_routing(index, (&holds, &shared), refused);
        // An arc into a place with a capacity has room reserved for its most:
        // alone, and with the others into its place where each has room alone.
        let mut unfit: Vec<PlaceId> = Vec::new();
        for (at, resolved) in resolved.iter().enumerate() {
            let place = slot.outputs[at];
            let follows = resolved
                .as_ref()
                .and_then(|resolved| match resolved.rule.at_most {
                    Some(Amount::Took(arc)) => Some(arc),
                    _ => None,
                });
            let Some(resolved) = resolved.as_ref().filter(|_| follows.is_none_or(is_sound)) else {
                unfit.push(place);
                continue;
            };
            if let Some(refusal) = never_room(slot, at, resolved, &self.places) {
                refused.push((Part::Output(at), refusal));
                unfit.push(place);
            }
        }
        for (last, refusal) in never_room_together(slot, &resolved, &self.places, &unfit) {
            refused.push((Part::Output(last), refusal));
        }
        // Two arcs of all left to the default that share a room.
        for (last, refusal) in room_shared_by_default(slot, &resolved, decides, &self.places) {
            refused.push((Part::Output(last), refusal));
        }
        resolved
    }

    /// Refuses what the transition function at `index` returns by type and no one
    /// output arc carries, but for what follows from an output arc on a place that
    /// does not hold tokens (`holds`), or from two that share a place wrongly, the
    /// later of each two in `shared`. Each transition resolved its own table when it
    /// was declared, and a transition function with a placement function said
    /// whether it returns a `Placement`; this is where the index an output arc was
    /// known by becomes its name and its place's.
    fn check_routing(
        &self,
        index: usize,
        (holds, shared): (&[bool], &[usize]),
        refused: &mut Refused,
    ) {
        let slot = &self.transitions[index];
        let lost = holds.contains(&false);
        for problem in &self.routing[index] {
            let (transition, also) = (slot.name.clone(), Box::default());
            refused.push(match *problem {
                RoutingProblem::TransitionFunctionGivesPlacement => (
                    Part::Setting(OfTransition::Function),
                    BuildError::TransitionFunctionGivesPlacement { transition, also },
                ),
                _ if lost => continue,
                RoutingProblem::Unroutable { type_name } => (
                    Part::Setting(OfTransition::Function),
                    BuildError::UnroutableOutput {
                        transition,
                        type_name,
                        also,
                    },
                ),
                RoutingProblem::Ambiguous { ref outputs, .. }
                    if outputs.iter().any(|at| shared.contains(at)) =>
                {
                    continue;
                }
                RoutingProblem::Ambiguous {
                    type_name,
                    ref outputs,
                } => (
                    Part::Output(outputs[outputs.len() - 1]),
                    BuildError::AmbiguousOutput {
                        transition,
                        type_name,
                        arcs: outputs
                            .iter()
                            .map(|&at| slot.output_names[at].clone())
                            .collect(),
                        also,
                    },
                ),
                RoutingProblem::Unreachable { output } => {
                    let place = slot.outputs[output].0 as usize;
                    let refusal = BuildError::UnreachableOutput {
                        transition,
                        arc: slot.output_names[output].clone(),
                        place: self.places[place].meta.name.clone(),
                        also,
                    };
                    (Part::Output(output), refusal)
                }
            });
        }
    }

    /// The tokens each place starts with, each with its keys, asked once: `None`
    /// for one refused, for a key that cannot be read or a net it carries, each of
    /// which is told.
    fn read_seeds(&mut self, checked: &[Checked], faults: &mut Faults) -> Vec<Vec<Seed>> {
        let seeds = std::mem::take(&mut self.seeds);
        let mut read = Vec::with_capacity(seeds.len());
        for (index, mut tokens) in seeds.into_iter().enumerate() {
            let place = PlaceId(index as u32);
            let meta = &self.places[index].meta;
            if self.stand_ins.contains(&place) {
                read.push(Vec::new());
                continue;
            }
            // Whatever a seeded token's inner nets logged while they were
            // being set up is setup too (DESIGN §4.1).
            if let Some(nested) = meta.nested {
                for token in &mut tokens {
                    forget_inner_events(nested, token);
                }
                self.check_nets_of_tokens(place, nested, &tokens, checked, faults);
            }
            let keyed = tokens.into_iter().map(|token| {
                let mut unread = Vec::new();
                let keys = crate::outside::each_key(self.net, place, meta, &*token, &mut unread);
                for refused in unread {
                    let crate::KeyRefused { name, key, why, .. } = refused;
                    let refused = BuildError::SeedKeyRefused {
                        place: name,
                        key: key.to_owned(),
                        why,
                        also: Box::default(),
                    };
                    faults.add(At::Place(place.0, OfPlace::Tokens), refused);
                }
                (token, keys)
            });
            read.push(keyed.collect());
        }
        read
    }

    /// Refuses the nets the tokens that `place` starts with carry, those a subnet
    /// brings to its port among them: one with a firing under way, two of one name,
    /// and one that the reach of an arc that takes from `place` cannot enter, told at
    /// that arc.
    fn check_nets_of_tokens(
        &self,
        place: PlaceId,
        nested: crate::nested::NestedVtable,
        seeds: &[ErasedToken],
        checked: &[Checked],
        faults: &mut Faults,
    ) {
        let meta = &self.places[place.0 as usize].meta;
        let name = meta.name.as_str();
        let at = At::Place(place.0, OfPlace::Tokens);
        // The net that holds them, and the place there: a port's own arcs take
        // from it too.
        let port = meta.window.map(|window| {
            let subnet = self.places[window.subnet.0 as usize].subnet.as_deref();
            let subnet = subnet.expect("a window's place holds a subnet");
            (subnet.net(), window.port)
        });
        let of_the_port = port.into_iter().flat_map(|(net, port)| {
            let tokens = net.places[port.0 as usize].tokens.iter();
            tokens.map(|(_, token)| token)
        });
        let every: Vec<(&ErasedToken, bool)> = (of_the_port.map(|token| (token, false)))
            .chain(seeds.iter().map(|token| (token, true)))
            .collect();
        for &(token, is_new) in &every {
            let nets = (nested.nets)(&**token);
            if is_new {
                for (_, inner) in &nets {
                    if let Err(refusal) = inner.check_landed_in_tree() {
                        faults.add(at, under_no_clock(name, refusal));
                    }
                }
            }
            let mut refuse = |refusal| faults.add(at, starts_without_most(name, refusal));
            crate::net::names_shared(name, &nets, &mut refuse);
            if let (true, Some((net, port))) = (is_new, port) {
                net.reach_refusals(port, &nets, &mut refuse);
            }
        }
        let slots = (0u32..).zip(self.transitions.iter().zip(checked));
        for (transition, (slot, checked)) in slots {
            for (arc, &(from, kind)) in slot.inputs.iter().enumerate() {
                if from != place || !kind.consumes() {
                    continue;
                }
                let at = At::Transition(transition, OfTransition::Input(arc as u32));
                for (reach, rule) in slot.reaches[arc].iter().zip(&checked.reach_rules[arc]) {
                    let reached = crate::net::Reached {
                        transition: &slot.name,
                        arc: &slot.input_names[arc],
                        place: &reach.place,
                        no_most: rule.at_most.is_none(),
                    };
                    for &(token, _) in &every {
                        let nets = (nested.nets)(&**token);
                        reached.refusals(name, &nets, &mut |refusal| {
                            faults.add(at, starts_without_most(name, refusal));
                        });
                    }
                }
            }
        }
    }

    /// Keeps in each transition what checking it found, and what it does not say
    /// of its own.
    fn settle_transitions(&mut self, checked: Vec<Checked>) {
        let net_tries = self.tries;
        let real_time_limit = self
            .real_time_limit
            .unwrap_or(crate::DEFAULT_REAL_TIME_LIMIT);
        let net_switch = self.switched_off_when_failed.unwrap_or(false);
        for (slot, checked) in self.transitions.iter_mut().zip(checked) {
            let Checked {
                functions,
                outputs,
                reach_rules,
                whole,
                sound: _,
            } = checked;
            let Functions {
                guard,
                binding,
                priority_asked,
            } = functions;
            slot.pins = guard.pins;
            slot.whole = whole;
            slot.asked = guard.asked;
            slot.chosen_by_binding_function = (0..slot.inputs.len())
                .map(|arc| {
                    binding
                        .as_ref()
                        .is_some_and(|binding| binding.decides.contains(&arc))
                })
                .collect();
            slot.binding = binding;
            slot.priority_asked = priority_asked;
            for (at, resolved) in outputs.into_iter().enumerate() {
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
            slot.real_time_limit.get_or_insert(real_time_limit);
            // Its tries, its wait between them and whether a failure switches it
            // off: its own, else the net's, else the default, each on its own. A
            // firing with no function cannot fail, whatever its net sets.
            let has_function = !slot.function.is_none();
            let of_the_net = net_tries.filter(|_| has_function).unwrap_or(1);
            let tries = *slot.tries.get_or_insert(of_the_net);
            slot.wait_between_tries = (tries > 1).then(|| {
                let own = slot.wait_between_tries.take();
                own.or_else(|| self.wait_between_tries.clone())
                    .unwrap_or_else(|| {
                        crate::timing::Timing::doubling(std::time::Duration::from_secs(1))
                    })
            });
            slot.switched_off_when_failed
                .get_or_insert(net_switch && has_function);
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
            slot.tells_subnets = slot.outputs.iter().any(|place| {
                let window = self.places[place.0 as usize].meta.window;
                window.is_some_and(|Window { subnet, port }| {
                    let subnet = self.places[subnet.0 as usize].subnet.as_deref();
                    let criteria =
                        subnet.map_or(&[][..], |subnet| subnet.net().completion_criteria());
                    criteria.iter().any(|criterion| criterion.place == port)
                })
            });
        }
    }

    /// The net, everything in it checked, with the tokens it starts with.
    fn make(mut self, seeds: Vec<Vec<Seed>>) -> Net {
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

        // The subnets that a read arc reads whole, and who waits for whom at each.
        for at in 0..self.places.len() {
            let place = PlaceId(at as u32);
            let every =
                || (0..self.transitions.len()).map(|index| (index, &self.transitions[index]));
            let reads = |slot: &TransitionSlot| slot.inputs.iter().any(|(on, _)| *on == place);
            let id = |index: usize| TransitionId::new(index as u32);
            if !self.places[at].meta.subnet || !every().any(|(_, slot)| reads(slot)) {
                continue;
            }
            let whole = every().filter(|(_, slot)| reads(slot));
            let whole: Vec<TransitionId> = whole.map(|(index, _)| id(index)).collect();
            let changed_by = every().filter(|(_, slot)| {
                crate::whole_subnet::port_use(slot, &self.places, place).is_some()
            });
            let changed_by: Vec<TransitionId> = changed_by.map(|(index, _)| id(index)).collect();
            for transition in whole.iter().chain(&changed_by) {
                let apart = &mut self.transitions[transition.0 as usize].apart;
                if !apart.contains(&place) {
                    *apart = apart.iter().copied().chain([place]).collect();
                }
            }
            let subnet = self.places[at].subnet.as_deref_mut();
            let subnet = subnet.expect("a subnet place holds its subnet");
            subnet.through.extend(&whole);
            subnet.through.sort_unstable();
            subnet.through.dedup();
            (subnet.whole, subnet.changed_by) = (whole, changed_by);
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
                let subnet = self.places[window.subnet.0 as usize]
                    .subnet_net_mut()
                    .expect("a window's place holds a subnet");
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
        let waits_for_nets = (0..self.transitions.len())
            .filter(|&index| {
                self.transitions[index].inputs.iter().any(|&(place, kind)| {
                    !kind.inhibits() && arc_meta(&self.places, place).nested.is_some()
                })
            })
            .collect();
        let kept = crate::kept::Kept::new(
            &self.places,
            &self.transitions,
            &params,
            self.criteria.into(),
        );
        // The library's keys that an arc of the net filters on at each place.
        let mut shown = vec![ShownNetKeys::default(); self.places.len()];
        for transition in &self.transitions {
            for ((place, _), filter) in transition.inputs.iter().zip(&transition.filters) {
                let at = place.0 as usize;
                let names = filter.iter().flat_map(Filter::keys);
                for key in names.filter_map(|name| self.places[at].meta.net_key(name)) {
                    match key {
                        NetKey::Quiescent => shown[at].quiescent = true,
                        NetKey::Completed => shown[at].completed = true,
                    }
                }
            }
        }
        for (slot, which) in self.places.iter_mut().zip(shown) {
            slot.meta.shows_net_keys = (!which.is_none()).then(|| {
                let own = slot.meta.keys.iter().flat_map(|keys| &keys.declared);
                let own = own.copied();
                std::sync::Arc::new(ShowsNetKeys {
                    listed: own.chain(which.keys().map(|key| *key.info())).collect(),
                    which,
                })
            });
        }
        let mut net = Net {
            holds_nets,
            waits_for_nets,
            id: self.net,
            takes: crate::ids::Takes::of_built(self.net),
            exposed: self.exposed,
            held: None,
            shield: None,
            inside: false,
            abandoned: Vec::new(),
            unreleased: Vec::new(),
            loaned: Vec::new(),
            elsewhere: Vec::new(),
            copied_under_way: false,
            copied_completion: None,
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
            clock: crate::clock::NetClock::new(&self.clock, self.horizon),
            thread_starter: crate::firing::start_thread,
            wake: None,
            wake_lent: None,
            last_pick: None,
            last_turn: None,
            holds: Vec::new(),
            held_still: None,
            lent_by: None,
            names: crate::runs_inside::KeptNames::default(),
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
        // The initial marking is where the net starts, not a change to report.
        for (index, tokens) in seeds.into_iter().enumerate() {
            for (token, keys) in tokens {
                net.insert_read(PlaceId(index as u32), token, keys);
            }
        }
        // Its subnets and the nets its seeds carry go by its clock.
        net.share_clock_within();
        // Its timed transitions are noted as it is made.
        net.note_waits();
        net
    }
}

/// A token a place starts with, and its key values.
type Seed = (ErasedToken, Option<crate::index::KeyValues>);

/// The functions of a transition that ask of its arcs, as they were checked.
struct Functions {
    /// The guard's pairs, which the search looks up by the index, and what its
    /// designer's guards ask for.
    guard: crate::guard::Checked,
    /// What its binding function asks for and the arcs it decides.
    binding: Option<Box<crate::binding_function::Checked>>,
    priority_asked: Vec<crate::guard::AskedInput>,
}

/// A transition checked: what the net keeps of it where nothing is refused.
struct Checked {
    functions: Functions,
    /// Each output arc, but for those refused.
    outputs: Vec<super::outputs::Resolved>,
    reach_rules: Vec<Vec<OutputRule>>,
    whole: Vec<bool>,
    /// Whether each input arc's number is one, by which others are judged.
    sound: Vec<bool>,
}

/// The name of a designer's timing.
fn timing_name(timing: Option<&crate::timing::Timing>) -> Option<&str> {
    let function = timing.and_then(crate::timing::Timing::function_info);
    function.map(crate::timing::TimingFunction::name)
}

/// Refuses a real-time limit, that of `transition` or the net's, the clock cannot
/// count to, or of zero: every firing ends in a known time.
fn real_time_limit_refused(
    transition: Option<&str>,
    limit: Option<std::time::Duration>,
) -> Option<BuildError> {
    let limit = limit.filter(|limit| limit.is_zero() || !crate::firing::countable(*limit))?;
    Some(BuildError::InvalidRealTimeLimit {
        transition: transition.map(str::to_owned),
        limit,
        also: Box::default(),
    })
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
            also: Box::default(),
        },
        other => unreachable!("only a firing reserved or in flight is refused: {other}"),
    }
}

/// What a transition that fires in batches is refused for, but for its bounds: a
/// binding function; then, arc by arc, an arc that takes all, a reach, and an arc
/// that takes one token and declares no list; or no arc that takes at all. What it
/// may not declare of amounts is told as its arcs are settled
/// ([`settle`](crate::amount_arcs::settle)).
fn batch_refused(transition: &TransitionSlot) -> Refused {
    let mut refused = Refused::new();
    if transition.batch.is_none() {
        return refused;
    }
    let batch = Part::Setting(OfTransition::Batch);
    if let Some(refusal) = crate::binding_function::refused_on_batch(transition) {
        let refusal = BuildError::BindingFunctionRefused {
            transition: transition.name.clone(),
            refusal: Box::new(refusal),
            also: Box::default(),
        };
        refused.push((batch, refusal));
    }
    let of = |arc: Option<&String>, why: String| BuildError::BatchRefused {
        transition: transition.name.clone(),
        arc: arc.cloned(),
        why,
        also: Box::default(),
    };
    for (at, &(_, kind)) in transition.inputs.iter().enumerate() {
        let name = &transition.input_names[at];
        let mut refuse = |why: String| refused.push((Part::Input(at), of(Some(name), why)));
        if kind.takes_every() {
            refuse(format!(
                "its arc {name:?} takes every token: an arc of a batch transition takes a \
                 number, declared with list_of, for each time"
            ));
        }
        if !transition.reaches[at].is_empty() {
            refuse(format!(
                "its arc {name:?} reaches into the nets its tokens carry: a batch \
                 transition declares no reach"
            ));
        }
        if kind.does == Does::Take && kind.count == Count::One {
            refuse(format!(
                "its arc {name:?} takes one token and declares no list: declare list_of(1), \
                 so that its function is handed a list of a token for each time"
            ));
        }
    }
    let takes = transition.inputs.iter().any(|(_, kind)| kind.consumes());
    if !takes && !crate::amount_arcs::takes_an_amount(transition) {
        let why = "takes no number of tokens and no amount: its times are counted in the tokens or \
                   the amounts each time takes, so declare an arc that takes a number, a TakeArc \
                   with list_of, or a fixed amount, take(n) on the place's handle";
        refused.push((batch, of(None, why.to_owned())));
    }
    refused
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
/// ([`never_present_together`]). An inhibitor arc needs nothing present. `alone`
/// leaves out the arcs before it: one of them on its place is refused, or has no
/// number.
fn never_present(
    transition: &TransitionSlot,
    at: usize,
    places: &[PlaceSlot],
    alone: bool,
) -> Option<BuildError> {
    let (place, kind) = transition.inputs[at];
    let meta = &places[place.0 as usize].meta;
    let capacity = meta.capacity?;
    let takes_a_number = |kind: ArcKind| kind.does == Does::Take && kind.count.weight().is_some();
    let counted = if alone { at..at } else { 0..at };
    if !kind.inhibits()
        && transition.inputs[counted.clone()]
            .iter()
            .any(|&(other, other_kind)| {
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
        also: Box::default(),
    };
    let least = |at_least: u32, why: String| BuildError::InvalidAtLeast {
        transition: transition.name.clone(),
        arc: transition.input_names[at].clone(),
        at_least,
        why,
        also: Box::default(),
    };
    // The take arcs before it on its place, each with its number, and the
    // words that name them: none, one, or several between them.
    let before: Vec<(&str, u32)> = transition.inputs[counted.clone()]
        .iter()
        .zip(&transition.input_names[counted])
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
    if let (Some(least), Does::Take, Some(n)) =
        (least_times(transition), kind.does, kind.count.weight())
    {
        let together = u128::from(u64::from(n) + taken_before) * u128::from(least);
        if together <= u128::from(gives) {
            return None;
        }
        let with = others(" a time")
            .map_or_else(String::new, |others| format!("together with {others}, "));
        return Some(count(
            n,
            format!(
                "{with}a batch firing of the transition does it at least {least} times, so it takes \
                 {together} tokens from place {:?}, which has a capacity of {capacity}{keeps}, so \
                 it never has {together} to give, and the transition could never be enabled",
                meta.name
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

/// The least times a batch firing of `transition` does it, where that is more
/// than one: a batch of at least one time is judged as a single firing is.
fn least_times(transition: &TransitionSlot) -> Option<u64> {
    let least = transition.batch?.at_least;
    (least > 1).then_some(least)
}

/// The refusal owed to two arcs of all of `transition` that its binding
/// function, deciding the arcs `decides`, leaves to the default, where
/// output arcs into one place with a capacity, a window's its port's,
/// follow the numbers of both, passing their tokens on or carrying as many
/// new ones (`places.md` 11): how the default would share that room
/// between them is not settled. One for each such place in output order, with the
/// last output arc into it, naming the first two such arcs in declaration order.
/// One arc of all followed by several output arcs into one place is not refused,
/// nor is an output arc that is itself refused, `None` among those `resolved`.
fn room_shared_by_default(
    transition: &TransitionSlot,
    resolved: &[Option<super::outputs::Resolved>],
    decides: &[usize],
    places: &[PlaceSlot],
) -> Vec<(usize, BuildError)> {
    let left: Vec<usize> = (0..transition.inputs.len())
        .filter(|&arc| transition.inputs[arc].1.takes_every() && !decides.contains(&arc))
        .collect();
    if left.len() < 2 {
        return Vec::new();
    }
    // Each place with a capacity, by its first output arc, and the arcs
    // left to the default whose numbers output arcs into it follow.
    let mut feeding: Vec<(PlaceId, Vec<usize>)> = Vec::new();
    for (resolved, &place) in resolved.iter().zip(&transition.outputs) {
        let most = resolved.as_ref().and_then(|each| each.rule.at_most);
        let Some(Amount::Took(arc)) = most else {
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
    let shared = feeding.into_iter().filter(|(_, arcs)| arcs.len() > 1);
    shared
        .filter_map(|(place, mut arcs)| {
            arcs.sort_unstable();
            let meta = &places[place.0 as usize].meta;
            let refusal = BuildError::ArcsOfAllShareRoom {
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
                also: Box::default(),
            };
            let last = transition.outputs.iter().rposition(|into| *into == place)?;
            Some((last, refusal))
        })
        .collect()
}

/// The refusal owed to the output arc at `at` of `slot`, as `resolved`, where its
/// place has a capacity: a firing has room reserved there for the arc's most, so it
/// must have one, and one the place can hold: as many as an input arc that takes a
/// number is that number, and as many as a reset arc is at least its least. A batch
/// firing needs the room of its least times, each number multiplied by it.
fn never_room(
    slot: &TransitionSlot,
    at: usize,
    resolved: &super::outputs::Resolved,
    places: &[PlaceSlot],
) -> Option<BuildError> {
    let meta = &places[slot.outputs[at].0 as usize].meta;
    let capacity = meta.capacity?;
    let least = least_times(slot);
    let times = u128::from(least.unwrap_or(1));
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
                    if least.is_some() && u128::from(most) * times > u128::from(capacity) =>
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
                _ => return None,
            }
        }
        Some(_) => return None,
    };
    Some(BuildError::InvalidOutputCount {
        transition: slot.name.clone(),
        arc: slot.output_names[at].clone(),
        why: format!(
            "carries {} into place {:?}, which has a capacity of {capacity}: {remedy}",
            resolved.count.carries(resolved.passes_on.as_deref()),
            meta.name
        ),
        also: Box::default(),
    })
}

/// The refusal owed to the output arcs of `transition` into one place with
/// a capacity whose mosts together are above it: a firing reserves room for
/// their sum (`places.md` 8), so the transition could never be enabled. Each
/// most as the arc-by-arc check reads it, a fixed number for each time of a
/// batch firing of its least, and as many as a reset arc its least. Named
/// by the first declared of the arcs, the places in the order of their
/// first arcs, each with the last arc into it. The places `unfit`, where an arc is
/// refused alone, are left out.
fn never_room_together(
    transition: &TransitionSlot,
    resolved: &[Option<super::outputs::Resolved>],
    places: &[PlaceSlot],
    unfit: &[PlaceId],
) -> Vec<(usize, BuildError)> {
    let mut refused = Vec::new();
    let least = least_times(transition);
    let times = u128::from(least.unwrap_or(1));
    for (first, &place) in transition.outputs.iter().enumerate() {
        if transition.outputs[..first].contains(&place) || unfit.contains(&place) {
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
        let at_most = |at: usize| resolved[at].as_ref().and_then(|each| each.rule.at_most);
        let most = |at: usize| match at_most(at) {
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
        let refusal = BuildError::InvalidOutputCount {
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
            also: Box::default(),
        };
        refused.push((into[into.len() - 1], refusal));
    }
    refused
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
    let least = least_times(transition);
    let times = u128::from(least.unwrap_or(1));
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
    let batch = least.map_or_else(String::new, |least| {
        format!(", a batch firing doing the transition at least {least} times,")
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
            also: Box::default(),
        },
        count => BuildError::InvalidCount {
            transition,
            arc,
            count: count.weight().unwrap_or(1),
            why,
            also: Box::default(),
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
            also: Box::default(),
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
            also: Box::default(),
        },
        // A port's token whose `nets` has come to give one name twice.
        NetError::NetsShareName { name, .. } => BuildError::NetsShareName {
            place: place.to_owned(),
            name,
            also: Box::default(),
        },
        other => unreachable!("only a reach is refused here: {other}"),
    }
}

/// Why an async function is refused when its net is built: declared
/// inline, a `per_thread` other than 1, and each arc that reaches into the nets
/// of the tokens it takes or cancels what is reserved there, or that reads a subnet whole
/// whose ports the transition uses, which an async function does not do yet.
fn async_refused(slot: &TransitionSlot, places: &[PlaceSlot]) -> Refused {
    let mut refused = Refused::new();
    if !slot.function.is_async() {
        return refused;
    }
    let of = |arc: Option<&String>, why: &str| BuildError::AsyncRefused {
        transition: slot.name.clone(),
        arc: arc.cloned(),
        why: why.to_owned(),
        also: Box::default(),
    };
    if slot.inline {
        let why =
            "an async function is never inline: its task runs on the executor its net is handed";
        refused.push((Part::Setting(OfTransition::Inline), of(None, why)));
    }
    if slot.per_thread > 1 {
        let why = "an async function takes no thread and uses none of the thread limit: leave \
                   per_thread at 1";
        refused.push((Part::Setting(OfTransition::PerThread), of(None, why)));
    }
    let reaching = (0..slot.inputs.len())
        .filter(|&arc| !slot.reaches[arc].is_empty() || slot.cancels_reserved[arc]);
    refused.extend(reaching.map(|arc| {
        let why = "an async function does not yet reach into the nets of the tokens it takes, nor \
                   cancel what is reserved there";
        (Part::Input(arc), of(Some(&slot.input_names[arc]), why))
    }));
    // What it took from a port, or puts there, would land while its loan of the subnet may
    // still be read.
    let reads_and_uses = slot.inputs.iter().enumerate().filter(|(_, (place, _))| {
        places[place.0 as usize].meta.subnet
            && crate::whole_subnet::port_use(slot, places, *place).is_some()
    });
    refused.extend(reads_and_uses.map(|(arc, _)| {
        let why = "an async function that reads a whole subnet does not yet take from a port of \
                   it or put into one";
        (Part::Input(arc), of(Some(&slot.input_names[arc]), why))
    }));
    refused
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
        assert!(matches!(error, BuildError::DuplicatePlaceName { ref name, .. } if name == "Same"));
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
            let forged = PlaceRef::<u32>::new(crate::ids::Family(b.id()), level.id());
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
                BuildError::CancelsReservedOnArcThatDoesNotTake { transition, arc, place, .. }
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
                BuildError::ReachOnArcThatDoesNotTake { transition, arc, place, .. }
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
        let forged = |place| PlaceRef::<f64>::new(crate::ids::Family(b.id()), place);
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
