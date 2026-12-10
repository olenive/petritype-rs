//! What [`build`](NetBuilder::build) checks a net's declarations for,
//! in the order its docs give, and the net it makes of them.

use std::collections::HashSet;

use crate::arc::Count;
use crate::erased::RoutingProblem;
use crate::error::{BuildError, FunctionRefusal, Named, NetError};
use crate::filter::{Comparison, Filter};
use crate::guard::GuardInfo;
use crate::ids::{FiringId, PlaceId, TransitionId};
use crate::index::KeyIndex;
use crate::nested::forget_inner_events;
use crate::net::Net;
use crate::place::Window;
use crate::priority::PriorityInfo;
use crate::transition::ArgSource;

use super::cycles::Node;
use super::{DuplicateKey, GroupProblem, NetBuilder};

impl NetBuilder {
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
    /// place is, given to such a port (since 0.4.0). Then the names:
    /// [`BuildError::EmptyName`] for the first name
    /// given as the empty string, of a place, a subnet place, a key, a
    /// transition, a group, a control, a parameter or a
    /// template or an arc (since 2026-11-28; an arc's name since
    /// 2026-12-02); then [`BuildError::DuplicatePlaceName`] if two places
    /// share a name (a port's place is named by its subnet place and its
    /// port, and does not count). Then the places' options:
    /// [`BuildError::NotNested`] if a place given a
    /// [`stepping`](NetBuilder::stepping) rule holds no nets, and
    /// [`BuildError::DuplicateKeyName`] for the first key declared under a
    /// name its place has already.
    ///
    /// Then each transition in declaration order, and for each:
    /// [`BuildError::DuplicateTransitionName`] if an earlier one has its
    /// name; [`BuildError::DuplicateArcName`] if two of its input arcs, or
    /// two of its output arcs, share a name (since 2026-12-02);
    /// [`BuildError::InputNamedAsParam`] if an input arc is named as a
    /// parameter of the net is;
    /// [`BuildError::InvalidCount`] for an arc with a count of 0, or a
    /// take or read arc given a count of 1;
    /// [`BuildError::ArcOnSubnetPlace`] if it has an arc on a subnet
    /// place, which the typed API already refuses when it compiles;
    /// [`BuildError::ArcCannotSharePlace`] if it reads one place through
    /// two or more input arcs and one of them is not a
    /// [`TakeArc`](crate::TakeArc) (since 0.4.0, when two takes came to
    /// share a place; until then any two arcs on one place were refused);
    /// then, arc by arc, [`BuildError::FilterRefused`] for what its filter
    /// cannot ask of its place (since 2026-12-02); then, arc by arc,
    /// [`BuildError::ReachOnArcThatDoesNotTake`] for an arc that does not
    /// take and names ports it reaches,
    /// [`BuildError::ReachIntoNoNets`] for an arc that names ports it
    /// [reaches](crate::TakeArc::reaching) on a place whose tokens carry no
    /// nets, and [`BuildError::EmptyReachName`] for a port named by the
    /// empty string; then [`BuildError::GuardRefused`] for what its guard
    /// cannot ask of its arcs; and last
    /// [`BuildError::DuplicateOutputPlace`] if two of its output arcs go to
    /// one place (since 0.4.0). Then, over the net,
    /// [`BuildError::StandardFunctionName`] for a designer's filter or guard
    /// named as a standard function is, and
    /// [`BuildError::DuplicateFunctionName`] if two different designer's
    /// filters or guards share a name.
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
    /// given one name, and [`BuildError::MissingParam`] or
    /// [`BuildError::ParamTypeMismatch`] if a transition asks with a
    /// [`Param<T>`](crate::Param) for a name the net was not given, or for
    /// one at another type: the first offender in transition order, then in
    /// the order the inputs were written.
    ///
    /// Then the real-time limits: [`BuildError::InvalidRealTimeLimit`] for
    /// a limit of zero, or one the clock cannot count to, the net's
    /// default first and then each transition's own (since 2026-12-06).
    ///
    /// Then, for the first transition whose body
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
    /// key its place refuses (since 2026-12-02).
    pub fn build(mut self) -> Result<Net, BuildError> {
        // A port asked for wrongly first: the handle it gave out names a
        // stand-in, which every later check would only stumble on.
        if let Some(problem) = self.port_problem.take() {
            return Err(problem);
        }
        // No name is the empty string (since 2026-11-28): before the
        // duplicates, since a name given twice as "" is a duplicate as well.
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

        let mut seen = HashSet::with_capacity(self.transitions.len());
        // Each transition's guard checked, found below with its other
        // checks and kept once every transition has passed.
        let mut guards = Vec::with_capacity(self.transitions.len());
        let mut priorities: Vec<Vec<crate::guard::AskedInput>> =
            Vec::with_capacity(self.transitions.len());
        for (index, slot) in self.transitions.iter().enumerate() {
            if !seen.insert(slot.name.as_str()) {
                return Err(BuildError::DuplicateTransitionName {
                    name: slot.name.clone(),
                });
            }
            // An arc is known by its transition, its direction and its
            // name.
            for (direction, names) in [("input", &slot.input_names), ("output", &slot.output_names)]
            {
                if let Some((_, name)) = names
                    .iter()
                    .enumerate()
                    .find(|&(at, name)| names[..at].contains(name))
                {
                    return Err(BuildError::DuplicateArcName {
                        transition: slot.name.clone(),
                        direction,
                        name: name.clone(),
                    });
                }
            }
            // An input's name and a parameter's are both names a
            // definition lists a transition's inputs by.
            if let Some(name) = slot
                .input_names
                .iter()
                .find(|name| self.params.iter().any(|param| param.name == **name))
            {
                return Err(BuildError::InputNamedAsParam {
                    transition: slot.name.clone(),
                    name: name.clone(),
                });
            }
            // A count no arc can have, then what an inhibitor arc cannot
            // compare with, then what this version cannot fire yet, before
            // anything is asked of the places.
            for (arc, (&(_, kind), name)) in slot.inputs.iter().zip(&slot.input_names).enumerate() {
                let Count::Number(count) = kind.count else {
                    continue;
                };
                let why = match count {
                    0 if kind.inhibits() => {
                        "an inhibitor arc's count is 1 or more, since no place holds fewer \
                         tokens than none"
                    }
                    0 => "a take or a read arc's count, where one is written, is 2 or more",
                    1 if self.counted_one[index].contains(&arc) => "one token needs no count",
                    _ => continue,
                };
                return Err(BuildError::InvalidCount {
                    transition: slot.name.clone(),
                    arc: name.clone(),
                    count,
                    why,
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
            // Several arcs on one place only where each takes a token of
            // its own. Both halves of firing rely on it: the enabling check counts
            // what the takes on a place need together, and the borrows a
            // read arc hands the body are disjoint by construction, each
            // such arc alone on its place, rather than by a run-time check.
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
                        filter.refusal_on(&self.places[place.0 as usize].meta, &self.params, false)
                    })
                    .map_err(refused)?;
            }
            // A reach is declared by an arc that takes, into the nets a
            // place's tokens carry, so a place that holds none has nothing
            // to reach, and a name is not empty. Nothing else about a reach
            // is checked (DESIGN §8.5).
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
                if reach.iter().any(String::is_empty) {
                    return Err(BuildError::EmptyReachName {
                        transition: slot.name.clone(),
                        place: meta.name.clone(),
                    });
                }
            }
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
            // One output arc per place: an output arc is one element of what
            // the body returns, and one element carries any number of tokens.
            let mut written = HashSet::with_capacity(slot.outputs.len());
            if let Some(place) = slot.outputs.iter().find(|place| !written.insert(**place)) {
                return Err(BuildError::DuplicateOutputPlace {
                    transition: slot.name.clone(),
                    place: self.places[place.0 as usize].meta.name.clone(),
                });
            }
        }
        for ((slot, checked), asked) in self.transitions.iter_mut().zip(guards).zip(priorities) {
            slot.pins = checked.pins;
            slot.asked = checked.asked;
            slot.priority_asked = asked;
        }

