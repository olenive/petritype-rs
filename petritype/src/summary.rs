//! What a net keeps of itself and the nets inside it, for the net around:
//! whether anything there can launch or is enabled, its firings in flight,
//! its functions on threads, the functions abandoned there and the earliest
//! time a kept answer there holds until.
//!
//! Each net keeps its own summary, worked out when first asked from its kept
//! answers and the summaries of the nets directly inside it, and kept until a
//! change in it marks anything ([`Kept`](crate::kept::Kept) forgets it then).
//! A change inside reaches the net around as that net lifts it, which marks
//! the token's place there, so it is forgotten level by level up the tree,
//! and a net whose summary still holds is not walked into. Nor is every net
//! directly inside asked for its own: a place knows which of its tokens carry
//! nets with nothing to tell until they change ([`Look`]), so that a change
//! of one net among thousands is summed up at the cost of one. What happens on
//! other threads, a transition function returning or an abandoned function,
//! is kept as the watch that says so and read when asked.

use std::any::Any;
use std::num::NonZeroU32;
use std::sync::Arc;

use crate::clock::{Due, DueKind, SystemTime};
use crate::error::{FunctionStillRunning, NetError, PathStep};
use crate::firing::FunctionWatch;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::net::Net;
use crate::place::{ErasedToken, Look, is_read};
use crate::transition::TransitionSlot;

/// A net's summary of itself and every net inside it at any depth.
#[derive(Debug, Clone, Default)]
pub(crate) struct Summary {
    /// Whether a transition here, or in a net a deep step enters and no
    /// firing here reads, is firable and can launch, as far as its tokens
    /// go. A net whose choice cannot be made counts.
    pub(crate) can_launch: bool,
    /// Whether a transition is enabled or in flight here, or in a net a
    /// deep step enters: what a walk of the nets that may launch passes over
    /// a net by. [`is_quiescent_deep`](Net::is_quiescent_deep) asks more
    /// ([`Net::quiescence`]).
    pub(crate) busy: bool,
    /// Whether a firing is in flight here, or in a net at rest inside, at
    /// any depth: what makes a token that carries this net busy.
    pub(crate) in_flight: bool,
    /// Whether a firing is in flight in a net inside, at rest or taken by a
    /// firing, at any depth.
    pub(crate) in_flight_within: bool,
    /// Each call of a transition function on a thread that counts against
    /// the thread limit, here or inside, at rest or taken, with its
    /// transition's share of a thread: the try of a firing launched, until
    /// the net records how it ended, and a function abandoned, until the
    /// net tells it returned.
    pub(crate) on_threads: Vec<(NonZeroU32, Arc<FunctionWatch>)>,
    /// How many firings are in flight here and inside, at rest or taken, at
    /// any depth: launched, a reserved firing not among them.
    pub(crate) flights: usize,
    /// How many firings are reserved here and inside, at rest or taken, at
    /// any depth.
    pub(crate) reserved: usize,
    /// How many firings are between tries here and inside, at rest or
    /// taken, at any depth: neither reserved nor in flight.
    pub(crate) between_tries: usize,
    /// Of those, the one launched earliest, with the way to its net; whether
    /// its cancel was asked is read as it is told
    /// ([`in_flight_summary`](Net::in_flight_summary)).
    pub(crate) longest: Option<LongestFiring>,
    /// Each function abandoned here or inside, at rest or taken, in walk
    /// order, with the way to its net.
    pub(crate) abandoned: Vec<StillRunning>,
    /// The watch of each function that this net, or one inside, at rest or
    /// taken, took on from inside a net it replaced
    /// ([`continue_abandoned`](Net::continue_abandoned)), listed nowhere: one
    /// that has returned leaves with nothing told.
    pub(crate) taken_on: Vec<Arc<FunctionWatch>>,
    /// Each try here or inside, at rest or taken, that has ended and keeps
    /// tokens in use until a call that lands finds them let go: by its
    /// thread, or by the last loan its function was handed.
    pub(crate) keeping: Vec<Keeping>,
    /// The earliest time a kept answer here, or in a net inside that a
    /// step enters, holds until, on the tree's clock.
    pub(crate) until: Option<SystemTime>,
    /// Whether a transition here or in a net at rest inside reads external
    /// state, or its timing failed: then what can launch is asked again in
    /// every piece of work.
    pub(crate) external: bool,
    /// The piece of work of the tree it was worked out in
    /// ([`Work`](crate::clock::Work)).
    pub(crate) work: u64,
    /// The instant of the run that went as it was worked out, `None` where
    /// none was given one: what is due is judged by no later an instant
    /// ([`due_by`](crate::clock::SharedClock::due_by)), so what can launch
    /// is asked again once one is set or cleared.
    pub(crate) run_until: Option<SystemTime>,
    /// How many cancels had been asked in the tree as it was worked out
    /// ([`asks`](crate::clock::SharedClock::asks)): a firing whose cancel is
    /// asked has no next try due, so it is worked out again after another.
    pub(crate) asks: u64,
    /// The due instant of each timed transition here, or in a net a step
    /// enters and no firing here holds still, that is enabled, due or not
    /// yet, and each instant of [`between`](Summary::between): what a run
    /// that waits wakes for, from the instant it last looked
    /// ([`waking`](Net::waking)), and what the net waits for while one is
    /// later than the clock's reading ([`due_later`](Net::due_later)).
    /// Empty where nothing is timed. Each instant stays as it is while the
    /// clock moves, so a kept readiness holds it.
    pub(crate) dues: Vec<SystemTime>,
    /// For each firing between tries, here or in a net at rest inside that
    /// no firing here holds still, at any depth, whether a step enters it
    /// or not: the instant its next try is due, where its transition is
    /// switched on, and its net-time deadline, whatever its switch says. A
    /// run launches the tries due and fails the firings past their deadline
    /// in a driven place's nets too, and so wakes for them.
    pub(crate) between: Vec<SystemTime>,
}

