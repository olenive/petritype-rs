//! What a net keeps of itself and the nets inside it, for the net around:
//! whether anything there can launch or is enabled, its firings in flight,
//! its bodies on threads, the functions abandoned there and the earliest
//! time a kept answer there holds until.
//!
//! Each net keeps its own summary, worked out when first asked from its kept
//! answers and the summaries of the nets directly inside it, and kept until a
//! change in it marks anything ([`Kept`](crate::kept::Kept) forgets it then).
//! A change inside reaches the net around as that net lifts it, which marks
//! the token's place there, so it is forgotten level by level up the tree,
//! and a net whose summary still holds is not walked into. What happens on
//! other threads, a body returning or an abandoned function, is kept as the
//! watch that says so and read when asked.

use std::any::Any;
use std::num::NonZeroU32;
use std::sync::Arc;

use crate::clock::{Instant, SystemTime};
use crate::error::{FunctionStillRunning, PathStep};
use crate::firing::BodyWatch;
use crate::ids::{FiringId, NetId, PlaceId, TransitionId};
use crate::nested::Stepping;
use crate::net::Net;
use crate::place::is_read;

/// A net's summary of itself and every net inside it at any depth.
#[derive(Debug, Clone, Default)]
pub(crate) struct Summary {
    /// Whether a transition here, or in a net a deep step enters and no
    /// firing here reads, is firable and can launch, as far as its tokens
    /// go. A net whose choice cannot be made counts.
    pub(crate) can_launch: bool,
    /// Whether a transition is enabled or in flight here, or in a net a
    /// deep step enters: the opposite of
    /// [`is_quiescent_deep`](Net::is_quiescent_deep).
    pub(crate) busy: bool,
    /// Whether a firing is in flight here, or in a net at rest inside, at
    /// any depth: what makes a token that carries this net busy.
    pub(crate) in_flight: bool,
    /// Whether a firing is in flight in a net inside, at rest or taken by a
    /// firing, at any depth.
    pub(crate) in_flight_within: bool,
    /// The body of each firing in flight on a thread here or inside, at
    /// rest or taken, with its transition's share of a thread.
    pub(crate) on_threads: Vec<(NonZeroU32, Arc<BodyWatch>)>,
    /// How many firings are in flight here and inside, at rest or taken, at
    /// any depth.
    pub(crate) flights: usize,
    /// Of those, the one launched earliest, with the way to its net.
    pub(crate) longest: Option<LongestFiring>,
    /// Each function abandoned here or inside, at rest or taken, in walk
    /// order, with the way to its net.
    pub(crate) abandoned: Vec<StillRunning>,
    /// The earliest time a kept answer here, or in a net inside that a
    /// step enters, holds until.
    pub(crate) until: Option<Instant>,
    /// Whether a transition here or in a net at rest inside reads external
    /// state: then what can launch is asked again at every need.
    pub(crate) external: bool,
}

/// What is in flight in a net and every net inside it, at any depth, as
/// [`Net::in_flight_summary`] tells it: what a heartbeat says.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct InFlightSummary {
    /// The firings in flight: launched, and not yet landed or failed, a
    /// body that has returned and not landed among them, here and in every
    /// net inside, at rest or taken.
    pub in_flight: usize,
    /// The functions the engine abandoned that keep the net from
    /// launching: each listed in [`abandoned`](Net::abandoned) of the net
    /// or of a net inside it, until its return is told there, and each it
    /// took on from a net it replaced and lists nowhere, while it runs.
    pub abandoned: usize,
    /// Of the firings in flight, the one launched earliest; `None` when none
    /// is. An abandoned function is never it.
    pub longest: Option<LongestFiring>,
}

/// The firing in flight launched earliest in a tree of nets, as
/// [`InFlightSummary::longest`] names it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LongestFiring {
    /// The firing's id, in its net.
    pub firing: FiringId,
    /// Its transition, in its net.
    pub transition: TransitionId,
    /// When it was launched, by the wall clock.
    pub launched_at: SystemTime,
    /// The way down to its net from the net asked, as
    /// [`Firing::path`](crate::Firing::path) names it: empty for the net's
    /// own.
    pub path: Vec<PathStep>,
    /// The ids of the nets on that way, outer to inner, as
    /// [`Firing::nested_ids`](crate::Firing::nested_ids) gives them.
    pub nested_ids: Vec<NetId>,
}