        // A designer's filter, guard, priority or selector is known by its
        // name on the wire and in a drawing, so one name stands for one
        // function in a net.
        let mut named = std::collections::HashMap::new();
        let selector = self
            .selector
            .iter()
            .map(|selector| (selector.name(), Designed::Selector(selector.function)));
        let functions =
            self.transitions
                .iter()
                .flat_map(|slot| {
                    let filters = slot
                        .filters
                        .iter()
                        .flatten()
                        .flat_map(|filter| filter.designers())
                        .map(|(name, function)| (name, Designed::Filter(function)));
                    let guards =
                        slot.guard.iter().flat_map(|guard| guard.designers()).map(
                            |(name, (function, asks))| (name, Designed::Guard(function, asks)),
                        );
                    let priority = slot.priority.function().map(|function| {
                        (
                            function.name(),
                            Designed::Priority(function.function, function.asks()),
                        )
                    });
                    filters.chain(guards).chain(priority)
                })
                .chain(selector);
        for (name, function) in functions {
            if STANDARD.contains(&name) || Comparison::named(name).is_some() {
                return Err(BuildError::StandardFunctionName {
                    name: name.to_owned(),
                });
            }
            if *named.entry(name).or_insert(function) != function {
                return Err(BuildError::DuplicateFunctionName {
                    name: name.to_owned(),
                });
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
        // Per thread: at least one body shares a thread, and an inline body,
        // which uses none, shares none.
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
        }
        let default = self
            .real_time_limit
            .unwrap_or(crate::DEFAULT_REAL_TIME_LIMIT);
        for slot in &mut self.transitions {
            slot.real_time_limit.get_or_insert(default);
        }

        // Routing last: a net whose transitions are not yet distinct or
        // whose arcs are wrong has a more basic problem to report first.
        // Each transition resolved its own table when it was declared; this
        // is where the index an unreachable output was known by becomes the
        // place's name.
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
                RoutingProblem::Ambiguous { type_name } => BuildError::AmbiguousOutput {
                    transition,
                    type_name,
                },
                RoutingProblem::Unreachable { output } => BuildError::UnreachableOutput {
                    transition,
                    place: self.places[slot.outputs[output].0 as usize]
                        .meta
                        .name
                        .clone(),
                },
            });
        }

        // The opt-in checks last: a net that is wired wrongly has a more
        // basic problem to report than one that is wired for ever. The
        // per-transition complaint comes before the whole-net one, being the
        // easier of the two to act on.
        if self.assert_no_source_transitions {
            for slot in &self.transitions {
                // A reset arc with no least consumes, but may take nothing: only an arc that
                // always takes a token makes a firing pay for itself.
                if !slot.inputs.iter().any(|(_, kind)| kind.always_consumes()) {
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
            let reached: Vec<Window> = transition
                .inputs
                .iter()
                .filter(|(_, kind)| !kind.inhibits())
                .map(|(place, _)| place)
                .chain(&transition.outputs)
                .filter_map(|place| self.places[place.0 as usize].meta.window)
                .collect();
            for window in reached {
                let subnet = self.places[window.subnet.0 as usize]
                    .subnet
                    .as_mut()
                    .expect("a window's place holds a subnet");
                let id = TransitionId(index as u32);
                if !subnet.through.contains(&id) {
                    subnet.through.push(id);
                }
            }
        }

        let holds_nets = self.places.iter().any(|slot| {
            slot.meta.window.is_none() && (slot.meta.nested.is_some() || slot.meta.subnet)
        });
        let kept = crate::kept::Kept::new(self.places.len(), &self.transitions, &params);
        let mut net = Net {
            holds_nets,
            id: self.net,
            exposed: self.exposed,
            held: None,
            shield: None,
            inside: false,
            abandoned: Vec::new(),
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
            thread_starter: crate::firing::start_thread,
            wake: None,
            last_pick: None,
            ring_cursor: None,
            threads: crate::capacity::Capacity::default_cap(),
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
            kept,
            #[cfg(feature = "serde")]
            stamp: None,
            #[cfg(feature = "serde")]
            templates: self.templates,
        };
        for (index, tokens) in self.seeds.into_iter().enumerate() {
            let place = PlaceId(index as u32);
            let nested = net.places[index].meta.nested;
            for mut token in tokens {
                // Whatever a seeded token's inner nets logged while they were
                // being set up is setup too (DESIGN §6.6).
                if let Some(nested) = nested {
                    forget_inner_events(nested, &mut token);
                }
                // `insert_erased`, not `push_erased`: the initial marking is
                // where the net starts, not a change to report.
                match net.insert_erased(place, token, "<seed>") {
                    Ok(_) => {}
                    Err(NetError::KeyRefused(refused)) => {
                        return Err(BuildError::SeedKeyRefused {
                            place: refused.name,
                            key: refused.key.to_owned(),
                            why: refused.why,
                        });
                    }
                    Err(other) => {
                        panic!("a seed is checked against its place's type by the builder: {other}")
                    }
                }
            }
        }
        Ok(net)
    }

    // ----- internals ------------------------------------------------------

    /// The build error a recorded group problem is, with every name filled
    /// in.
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
    /// transitions, groups, controls, parameters, templates. A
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
/// designer's filter or guard may take.
const STANDARD: [&str; 5] = ["one_of", "all_of", "absent", "present", "same_key"];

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
                    (forged.named("forged"),),
                    |n: Lent<u32>| (n.pass_on(),),
                );
            } else {
                b.transition(
                    "Rob",
                    (TakeArc::new(forged).named("forged"),),
                    (inbox.named("inbox"),),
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
                        count: Count::Number(1),
                    },
                    net: self.0.net(),
                    filter: None,
                    reaches: vec!["Bay".to_owned()],
                    weighted: false,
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