/// What a run that last looked at the clock's reading `since`, and found
/// nothing to do, works out as it is about to end or sleep, in the piece
/// of work of its round ([`Net::waking`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Waking {
    /// When it wakes to look again: the earliest of the instants
    /// [`recheck_at`](Net::recheck_at) gives and the due instants of timed
    /// transitions, of next tries and of the deadlines of firings between
    /// tries after `since` ([`Summary::dues`]). One that came due since
    /// then is due now, and the run looks at once; one due at or before
    /// `since` was there at the look, held up by what the run waits for
    /// anyway.
    pub(crate) at: Option<SystemTime>,
    /// Whether a timed transition here, or in a net a step enters, or a
    /// next try or the deadline of a firing between tries in a net of the
    /// tree no firing holds still, came due after `since` or is due later.
    pub(crate) due_later: bool,
    /// Whether something can launch now, by the answers of the round's
    /// piece of work: otherwise than at the look only where the net changed
    /// since.
    pub(crate) can_launch: bool,
}

/// What is in flight in a net and every net inside it, at any depth, as
/// [`Net::in_flight_summary`] tells it: what a heartbeat says.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct InFlightSummary {
    /// The firings in flight: launched, and not yet landed or failed, a
    /// transition function that has returned and not landed among them,
    /// here and in every net inside, at rest or taken.
    pub in_flight: usize,
    /// The firings reserved, waiting for their launch
    /// ([`TransitionBuilder::waits_for_launch`](crate::TransitionBuilder::waits_for_launch)),
    /// here and in every net inside, at rest or taken. None of them is in
    /// flight.
    pub reserved: usize,
    /// The firings between tries
    /// ([`TransitionBuilder::tries`](crate::TransitionBuilder::tries)), here
    /// and in every net inside, at rest or taken: neither reserved nor in
    /// flight.
    pub between_tries: usize,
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
    /// When it was launched, on the net's clock.
    pub launched_at: SystemTime,
    /// The way down to its net from the net asked, as
    /// [`Firing::path`](crate::Firing::path) names it: empty for the net's
    /// own.
    pub path: Vec<PathStep>,
    /// The ids of the nets on that way, outer to inner, as
    /// [`Firing::nested_ids`](crate::Firing::nested_ids) gives them.
    pub nested_ids: Vec<NetId>,
    /// Whether its cancel was asked: seen while a
    /// [`cancel_in_flight`](Net::cancel_in_flight) ends the firings before it,
    /// by an observer it tells.
    pub cancel_asked: bool,
}

/// A function abandoned in a net, as a summary keeps it.
#[derive(Debug, Clone)]
pub(crate) struct StillRunning {
    pub(crate) path: Vec<PathStep>,
    pub(crate) firing: FiringId,
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    pub(crate) watch: Arc<FunctionWatch>,
    /// Whether its transition resolves to `switched_off_when_failed`: a
    /// run waits for its return rather than end.
    pub(crate) waited_for: bool,
    /// Why it was abandoned.
    pub(crate) kind: crate::FailureKind,
}

/// What keeps tokens in use once its try has ended, as a summary keeps it.
#[derive(Debug, Clone)]
pub(crate) enum Keeping {
    /// The thread of a function that had not let go of the firing.
    Thread(Arc<FunctionWatch>),
    /// A loan the function was handed.
    Loan(Arc<FunctionWatch>),
}

impl Keeping {
    /// Whether it has let go of its tokens.
    fn has_let_go(&self) -> bool {
        match self {
            Keeping::Thread(watch) => watch.released(),
            Keeping::Loan(watch) => watch.loans_out() == 0,
        }
    }

    fn watch(&self) -> &Arc<FunctionWatch> {
        match self {
            Keeping::Thread(watch) | Keeping::Loan(watch) => watch,
        }
    }
}

impl Summary {
    /// Whether tokens kept in use here or inside by a try that has ended
    /// have been let go of, which a call that lands is to find.
    pub(crate) fn has_let_go(&self) -> bool {
        self.keeping.iter().any(Keeping::has_let_go)
    }

    /// How many firings in it run no function and hold no thread: reserved,
    /// or between tries.
    pub(crate) fn waiting(&self) -> usize {
        self.reserved + self.between_tries
    }

    /// Whether it has nothing to tell the net around of firings and
    /// functions: none in flight, reserved, between tries or abandoned,
    /// none that counts against the thread limit and none that keeps a token
    /// in use, here or inside. Only
    /// a change of the net, or of one inside it, gives it any.
    pub(crate) fn is_at_rest(&self) -> bool {
        !self.is_under_way()
            && !self.in_flight
            && !self.in_flight_within
            && self.on_threads.is_empty()
            && self.abandoned.is_empty()
            && self.taken_on.is_empty()
            && self.keeping.is_empty()
    }

    /// Whether, as a readiness, it has nothing to tell the net around, and
    /// will have nothing until its net changes: nothing is enabled, under
    /// way or able to launch, nothing waits for the clock, and nothing reads
    /// external state, which is asked again with no change.
    fn is_quiet(&self) -> bool {
        !self.can_launch
            && !self.busy
            && !self.external
            && self.until.is_none()
            && self.dues.is_empty()
            && self.between.is_empty()
    }

    /// Whether a firing in it is in flight, reserved or between tries.
    pub(crate) fn is_under_way(&self) -> bool {
        self.flights + self.waiting() > 0
    }

    /// The first function in it that has not returned, as a refusal.
    pub(crate) fn still_running(&self) -> Option<FunctionStillRunning> {
        self.abandoned
            .iter()
            // The net's own is told returned, and left out, by its next call
            // that lands, before that call launches anything; one of a net
            // inside, once its thread has let go of it.
            .find(|each| each.path.is_empty() || !each.watch.released())
            .map(|each| FunctionStillRunning {
                firing: each.firing,
                transition: each.transition,
                name: each.name.clone(),
                path: each.path.clone(),
                around: false,
                names: None,
                also: Vec::new(),
                kind: each.kind,
            })
    }

