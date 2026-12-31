//! The faults [`build`](super::NetBuilder::build) finds, each where the
//! declaration has it, told together in that order
//! (`rules/nets-and-tokens.md` 2).

use std::collections::HashSet;

use crate::amount_given::Position;
use crate::error::{BuildError, Named};
use crate::ids::PlaceId;
use crate::transition::TransitionSlot;

/// Where a fault is told: its parts compare in the order of a declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum At {
    /// A setting of the net's own.
    Net(OfNet),
    /// A place, by its index, and what of it.
    Place(u32, OfPlace),
    /// A transition, by its index, and what of it.
    Transition(u32, OfTransition),
    /// A completion criterion, by its index.
    Criterion(u32),
    /// The net's cycle, where it is declared to have none.
    Cycle,
}

/// A setting of a net's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OfNet {
    Params,
    #[cfg(feature = "serde")]
    Template,
    Selector,
    WaitBetweenTries,
    RealTimeLimit,
    Tries,
    Clock,
    Groups,
    Controls,
}

/// What a place declares. A subnet place's net is its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OfPlace {
    Name,
    Type,
    Capacity,
    Minimum,
    Keys,
    Autonomous,
    Port,
    Group,
    Tokens,
}

/// What a transition declares, its settings in the order the rules first name
/// them, then its arcs by their positions among its input or its output arcs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OfTransition {
    Name,
    Group,
    Guard,
    Priority,
    Timing,
    NetTimeDeadline,
    WaitBetweenTries,
    BindingFunction,
    Function,
    PlacementFunction,
    ExternalState,
    Batch,
    RealTimeLimit,
    AutoConcurrency,
    WaitsForLaunch,
    Tries,
    Inline,
    PerThread,
    /// That it takes nothing, where the net is declared to have no such one.
    Source,
    Input(u32),
    Output(u32),
}

/// An arc of a transition as its slot keeps it, or a setting of the transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Setting(OfTransition),
    /// An input arc of tokens, by its index.
    Input(usize),
    /// An output arc of tokens, by its index.
    Output(usize),
    /// An arc of an amount, by its index among those.
    Amount(usize),
}

impl Part {
    /// Where a fault of it, a part of `slot`, is told: the arcs in the order the
    /// net lists them, those of tokens first, but an output arc given beside the
    /// transition function in the order given.
    pub(crate) fn of(self, slot: &TransitionSlot) -> OfTransition {
        let amounts = slot.amounts.as_deref();
        let positions = amounts.map_or(&[][..], |amounts| &amounts.positions);
        let given = |position| positions.iter().position(|each| *each == position);
        let at = match self {
            Part::Setting(setting) => return setting,
            Part::Input(arc) => return OfTransition::Input(arc as u32),
            Part::Output(arc) => given(Position::Tokens(arc)).unwrap_or(arc),
            Part::Amount(arc) => {
                let arcs = amounts.map_or(&[][..], |amounts| &amounts.arcs);
                let input = arcs[arc].does.is_input();
                let of_its_way = arcs[..arc]
                    .iter()
                    .filter(|arc| arc.does.is_input() == input);
                if input {
                    let before = slot.inputs.len() + of_its_way.count();
                    return OfTransition::Input(before as u32);
                }
                let given = given(Position::Amount(arc));
                given.unwrap_or_else(|| slot.outputs.len() + of_its_way.count())
            }
        };
        OfTransition::Output(at as u32)
    }

    /// The later of the two in `slot`.
    pub(crate) fn later(self, other: Part, slot: &TransitionSlot) -> Part {
        if other.of(slot) > self.of(slot) {
            other
        } else {
            self
        }
    }
}

/// What a check of a transition refuses, each with the arcs it is of by name:
/// it is told at the last of them, or at the setting checked where it is of
/// none.
pub(crate) type OfArcs<R> = Vec<(Vec<String>, R)>;