/// A function abandoned in a net, as a summary keeps it.
#[derive(Debug, Clone)]
pub(crate) struct StillRunning {
    pub(crate) path: Vec<PathStep>,
    pub(crate) firing: FiringId,
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    pub(crate) watch: Arc<BodyWatch>,
}

impl Summary {
    /// The first function in it that has not returned, as a refusal.
    pub(crate) fn still_running(&self) -> Option<FunctionStillRunning> {
        self.abandoned
            .iter()
            .find(|each| !each.watch.returned())
            .map(|each| FunctionStillRunning {
                firing: each.firing,
                transition: each.transition,
                name: each.name.clone(),
                path: each.path.clone(),
                around: false,
            })
    }

    /// Whether a deep step, or a run's pass, entering the net would find
    /// nothing to do there: nothing can launch, nothing is in flight to
    /// land or end, and no abandoned function waits to be found returned.
    pub(crate) fn idle(&self, readiness: &Summary) -> bool {
        !readiness.can_launch && !self.in_flight && self.abandoned.is_empty()
    }

    /// The same summary as `other` in everything that is kept rather than
    /// read when asked: what the check compares.
    fn agrees_with(&self, other: &Summary) -> Result<(), String> {
        let watches = |summary: &Summary| -> Vec<*const BodyWatch> {
            summary
                .on_threads
                .iter()
                .map(|(_, watch)| Arc::as_ptr(watch))
                .collect()
        };
        let abandoned = |summary: &Summary| -> Vec<(FiringId, Vec<PathStep>)> {
            summary
                .abandoned
                .iter()
                .map(|each| (each.firing, each.path.clone()))
                .collect()
        };
        let longest = |summary: &Summary| {
            summary
                .longest
                .as_ref()
                .map(|longest| (longest.firing, longest.path.clone()))
        };
        if self.flights != other.flights {
            return Err(format!(
                "flights kept {}, worked out afresh {}",
                self.flights, other.flights
            ));
        }
        if longest(self) != longest(other) {
            return Err("the firing in flight longest differs".into());
        }
        let pairs: [(&str, bool, bool); 5] = [
            ("can_launch", self.can_launch, other.can_launch),
            ("busy", self.busy, other.busy),
            ("in_flight", self.in_flight, other.in_flight),
            (
                "in_flight_within",
                self.in_flight_within,
                other.in_flight_within,
            ),
            ("external", self.external, other.external),
        ];
        for (what, kept, fresh) in pairs {
            if kept != fresh {
                return Err(format!("{what} kept {kept}, worked out afresh {fresh}"));
            }
        }
        if watches(self) != watches(other) {
            return Err("the bodies on threads differ".into());
        }
        if abandoned(self) != abandoned(other) {
            return Err("the abandoned functions differ".into());
        }
        if self.until != other.until {
            return Err(format!(
                "until kept {:?}, worked out afresh {:?}",
                self.until, other.until
            ));
        }
        Ok(())
    }
}

/// A net directly inside another, as the summary walks them.
struct Inside<'n> {
    step: PathStep,
    net: &'n Net,
    /// In its place, rather than taken by a firing in flight.
    at_rest: bool,
    /// At rest in a place a deep step steps.
    stepped: bool,
    /// Held still by a firing here: one that reads its token, or one on a
    /// window of its subnet.
    held: bool,
}

impl Net {
    /// What is in flight in this net and every net inside it, at any
    /// depth, at rest or taken: how many firings, how many abandoned
    /// functions, and the firing launched earliest, as a heartbeat tells
    /// them. Read from what the net keeps of itself and the nets inside, so
    /// a net that has not changed is not walked into.
    ///
    /// It agrees with the readings a state is made of at every moment:
    /// [`firings_in_flight`](Net::firings_in_flight) of each net, and
    /// [`abandoned`](Net::abandoned) of each, which lists a function until
    /// its net is next called after it returns and tells
    /// [`Event::FunctionReturned`](crate::Event::FunctionReturned). A
    /// function taken on from a net this one replaced, or abandoned in a
    /// net around it, which no list here holds, is counted while it runs.
    pub fn in_flight_summary(&self) -> InFlightSummary {
        self.begin_need();
        let summary = self.summary();
        let running = |watch: &BodyWatch| !watch.returned();
        let around = self.around.as_ref().and_then(std::sync::Weak::upgrade);
        let elsewhere = self
            .elsewhere
            .iter()
            .chain(around.iter().flat_map(|around| around.iter()))
            .filter(|other| running(&other.watch))
            .count();
        InFlightSummary {
            in_flight: summary.flights,
            abandoned: summary.abandoned.len() + elsewhere,
            longest: summary.longest.clone(),
        }
    }