    /// The earliest of the [`dues`](Summary::dues) after `after`.
    fn first_due_after(&self, after: SystemTime) -> Option<SystemTime> {
        self.dues.iter().copied().filter(|due| *due > after).min()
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
        let watches = |summary: &Summary| -> Vec<*const FunctionWatch> {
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
        if self.reserved != other.reserved {
            return Err(format!(
                "reserved kept {}, worked out afresh {}",
                self.reserved, other.reserved
            ));
        }
        if self.flights != other.flights {
            return Err(format!(
                "flights kept {}, worked out afresh {}",
                self.flights, other.flights
            ));
        }
        if self.between_tries != other.between_tries {
            return Err(format!(
                "between_tries kept {}, worked out afresh {}",
                self.between_tries, other.between_tries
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
        let keeping = |summary: &Summary| -> Vec<*const FunctionWatch> {
            let kept = summary.keeping.iter();
            kept.map(|each| Arc::as_ptr(each.watch())).collect()
        };
        if keeping(self) != keeping(other) {
            return Err("what keeps tokens in use differs".into());
        }
        if watches(self) != watches(other) {
            return Err("the functions on threads differ".into());
        }
        if abandoned(self) != abandoned(other) {
            return Err("the abandoned functions differ".into());
        }
        let sorted = |instants: &[SystemTime]| {
            let mut instants = instants.to_vec();
            instants.sort_unstable();
            instants
        };
        if sorted(&self.dues) != sorted(&other.dues) {
            return Err("the due instants differ".into());
        }
        if sorted(&self.between) != sorted(&other.between) {
            return Err("the instants firings between tries wait for differ".into());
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

/// Which firings in flight count where the deadlines of a net are looked at,
/// beside those between tries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InFlight {
    None,
    Every,
    /// But for one whose function returned in time, which its deadline no
    /// longer fails, whenever it lands.
    NotInTime,
}

/// A net directly inside another, as the summary walks them.
pub(crate) struct Inside<'n> {
    /// The step to it, its token's net named.
    pub(crate) step: PathStep,
    pub(crate) net: &'n Net,
    /// In its place, rather than taken by a firing in flight.
    pub(crate) at_rest: bool,
    /// At rest in a place a deep step steps.
    pub(crate) stepped: bool,
    /// Held still by a firing here: one that reads its token, one on a
    /// window of its subnet, or one that reads the whole subnet.
    pub(crate) held: bool,
    /// Whether a firing here reads the whole subnet that it is, or what is left of one
    /// does ([`whole_subnet`](crate::whole_subnet)).
    pub(crate) read_whole: bool,
}

impl Inside<'_> {
    /// Whether a firing that holds the net has it to itself, as one does that has the
    /// token which carries it or reads the whole subnet that it is: nothing there lands
    /// or fails until the firing ends.
    pub(crate) fn is_had(&self) -> bool {
        self.held && (self.read_whole || matches!(self.step, PathStep::Token { .. }))
    }
}

/// The net-time deadline of each firing of `transitions`, a net's own, that is
/// between tries, or in flight as `in_flight` says, with its transition's index
/// and its id, but for one whose cancel was asked.
pub(crate) fn deadlines(
    transitions: &[TransitionSlot],
    in_flight: InFlight,
) -> impl Iterator<Item = (SystemTime, usize, FiringId)> {
    let counts = move |flight: &&crate::transition::Flight| {
        flight.is_between_tries()
            || match in_flight {
                InFlight::None => false,
                InFlight::Every => true,
                InFlight::NotInTime => !flight.watch.returned_in_time(),
            }
    };
    let each = transitions.iter().enumerate();
    each.flat_map(move |(index, slot)| {
        let flights = slot.flights.iter().filter(counts);
        flights.filter_map(move |flight| Some((flight.deadline_due()?, index, flight.id)))
    })
}

/// The next try of each firing of `transitions`, as [`Net::next_tries`] says.
pub(crate) fn next_tries(
    transitions: &[TransitionSlot],
) -> impl Iterator<Item = (SystemTime, usize, FiringId)> {
    let each = transitions.iter().enumerate();
    each.filter(|(_, slot)| slot.switched_on)
        .flat_map(|(index, slot)| {
            let flights = slot.flights.iter().filter(|flight| !flight.is_left());
            flights.filter_map(move |flight| match &flight.stage {
                crate::transition::Stage::BetweenTries(between) => {
                    Some((between.next_try_at, index, flight.id))
                }
                _ => None,
            })
        })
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
        let _work = self.begin_need();
        let summary = self.summary();
        let elsewhere = self.abandoned_elsewhere(&summary).len();
        InFlightSummary {
            in_flight: summary.flights,
            reserved: summary.reserved,
            between_tries: summary.between_tries,
            abandoned: summary.abandoned.len() + elsewhere,
            longest: summary.longest.clone().map(|longest| LongestFiring {
                cancel_asked: self.cancel_asked_down(&longest.path, longest.firing),
                ..longest
            }),
        }
    }

    /// Whether the cancel of firing `firing` of the net `path` leads down to
    /// was asked, the firing not ended.
    fn cancel_asked_down(&self, path: &[PathStep], firing: FiringId) -> bool {
        self.clock.shared().cancel_asked()
            && path
                .iter()
                .try_fold(self, |net, step| net.step_into(step))
                .is_some_and(|net| net.cancel_asked_of(firing))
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
    /// until. A net that reads external state, here or inside, asks again
    /// in each piece of work, and any net once a run's instant is set or
    /// cleared.
    pub(crate) fn readiness(&self) -> Arc<Summary> {
        self.forget_held();
        if let Some(kept) = self.kept.readiness()
            && (!kept.external || kept.work == self.clock.work())
            && self.holds_at(&kept, self.now())
        {
            return kept;
        }
        let readiness = Arc::new(self.readiness_now(false));
        self.kept.keep_readiness(Arc::clone(&readiness));
        readiness
    }

    /// Whether the kept `readiness` still holds with the clock at `now`: no
    /// instant it holds until has come, no run's instant was set or cleared
    /// and no cancel was asked since it was worked out.
    fn holds_at(&self, readiness: &Summary, now: SystemTime) -> bool {
        readiness.until.is_none_or(|until| now < until)
            && readiness.run_until == self.clock.shared().run_goes_until()
            && readiness.asks == self.clock.shared().asks()
    }

    /// The summary worked out now from this net's own firings and abandoned
    /// functions and the summaries of the nets inside, theirs worked out
    /// afresh as well where `fresh`.
    fn structure_now(&self, fresh: bool) -> Summary {
        let mut summary = Summary::default();
        for (index, slot) in self.transitions.iter().enumerate() {
            summary.in_flight |= slot.in_flight();
            for flight in &slot.flights {
                // A reserved firing is counted apart, and its function has
                // not started, as one between tries is, whose function does
                // not run: the longest is among those in flight.
                if flight.is_between_tries() {
                    summary.between_tries += 1;
                    continue;
                }
                let Some(launched_at) = flight.launched_at() else {
                    summary.reserved += 1;
                    continue;
                };
                summary.flights += 1;
                let earlier = summary.longest.as_ref().is_none_or(|longest| {
                    (launched_at, flight.id.0) < (longest.launched_at, longest.firing.0)
                });
                if earlier {
                    summary.longest = Some(LongestFiring {
                        firing: flight.id,
                        transition: TransitionId::of(self.family(), index),
                        launched_at,
                        path: Vec::new(),
                        nested_ids: Vec::new(),
                        cancel_asked: false,
                    });
                }
            }
            if slot.needs_thread() {
                for flight in slot.flights.iter().filter(|flight| !flight.is_waiting()) {
                    summary
                        .on_threads
                        .push((slot.share(), Arc::clone(&flight.watch)));
                }
            }
        }
        summary
            .on_threads
            .extend(self.abandoned.iter().filter_map(|each| {
                Some((each.counted.as_ref()?.per_thread(), Arc::clone(&each.watch)))
            }));
        summary
            .abandoned
            .extend(self.abandoned.iter().map(|each| StillRunning {
                path: Vec::new(),
                firing: each.firing,
                transition: each.transition,
                name: each.name.clone(),
                watch: Arc::clone(&each.watch),
                waited_for: each.waited_for,
                kind: each.kind,
            }));
        let taken_on = self.elsewhere.iter().map(|each| &each.watch);
        summary.taken_on = taken_on
            .filter(|watch| !watch.released())
            .cloned()
            .collect();
        let threads = self.unreleased.iter().map(|each| &each.watch);
        let loans = self.loaned.iter().map(|each| &each.watch);
        summary.keeping = threads
            .map(|watch| Keeping::Thread(Arc::clone(watch)))
            .chain(loans.map(|watch| Keeping::Loan(Arc::clone(watch))))
            .collect();
        let look = (!fresh).then_some(Look::Summary);
        self.look_inside(look, &mut |inside| {
            let inner = if fresh {
                Arc::new(inside.net.structure_now(true))
            } else {
                inside.net.summary()
            };
            summary.in_flight_within |= inner.in_flight;
            summary.flights += inner.flights;
            summary.reserved += inner.reserved;
            summary.between_tries += inner.between_tries;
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
            summary.keeping.extend(inner.keeping.iter().cloned());
            summary.taken_on.extend(inner.taken_on.iter().cloned());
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
            inner.is_at_rest()
        });
        summary
    }

    /// The readiness worked out now from this net's kept answers and the
    /// readiness of the nets a deep step enters, theirs worked out afresh as
    /// well where `fresh`.
    fn readiness_now(&self, fresh: bool) -> Summary {
        // What reads outside the net is asked again in each piece of work,
        // and a timed transition so asked is noted again.
        self.pend_external();
        let mut readiness = Summary {
            external: self.kept.reads_external(),
            work: self.clock.work(),
            run_until: self.clock.shared().run_goes_until(),
            asks: self.clock.shared().asks(),
            ..Summary::default()
        };
        for (index, slot) in self.transitions.iter().enumerate() {
            readiness.busy |= slot.in_flight() || self.kept_enabled(index);
        }
        // One reading says both what is due and until when the answer holds:
        // the clock may move meanwhile, and an instant it passed between two
        // would be neither launched for nor asked again at.
        let now = self.timed_now();
        readiness.can_launch = match self.uniform_priority() {
            Some(_) => !self.launchable().is_empty(),
            None => self
                .ranking_at(now)
                .map_or(true, |ranking| !ranking.offer().is_empty()),
        };
        // Once every answer it reads has been worked out.
        readiness.external |= self.kept.waits().any_failed();
        readiness.external |= self.kept.any_of_this_work();
        readiness.until = self.earliest_recheck().map(|(until, _)| until);
        // A timed transition not yet due waits for the clock, and the
        // readiness holds until it is due.
        if let Some(now) = now {
            for index in 0..self.transitions.len() {
                match self.gate(index, now) {
                    crate::waits::Gate::Later(due) => {
                        readiness.until = Some(readiness.until.map_or(due, |until| until.min(due)));
                        readiness.dues.push(due);
                    }
                    crate::waits::Gate::Due(due) => readiness.dues.push(due),
                    _ => {}
                }
            }
        }
        // A firing's next try not yet due waits for the clock as a timed
        // transition does, and holds the readiness until it is due; one due
        // is something to launch, so that a step or a run's pass enters the
        // net to launch it.
        for (at, _, _) in self.next_tries() {
            readiness.busy = true;
            if at > self.now() {
                readiness.until = Some(readiness.until.map_or(at, |until| until.min(at)));
            } else {
                readiness.can_launch = true;
            }
            readiness.dues.push(at);
            readiness.between.push(at);
        }
        // A firing between tries fails at its deadline whether or not its
        // transition is switched on: a run wakes for that as well.
        for at in self.deadlines_between_tries() {
            readiness.dues.push(at);
            readiness.between.push(at);
        }
        let look = (!fresh).then_some(Look::Readiness);
        self.look_inside(look, &mut |inside| {
            if !inside.at_rest {
                return false;
            }
            let inner = if fresh {
                Arc::new(inside.net.readiness_now(true))
            } else {
                inside.net.readiness()
            };
            let rests = inside.net.is_quiet_as(&inner);
            readiness.external |= inner.external;
            if inside.stepped {
                readiness.busy |= inner.busy;
                readiness.can_launch |= !inside.held && inner.can_launch;
            }
            // A net held still launches nothing, a try included, so its
            // times wake no one until that changes.
            if inside.held {
                return rests;
            }
            readiness.between.extend(inner.between.iter().copied());
            // Only a net a step enters asks its answers again, so only its
            // times wake anyone; but a run launches the tries due, and fails
            // the firings between tries past their deadline, in a net in a
            // place that takes no turn as well, and wakes for them.
            if inside.stepped {
                readiness.until = match (readiness.until, inner.until) {
                    (Some(one), Some(other)) => Some(one.min(other)),
                    (one, other) => one.or(other),
                };
                readiness.dues.extend(inner.dues.iter().copied());
            } else {
                readiness.dues.extend(inner.between.iter().copied());
            }
            rests
        });
        readiness
    }

    /// Whether `readiness`, this net's, has nothing to tell the net around
    /// until this net changes ([`Summary::is_quiet`]). A net a firing holds
    /// has less room while the firing lasts, which ends with no change of
    /// the net, and one that holds others still is passed over by no step.
    fn is_quiet_as(&self, readiness: &Summary) -> bool {
        readiness.is_quiet() && !self.is_held() && self.holds.is_empty()
    }

    /// Whether the summary and the readiness this net keeps both have
    /// nothing to tell the net around until this net changes; not where it
    /// keeps none.
    pub(crate) fn is_quiet_as_kept(&self) -> bool {
        self.kept
            .summary()
            .is_some_and(|summary| summary.is_at_rest())
            && self
                .kept
                .readiness()
                .is_some_and(|readiness| self.is_quiet_as(&readiness))
    }

    /// Has every look pass over the token at `at` of the place at `place`
    /// from now until it changes, if none of its nets has anything to tell
    /// by what it keeps: asks nothing.
    pub(crate) fn lay_to_rest(&self, place: usize, at: usize) {
        let slot = &self.places[place];
        let (Some(nested), Some((_, value))) = (slot.meta.nested, slot.tokens.get(at)) else {
            return;
        };
        let value: &dyn Any = &**value;
        if (nested.nets)(value)
            .iter()
            .all(|(_, inner)| inner.is_quiet_as_kept())
        {
            let arrival = slot.tokens.arrival_at(at);
            slot.tokens.rests(Look::Summary, arrival);
            slot.tokens.rests(Look::Readiness, arrival);
        }
    }

    /// The earliest time an answer this net, or a net inside it that its
    /// step enters, keeps holds until, on the tree's clock: when a run that
    /// waits with nothing to do asks again.
    pub(crate) fn recheck_at(&self) -> Option<SystemTime> {
        self.readiness().until
    }

    /// The earliest time an answer that this net, or a net inside it that
    /// its step enters, last gave of what reads external state holds until,
    /// as it is kept, asking nothing: when a program that has just looked
    /// for something to launch looks again, though the time has passed
    /// before it works out its wait, for which
    /// [`run_wake_since`](Net::run_wake_since) asks afresh.
    ///
    /// Hidden: for the runner crate.
    #[doc(hidden)]
    pub fn recheck_kept(&self) -> Option<SystemTime> {
        let mut earliest = self.earliest_recheck().map(|(at, _)| at);
        self.look_inside(Some(Look::Readiness), &mut |inside| {
            if inside.at_rest
                && inside.stepped
                && !inside.held
                && let Some(at) = inside.net.recheck_kept()
            {
                earliest = Some(earliest.map_or(at, |earliest| earliest.min(at)));
            }
            false
        });
        earliest
    }

    /// What a run that last looked at the clock's reading `since`, and
    /// found nothing to do, works out as it is about to end or sleep, in
    /// the piece of work of its round ([`Waking`]).
    pub(crate) fn waking(&self, since: SystemTime) -> Waking {
        let _work = self.begin_need();
        let readiness = self.readiness();
        let due = readiness.first_due_after(since);
        Waking {
            at: match (readiness.until, due) {
                (Some(one), Some(other)) => Some(one.min(other)),
                (one, other) => one.or(other),
            },
            due_later: due.is_some(),
            can_launch: readiness.can_launch,
        }
    }

    /// When a run that last looked at the clock's reading `since` looks
    /// again ([`waking`](Net::waking)): what [`recheck_in`](Net::recheck_in)
    /// answers, as an instant, and one that came due after `since`, which
    /// may be past, so that what comes due once the run has looked is not
    /// lost.
    ///
    /// Hidden: for the runner crate, whose started net wakes for it.
    #[doc(hidden)]
    pub fn run_wake_since(&self, since: SystemTime) -> Option<SystemTime> {
        self.waking(since).at
    }

    /// The earliest instant after the clock's reading that a run at rest
    /// wakes for ([`Summary::dues`]): a timed transition here or in a net a
    /// step enters, enabled and not yet due, or the next try or the deadline
    /// of a firing between tries in any net of the tree no firing holds
    /// still. While there is one and nothing is in flight, the net waits for
    /// the clock. `None` when there is none.
    ///
    /// Hidden: for the runner crate, whose started net sleeps while there is
    /// one.
    #[doc(hidden)]
    pub fn due_later(&self) -> Option<SystemTime> {
        self.readiness().first_due_after(self.now())
    }

    /// The first value `find` gives of this net, else of a net at rest
    /// inside it that no firing here holds still, at any depth, a driven
    /// one included, in walk order, a net before those inside it, with
    /// the way down to the net that gave it; only where a firing is between
    /// tries. The nets whose tries and deadlines
    /// [`due_later`](Net::due_later) counts.
    pub(crate) fn between_within<T>(
        &self,
        find: &dyn Fn(&Net) -> Option<T>,
    ) -> Option<(Vec<PathStep>, T)> {
        if self.summary().between_tries == 0 {
            return None;
        }
        if let Some(found) = find(self) {
            return Some((Vec::new(), found));
        }
        let mut found = None;
        self.each_at_work(&mut |inside, _| {
            if found.is_some() || !inside.at_rest || inside.held {
                return;
            }
            if let Some((mut path, value)) = inside.net.between_within(find) {
                path.insert(0, inside.step.clone());
                found = Some((path, value));
            }
        });
        found
    }

    /// Whether something firable here, or in a net a deep step enters, can
    /// launch now, asked afresh.
    pub(crate) fn can_launch_now(&self) -> bool {
        let _work = self.begin_need();
        self.can_launch_deep()
    }

    /// The real time until this net, or a net inside it that its step
    /// enters, asks again what it last worked out of a transition that
    /// reads external state with a
    /// [`recheck_every`](crate::ExternalState::recheck_every), an interval
    /// on the net's clock, or a [timed](crate::timing) transition there
    /// that is enabled comes due: zero once that time has come, and on a clock
    /// that moves at a rate, the time left on the clock divided by the
    /// rate. `None` while no answer it keeps has such a time, and on a
    /// clock that stands still before it, which no real time brings there
    /// ([`advance`](Net::advance) does). What a program that drives the net
    /// itself waits for beside each firing's
    /// [`real_time_left`](crate::FiringInfo::real_time_left), a frame loop
    /// among them: the endless run
    /// ([`drivers::run_indefinitely`](crate::drivers::run_indefinitely))
    /// wakes then, and a run that ends does not wait for it.
    ///
    /// Asking is one piece of work: what reads external state, here and
    /// inside, is asked again, once.
    pub fn recheck_in(&self) -> Option<std::time::Duration> {
        let _work = self.begin_need();
        let at = self.recheck_at()?;
        self.clock.shared().real_time_until(at)
    }

    /// The earliest instant anything is due in this net or any net inside
    /// it, at any depth, whether a firing holds it or takes it, and whether
    /// a step enters it or not: the due instant of a
    /// [timed](crate::timing) transition that is enabled and has not been
    /// chosen to fire for it, the instant a transition that reads
    /// external state with a
    /// [`recheck_every`](crate::ExternalState::recheck_every) is asked
    /// again, the
    /// [net-time deadline](crate::TransitionBuilder::net_time_deadline) of
    /// a firing in flight or between tries, and the next try of a firing
    /// between tries whose transition is switched on, neither for a firing
    /// whose cancel was asked. `None` when nothing is due. It may be before the clock's reading: what is due then is
    /// late, or held up. A run at rest wakes for less: not for a timed
    /// transition or a recheck in a net no step enters, nor for anything in
    /// a net a firing has taken or holds still ([`Net::waiting`]).
    ///
    /// It never blocks and asks no designer's function but the guards of
    /// timed transitions a change reached: what a frame loop asks each
    /// frame. On a clock that stands still, [`advance`](Net::advance) goes
    /// there.
    pub fn next_due(&self) -> Option<SystemTime> {
        self.first_due().map(|due| due.at)
    }

    /// The earliest thing due in this net or any net inside it, at any
    /// depth, whether a firing holds it or takes it, and whether a step
    /// enters it or not: a timed transition's due instant, the recheck of
    /// a transition whose last answer runs out, the deadline of a firing in
    /// flight or between tries, or a next try, read from what the nets keep
    /// and note. Among instants alike, the one met first in walk order, a
    /// net's own before those inside it; within a net, the due instants of
    /// timed transitions in the order the transitions are declared, then
    /// the rechecks in that order, then the deadlines by firing id, then
    /// the tries by firing id.
    pub(crate) fn first_due(&self) -> Option<Due> {
        self.first_due_of(true, true)
    }

    /// [`first_due`](Net::first_due), without `in_flight` leaving out the
    /// deadline of every firing in flight: what is due that no firing has
    /// launched for; and without `rechecks` every recheck, which launches
    /// nothing itself.
    pub(crate) fn first_due_of(&self, in_flight: bool, rechecks: bool) -> Option<Due> {
        let wanted = |kind| rechecks || kind != DueKind::Recheck;
        let flights = match in_flight {
            true => InFlight::Every,
            false => InFlight::None,
        };
        let mut due = self.own_due(flights, &wanted);
        self.each_inside(&mut |inside| {
            if let Some(inner) = inside.net.first_due_of(in_flight, rechecks)
                && due.as_ref().is_none_or(|due| inner.at < due.at)
            {
                due = Some(Due {
                    path: std::iter::once(inside.step.clone())
                        .chain(inner.path)
                        .collect(),
                    ..inner
                });
            }
        });
        due
    }

    /// The earliest thing due of this net's own, of a kind `wanted`: among
    /// instants alike, in the order [`first_due`](Net::first_due) gives.
    /// `in_flight` says of which firings in flight the deadline counts.
    pub(crate) fn own_due(
        &self,
        in_flight: InFlight,
        wanted: &dyn Fn(DueKind) -> bool,
    ) -> Option<Due> {
        let fires = self
            .earliest_wait()
            .map(|(at, index)| (at, index, DueKind::Fire));
        let rechecked = wanted(DueKind::Recheck)
            .then(|| self.earliest_recheck())
            .flatten()
            .map(|(at, index)| (at, index, DueKind::Recheck));
        let deadline = self
            .earliest_deadline(in_flight)
            .map(|(at, index, firing)| (at, index, DueKind::Deadline(firing)));
        let tried = self
            .next_tries()
            .into_iter()
            .min_by_key(|&(at, _, firing)| (at, firing.0))
            .map(|(at, index, firing)| (at, index, DueKind::Try(firing)));
        [fires, rechecked, deadline, tried]
            .into_iter()
            .flatten()
            .filter(|&(_, _, kind)| wanted(kind))
            .min_by_key(|&(at, index, kind)| (at, among_alike(index, kind)))
            .map(|due| self.own_due_at(due))
    }

    /// `kind` due at an instant of this net's own transition at an index.
    fn own_due_at(&self, (at, index, kind): (SystemTime, usize, DueKind)) -> Due {
        Due {
            at,
            transition: TransitionId::of(self.family(), index),
            name: self.transitions[index].name.clone(),
            net: self.id,
            path: Vec::new(),
            kind,
        }
    }

    /// Every thing due in this net or any net inside it at an instant
    /// `passed`, each once: by instant, and among instants alike in the
    /// order [`first_due`](Net::first_due) gives, which is the first of
    /// them.
    pub(crate) fn every_due(&self, passed: &dyn Fn(SystemTime) -> bool) -> Vec<Due> {
        self.every_due_as(passed, true)
    }

    /// The same as the nets last noted it, asking no designer's function.
    pub(crate) fn every_due_noted(&self, passed: &dyn Fn(SystemTime) -> bool) -> Vec<Due> {
        self.every_due_as(passed, false)
    }

    fn every_due_as(&self, passed: &dyn Fn(SystemTime) -> bool, asks: bool) -> Vec<Due> {
        let mut dues = self.dues_in_walk_order(passed, asks);
        // The sort keeps the walk's order among instants alike.
        dues.sort_by_key(|due| due.at);
        dues
    }

    /// The same, net by net as the tree is walked, whatever their instants.
    fn dues_in_walk_order(&self, passed: &dyn Fn(SystemTime) -> bool, asks: bool) -> Vec<Due> {
        let mut own = self.own_dues_in_order(asks);
        own.retain(|&(at, _, _)| passed(at));
        let mut dues: Vec<Due> = own.into_iter().map(|due| self.own_due_at(due)).collect();
        self.each_inside(&mut |inside| {
            for mut due in inside.net.dues_in_walk_order(passed, asks) {
                due.path.insert(0, inside.step.clone());
                dues.push(due);
            }
        });
        dues
    }

    /// The instant the next try of each firing of this net's own between
    /// tries is due, with its transition's index and its id: those whose
    /// transition is switched on and whose cancel was not asked, which alone
    /// launch. One whose wait failed
    /// for a changed parameter is due at once, from when it was worked out:
    /// the next call that lands fails it.
    pub(crate) fn next_tries(&self) -> Vec<(SystemTime, usize, FiringId)> {
        if !self.has_between_tries() {
            return Vec::new();
        }
        next_tries(&self.transitions).collect()
    }

    /// The net-time deadline of each firing of this net's own between
    /// tries whose transition declares one, whether or not that transition
    /// is switched on, but for one whose cancel was asked.
    fn deadlines_between_tries(&self) -> Vec<SystemTime> {
        if !self.has_between_tries() {
            return Vec::new();
        }
        self.transitions
            .iter()
            .flat_map(|slot| &slot.flights)
            .filter(|flight| flight.is_between_tries())
            .filter_map(|flight| flight.deadline_due())
            .collect()
    }

    /// The earliest net-time deadline after `since` of a firing between
    /// tries, here or in a net at rest inside that no firing holds still, a
    /// driven place's included: when a run that a function the engine
    /// abandoned holds up, having looked at the clock's reading `since`,
    /// looks again though none has returned, to fail that firing. A try
    /// that comes due meanwhile launches nothing and wakes no such run. It
    /// asks no function of a designer's.
    pub(crate) fn deadline_between_tries_since(&self, since: SystemTime) -> Option<SystemTime> {
        if self.summary().between_tries == 0 {
            return None;
        }
        let mut earliest = self
            .deadlines_between_tries()
            .into_iter()
            .filter(|at| *at > since)
            .min();
        self.each_at_work(&mut |inside, _| {
            if inside.at_rest
                && !inside.held
                && let Some(at) = inside.net.deadline_between_tries_since(since)
            {
                earliest = Some(earliest.map_or(at, |earliest| earliest.min(at)));
            }
        });
        earliest
    }

    /// The earliest net-time deadline of a firing of this net's own between
    /// tries, or in flight as `in_flight` says, with its transition's index
    /// and its id, but for one whose cancel was asked: the lowest id among
    /// those alike.
    pub(crate) fn earliest_deadline(
        &self,
        in_flight: InFlight,
    ) -> Option<(SystemTime, usize, FiringId)> {
        deadlines(&self.transitions, in_flight).min_by_key(|&(at, _, firing)| (at, firing.0))
    }

    /// [`NetError::InFlight`] for the first transition of this net with a
    /// firing in flight or reserved, if any.
    pub(crate) fn check_landed(&self) -> Result<(), NetError> {
        let holding = self
            .transitions
            .iter()
            .position(|slot| !slot.flights.is_empty());
        match holding {
            Some(index) => {
                let slot = &self.transitions[index];
                // One in flight, else one reserved, else one between tries.
                let first = slot
                    .flights
                    .iter()
                    .min_by_key(|flight| {
                        (flight.is_waiting(), flight.is_between_tries(), flight.id.0)
                    })
                    .expect("it has a firing");
                Err(NetError::InFlight {
                    transition: TransitionId::of(self.family(), index),
                    name: slot.name.clone(),
                    firing: first.id,
                    path: Vec::new(),
                    reserved: first.is_reserved(),
                    between_tries: first.is_between_tries(),
                    names: None,
                    also: Box::default(),
                })
            }
            None => Ok(()),
        }
    }

    /// [`check_landed`](Net::check_landed) here and in every net inside,
    /// at any depth, subnets and the nets tokens carry, at rest or taken, in
    /// walk order, the error's `path` naming the way down to the one found:
    /// what giving the tree a new clock asks, since a firing reserved or in
    /// flight keeps instants of the clock it was launched on.
    pub(crate) fn check_landed_in_tree(&self) -> Result<(), NetError> {
        self.check_landed()?;
        let mut found = Ok(());
        self.each_inside(&mut |inside| {
            if found.is_err() {
                return;
            }
            if let Err(NetError::InFlight {
                transition,
                name,
                firing,
                path,
                reserved,
                between_tries,
                ..
            }) = inside.net.check_landed_in_tree()
            {
                let path: Vec<PathStep> =
                    std::iter::once(inside.step.clone()).chain(path).collect();
                found = Err(NetError::InFlight {
                    transition,
                    name,
                    firing,
                    names: self.way_names(&path),
                    path,
                    reserved,
                    between_tries,
                    also: Box::default(),
                });
            }
        });
        found
    }

    /// Calls `visit` with each net directly inside this one: its subnets,
    /// and the nets of each token of a place that holds nets, at rest or
    /// taken by a firing in flight, places in order.
    pub(crate) fn each_inside(&self, visit: &mut dyn FnMut(Inside<'_>)) {
        self.look_inside(None, &mut |inside| {
            visit(inside);
            false
        });
    }

    /// Calls `visit` with each net directly inside this one with a firing
    /// under way, a function abandoned or a token a try that has ended keeps
    /// in use, in it or in a net inside it, and that net's summary, in the order of [`each_inside`](Net::each_inside):
    /// the others, which their places know by, are not come to
    /// ([`Look::Summary`]).
    pub(crate) fn each_at_work(&self, visit: &mut dyn FnMut(Inside<'_>, &Summary)) {
        self.look_inside(Some(Look::Summary), &mut |inside| {
            let summary = inside.net.summary();
            let rests = summary.is_at_rest();
            if !rests {
                visit(inside, &summary);
            }
            rests
        });
    }

    /// [`each_inside`](Net::each_inside), with a `look` passing over the
    /// tokens at rest whose nets it need not come to: `visit` says whether
    /// a net has nothing to tell that look until it changes, and a token all
    /// of whose nets say so is not come to again before then
    /// ([`Queue::rests`](crate::place::Queue::rests)).
    fn look_inside(&self, look: Option<Look>, visit: &mut dyn FnMut(Inside<'_>) -> bool) {
        if !self.holds_nets {
            return;
        }
        for (index, slot) in self.places.iter().enumerate() {
            // A window's tokens are its subnet's, and found there.
            if slot.meta.window.is_some() {
                continue;
            }
            let place = PlaceId(index as u32);
            let stepped = slot.meta.autonomous;
            if let Some(subnet) = &slot.subnet {
                let reached = subnet
                    .through
                    .iter()
                    .any(|transition| !self.transitions[transition.0 as usize].flights.is_empty());
                visit(Inside {
                    step: PathStep::Subnet { place },
                    net: subnet.net(),
                    at_rest: true,
                    stepped,
                    held: reached || subnet.is_shared(),
                    read_whole: subnet.is_shared(),
                });
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            let mut look_at = |token: TokenId, value: &ErasedToken, at_rest: bool| -> bool {
                let held = is_read(value);
                let value: &dyn Any = &**value;
                let mut rests = true;
                for (name, inner) in (nested.nets)(value) {
                    rests &= visit(Inside {
                        step: PathStep::Token {
                            place,
                            token,
                            net: name.to_owned(),
                        },
                        net: inner,
                        at_rest,
                        stepped: at_rest && stepped,
                        held,
                        read_whole: false,
                    });
                }
                rests
            };
            let known = look.and_then(|look| Some((look, slot.tokens.to_look_at(look)?)));
            match known {
                Some((look, arrivals)) => {
                    for arrival in arrivals {
                        let Some(at) = slot.tokens.find(arrival) else {
                            continue;
                        };
                        let (token, value) = &slot.tokens[at];
                        if look_at(*token, value, true) {
                            slot.tokens.rests(look, arrival);
                        }
                    }
                }
                None => {
                    for (token, value) in &slot.tokens {
                        look_at(*token, value, true);
                    }
                }
            }
            for taken in &slot.taken {
                look_at(taken.token, &taken.value, false);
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
        self.check_rest();
        let now = self.now();
        if let Some(kept) = self.kept.readiness()
            && !kept.external
            && self.holds_at(&kept, now)
        {
            let fresh = self.readiness_now(true);
            // A clock another thread moves may pass `until` while the
            // readiness is worked out afresh: the two are then of other
            // moments, and nothing to compare.
            if self.now() == now
                && let Err(differ) = kept.agrees_with(&fresh)
            {
                differs("a readiness", differ);
            }
        }
    }
}

impl Net {
    /// Checks that each token its place knows to be at rest for a look
    /// carries nets with nothing to tell it, worked out afresh, and panics
    /// where one has.
    fn check_rest(&self) {
        for slot in &self.places {
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            for (at, (token, value)) in slot.tokens.iter().enumerate() {
                let arrival = slot.tokens.arrival_at(at);
                let value: &dyn Any = &**value;
                for look in [Look::Summary, Look::Readiness] {
                    if !slot.tokens.at_rest(look, arrival) {
                        continue;
                    }
                    for (name, inner) in (nested.nets)(value) {
                        let rests = match look {
                            Look::Summary => inner.structure_now(true).is_at_rest(),
                            Look::Readiness => inner.is_quiet_as(&inner.readiness_now(true)),
                        };
                        assert!(
                            rests,
                            "the net {:?} passes over the net {name:?} of token {token}, which \
                             has something to tell its {look:?}",
                            self.id
                        );
                    }
                }
            }
        }
    }
}

/// Where `kind`, due of the transition at `index`, comes among the things
/// due at one instant in one net: the due instants of timed transitions, in
/// the order the transitions are declared, the rechecks in that order, the
/// deadlines by firing id, then the tries by firing id.
pub(crate) fn among_alike(index: usize, kind: DueKind) -> (u8, u64) {
    match kind {
        DueKind::Fire => (0, index as u64),
        DueKind::Recheck => (1, index as u64),
        DueKind::Deadline(firing) => (2, firing.get()),
        DueKind::Try(firing) => (3, firing.get()),
    }
}