/// What of an arc is wrong, in the order `rules/arcs.md` gives what an arc
/// declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum OfArc {
    Name,
    /// The place it is on.
    Place,
    /// How many tokens, or how much, a batch and the limits of its place
    /// included, and the arc its number follows.
    Number,
    /// Which tokens.
    Filter,
    CancelsReserved,
    Reach,
    /// What it shares with another arc on its place.
    Shared,
    /// What a function gives it or asks of it.
    Function,
}

impl OfArc {
    /// What of an arc `fault` is of, where it is told `at` one: the first for
    /// every fault told elsewhere, which keeps the order found.
    fn of(at: At, fault: &BuildError) -> OfArc {
        let At::Transition(_, OfTransition::Input(_) | OfTransition::Output(_)) = at else {
            return OfArc::Name;
        };
        match fault {
            BuildError::EmptyName {
                what: Named::Arc { .. },
                ..
            }
            | BuildError::DuplicateArcName { .. }
            | BuildError::InputNamedAsParam { .. } => OfArc::Name,
            BuildError::ArcOnSubnetPlace { .. } => OfArc::Place,
            BuildError::InvalidCount { .. }
            | BuildError::InvalidAtLeast { .. }
            | BuildError::InvalidOutputCount { .. }
            | BuildError::ArcLimitsRefused { .. }
            | BuildError::AmountArcsRefused { .. }
            | BuildError::BatchRefused { .. }
            | BuildError::OutputNamesNoTakingArc { .. } => OfArc::Number,
            BuildError::FilterRefused { .. }
            | BuildError::EmptyName {
                what: Named::Function { .. },
                ..
            } => OfArc::Filter,
            BuildError::CancelsReservedInNoNets { .. }
            | BuildError::CancelsReservedOnArcThatDoesNotTake { .. } => OfArc::CancelsReserved,
            BuildError::ReachIntoNoNets { .. }
            | BuildError::ReachOnArcThatDoesNotTake { .. }
            | BuildError::EmptyReachName { .. }
            | BuildError::InvalidReach { .. }
            | BuildError::ReachWithoutMost { .. }
            | BuildError::ReachesAnAmount { .. } => OfArc::Reach,
            BuildError::ArcCannotSharePlace { .. }
            | BuildError::DuplicateOutputPlace { .. }
            | BuildError::ArcsOfAllShareRoom { .. } => OfArc::Shared,
            _ => OfArc::Function,
        }
    }
}

/// The faults found so far, in no order.
#[derive(Debug, Default)]
pub(crate) struct Faults {
    found: Vec<(At, BuildError)>,
}

impl Faults {
    pub(super) fn add(&mut self, at: At, fault: BuildError) {
        self.found.push((at, fault));
    }

    /// Forgets what was found of the places `stand_ins`, which stand for ports
    /// that are not there.
    pub(super) fn leave_out(&mut self, stand_ins: &[PlaceId]) {
        self.found.retain(|(at, _)| match at {
            At::Place(place, _) => !stand_ins.contains(&PlaceId(*place)),
            _ => true,
        });
    }

    /// The error that tells them all, `None` where there are none: in the order
    /// declared, those of one arc in the order of what it declares ([`OfArc`]),
    /// others at one place in the order found, and two in the same
    /// words once, but for those of the tokens a place starts with, which are
    /// counted.
    pub(super) fn told(mut self) -> Option<BuildError> {
        self.found
            .sort_by_key(|(at, fault)| (*at, OfArc::of(*at, fault)));
        let mut told: Vec<BuildError> = Vec::with_capacity(self.found.len());
        let mut said = HashSet::with_capacity(self.found.len());
        for (_, fault) in self.found {
            if !fault.is_of_a_token() && !said.insert(fault.to_string()) {
                continue;
            }
            // The reasons of one kind that follow each other are one error's.
            match (told.last_mut(), fault) {
                (
                    Some(BuildError::AmountArcsRefused { reasons, .. }),
                    BuildError::AmountArcsRefused { reasons: more, .. },
                )
                | (
                    Some(BuildError::ArcLimitsRefused { reasons, .. }),
                    BuildError::ArcLimitsRefused { reasons: more, .. },
                ) => {
                    reasons.extend(more);
                }
                (_, fault) => told.push(fault),
            }
        }
        BuildError::of_faults(told)
    }
}