    /// This net's summary: the kept one, else worked out now and kept. It
    /// asks no designer's function: its readiness is apart
    /// ([`readiness`](Net::readiness)).
    pub(crate) fn summary(&self) -> Arc<Summary> {
        if let Some(kept) = self.kept.summary() {
            return kept;
        }
        let summary = Arc::new(self.structure_now(false));
        self.kept.keep_summary(Arc::clone(&summary));
        summary
    }

    /// This net's summary with its readiness: whether something can launch
    /// or is enabled, from its kept answers, and the earliest time one holds
    /// until. A net that reads external state, here or inside, asks again.
    pub(crate) fn readiness(&self) -> Arc<Summary> {
        if let Some(kept) = self.kept.readiness()
            && !kept.external
            && kept.until.is_none_or(|until| Instant::now() < until)
        {
            return kept;
        }
        let readiness = Arc::new(self.readiness_now(false));
        self.kept.keep_readiness(Arc::clone(&readiness));
        readiness
    }

    /// The summary worked out now from this net's own firings and abandoned
    /// functions and the summaries of the nets inside, theirs worked out
    /// afresh as well where `fresh`.
    fn structure_now(&self, fresh: bool) -> Summary {
        let mut summary = Summary::default();
        for (index, slot) in self.transitions.iter().enumerate() {
            summary.in_flight |= slot.in_flight();
            summary.flights += slot.flights.len();
            for flight in &slot.flights {
                let earlier = summary.longest.as_ref().is_none_or(|longest| {
                    (flight.launched_at, flight.id.0) < (longest.launched_at, longest.firing.0)
                });
                if earlier {
                    summary.longest = Some(LongestFiring {
                        firing: flight.id,
                        transition: TransitionId(index as u32),
                        launched_at: flight.launched_at,
                        path: Vec::new(),
                        nested_ids: Vec::new(),
                    });
                }
            }
            if !slot.inline {
                for flight in &slot.flights {
                    summary
                        .on_threads
                        .push((slot.share(), Arc::clone(&flight.watch)));
                }
            }
        }
        summary
            .abandoned
            .extend(self.abandoned.iter().map(|each| StillRunning {
                path: Vec::new(),
                firing: each.firing,
                transition: each.transition,
                name: each.name.clone(),
                watch: Arc::clone(&each.watch),
            }));
        self.each_inside(&mut |inside| {
            let inner = if fresh {
                Arc::new(inside.net.structure_now(true))
            } else {
                inside.net.summary()
            };
            summary.in_flight_within |= inner.in_flight;
            summary.flights += inner.flights;
            // Inside, only a firing launched strictly earlier is the longest:
            // at the same moment, the one met first in walk order.
            if let Some(longest) = &inner.longest
                && summary
                    .longest
                    .as_ref()
                    .is_none_or(|own| longest.launched_at < own.launched_at)
            {
                summary.longest = Some(LongestFiring {
                    path: std::iter::once(inside.step.clone())
                        .chain(longest.path.iter().cloned())
                        .collect(),
                    nested_ids: std::iter::once(inside.net.id)
                        .chain(longest.nested_ids.iter().copied())
                        .collect(),
                    ..longest.clone()
                });
            }
            summary.on_threads.extend(inner.on_threads.iter().cloned());
            summary.abandoned.extend(inner.abandoned.iter().map(|each| {
                StillRunning {
                    path: std::iter::once(inside.step.clone())
                        .chain(each.path.iter().cloned())
                        .collect(),
                    ..each.clone()
                }
            }));
            if inside.at_rest {
                summary.in_flight |= inner.in_flight;
            }
        });
        summary
    }

    /// The readiness worked out now from this net's kept answers and the
    /// readiness of the nets a deep step enters, theirs worked out afresh as
    /// well where `fresh`.
    fn readiness_now(&self, fresh: bool) -> Summary {
        // What reads outside the net is asked again whenever this is worked
        // out.
        self.forget_external();
        let mut readiness = Summary {
            external: self.kept.reads_external(),
            ..Summary::default()
        };
        for (index, slot) in self.transitions.iter().enumerate() {
            readiness.busy |= slot.in_flight() || self.kept_enabled(index);
        }
        readiness.can_launch = match self.uniform_priority() {
            Some(_) => !self.launchable().is_empty(),
            None => self
                .ranking()
                .map_or(true, |ranking| !ranking.offer().is_empty()),
        };
        // Once every answer it reads has been worked out.
        readiness.until = self.kept.earliest_until();
        self.each_inside(&mut |inside| {
            if !inside.at_rest {
                return;
            }
            let inner = if fresh {
                Arc::new(inside.net.readiness_now(true))
            } else {
                inside.net.readiness()
            };
            readiness.external |= inner.external;
            if inside.stepped {
                readiness.busy |= inner.busy;
                readiness.can_launch |= !inside.held && inner.can_launch;
            }
            // Only a net a step enters asks its answers again, so only its
            // times wake anyone: a net held still, or in a place that takes
            // no turn, is passed over until that changes.
            if inside.stepped && !inside.held {
                readiness.until = match (readiness.until, inner.until) {
                    (Some(one), Some(other)) => Some(one.min(other)),
                    (one, other) => one.or(other),
                };
            }
        });
        readiness
    }

    /// The earliest time an answer this net, or a net inside it that its
    /// step enters, keeps holds until: when a run that waits with nothing
    /// to do asks again.
    pub(crate) fn recheck_at(&self) -> Option<Instant> {
        self.readiness().until
    }

    /// How long until this net, or a net inside it that its step enters,
    /// asks again what it last worked out of a transition that reads
    /// external state with a
    /// [`recheck_every`](crate::ExternalState::recheck_every), zero once
    /// that time has come; `None` while no answer it keeps has such a time.
    /// What a program that drives the net itself waits for beside each
    /// firing's [`real_time_left`](crate::FiringInfo::real_time_left): the
    /// endless run ([`drivers::run_indefinitely`](crate::drivers::run_indefinitely))
    /// wakes then, and a run that ends does not wait for it.
    ///
    /// Asking works out afresh what reads external state, here and inside.
    pub fn recheck_in(&self) -> Option<std::time::Duration> {
        self.begin_need();
        self.recheck_at()
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    /// Calls `visit` with each net directly inside this one: its subnets,
    /// and the nets of each token of a place that holds nets, at rest or
    /// taken by a firing in flight, places in order.
    fn each_inside(&self, visit: &mut dyn FnMut(Inside<'_>)) {
        if !self.holds_nets {
            return;
        }
        for (index, slot) in self.places.iter().enumerate() {
            // A window's tokens are its subnet's, and found there.
            if slot.meta.window.is_some() {
                continue;
            }
            let place = PlaceId(index as u32);
            let stepped = slot.meta.stepping != Stepping::Passive;
            if let Some(subnet) = &slot.subnet {
                let reached = subnet
                    .through
                    .iter()
                    .any(|transition| self.transitions[transition.0 as usize].in_flight());
                visit(Inside {
                    step: PathStep::Subnet { place },
                    net: &subnet.net,
                    at_rest: true,
                    stepped,
                    held: reached,
                });
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            let at_rest = slot
                .tokens
                .iter()
                .map(|(token, value)| (*token, value, true));
            let taken = slot
                .taken
                .iter()
                .map(|taken| (taken.token, &taken.value, false));
            for (token, value, at_rest) in at_rest.chain(taken) {
                let held = is_read(value);
                let value: &dyn Any = &**value;
                for (name, inner) in (nested.nets)(value) {
                    visit(Inside {
                        step: PathStep::Token {
                            place,
                            token,
                            net: name.to_owned(),
                        },
                        net: inner,
                        at_rest,
                        stepped: at_rest && stepped,
                        held,
                    });
                }
            }
        }
    }

    /// Checks the summary and the readiness this net keeps, where it keeps
    /// them, against ones worked out afresh, and panics where they differ.
    pub(crate) fn check_summary(&self) {
        let differs = |what: &str, differs: String| -> ! {
            panic!(
                "the net {:?} kept {what} of itself and the nets inside it that no longer \
                 holds: {differs}",
                self.id
            )
        };
        if let Some(kept) = self.kept.summary()
            && let Err(differ) = kept.agrees_with(&self.structure_now(true))
        {
            differs("a summary", differ);
        }
        if let Some(kept) = self.kept.readiness()
            && !kept.external
            && kept.until.is_none_or(|until| Instant::now() < until)
            && let Err(differ) = kept.agrees_with(&self.readiness_now(true))
        {
            differs("a readiness", differ);
        }
    }
}
