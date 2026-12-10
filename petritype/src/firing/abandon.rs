//! What the net notices of its firings at each call that changes it: a
//! firing dropped, or out of time, ends as failed; and a function the
//! engine abandoned, which keeps the net and every net inside it from
//! launching until it returns (since 2026-12-06).

use std::any::Any;
use std::sync::Arc;

use crate::clock::SystemTime;
use crate::deep::{Level, Way};
use crate::error::{FiringFailed, FunctionStillRunning, PathStep, TimedOut};
use crate::event::{Event, FailureKind};
use crate::ids::{FiringId, PlaceId, TokenId, TransitionId};
use crate::net::{Net, slot_of};
use crate::place::ErasedToken;
use crate::transition::{Abandoned, AbandonedFunction};

use super::hand_over::Overdue;
use super::{BodyWatch, Firing, Outcome};

/// A failure's error, erased.
type BoxedError = Box<dyn std::error::Error + Send + Sync>;

/// What the [`Failed`](Event::Failed) of a firing found dropped says.
pub(super) const DROPPED: &str = "the firing was dropped before it landed";

/// A function the engine abandoned in a net other than the one that keeps
/// this: a net around it, which lent it by a scope, or a net it replaced
/// ([`Net::continue_abandoned`]). It keeps the net from launching until it
/// returns, and is not listed as the net's own.
#[derive(Debug, Clone)]
pub(crate) struct Elsewhere {
    pub(crate) firing: FiringId,
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    pub(crate) watch: Arc<BodyWatch>,
}

/// What the [`Failed`](Event::Failed) of a firing cancelled in flight says.
pub(super) const CANCELLED: &str = "the firing was cancelled in flight";

/// How a firing found by a sweep, or cancelled, ends.
enum Ending {
    Dropped,
    TimedOut,
    Cancelled,
}

impl Net {
    /// Ends every firing of this net found dropped or out of time, and
    /// logs [`Event::FunctionReturned`] for each function the engine
    /// abandoned that has returned. Returns the firings ended, each with
    /// its outcome, in the order of their ids.
    ///
    /// A firing is dropped when the firing launched with its body in hand,
    /// or what its body returned, was dropped without landing, which its
    /// lapsed mark says; out of time when its time is up and its body
    /// has not returned, or returned late, or when it was given up at its
    /// limit and then dropped. Each has the tokens it took put
    /// back where they were, with their ids, as a failure puts them back;
    /// an [`Event::Failed`] of kind [`FailureKind::Cancelled`] or
    /// [`FailureKind::TimedOut`]; a failed count; and its transition free.
    /// A function still running is abandoned, runs on, and is listed in
    /// [`abandoned`](Net::abandoned) until it returns.
    ///
    /// The one place this is noticed, called first by every public call of
    /// the net's that launches, lands, puts or removes a token, imports,
    /// steps or lends a net inside it, and by [`catch_up`](Net::catch_up)
    /// and [`wait`](Net::wait).
    /// A read, through `&Net`, cannot change the net, so until one of these
    /// is called such a firing is in flight there, its tokens taken. A net
    /// inside this one notices its own at its own calls.
    pub(crate) fn sweep_firings(&mut self) -> Vec<Firing> {
        self.sweep_firings_but(None)
    }

    /// [`sweep_firings`](Net::sweep_firings), leaving out the firing
    /// `but`, which the caller is landing.
    pub(crate) fn sweep_firings_but(&mut self, but: Option<FiringId>) -> Vec<Firing> {
        self.tell_returned();
        let mut ended: Vec<(FiringId, TransitionId, Ending)> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| slot.flights.iter().map(move |flight| (index, flight)))
            .filter(|&(_, flight)| but.is_none_or(|but| but != flight.id))
            .filter_map(|(index, flight)| {
                // Given up at its limit before it was dropped, a firing ran
                // out of time; dropped otherwise, it was cancelled.
                let ending = if flight.watch.given_up() {
                    Ending::TimedOut
                } else if flight.mark.strong_count() == 0 {
                    Ending::Dropped
                } else if flight.watch.overdue() == Overdue::No {
                    return None;
                } else {
                    Ending::TimedOut
                };
                Some((flight.id, TransitionId(index as u32), ending))
            })
            .collect();
        if ended.is_empty() {
            return Vec::new();
        }
        // The count was read relaxed: what a dropped firing let go of before
        // its mark, its shares of the tokens it held, is seen let go of here.
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        ended.sort_unstable_by_key(|&(id, _, _)| id.0);
        ended
            .into_iter()
            .map(|(id, transition, ending)| self.end_flight(id, transition, ending))
            .collect()
    }

    /// Ends firing `id` of `transition`, in flight, as failed so: its tokens
    /// put back, its failure counted and told, its function abandoned if it
    /// still runs, and its outcome set. Its handle, ended.
    fn end_flight(&mut self, id: FiringId, transition: TransitionId, ending: Ending) -> Firing {
        let flight = self.transitions[transition.0 as usize]
            .take_flight(id)
            .expect("a firing that is ended is in flight until it is ended");
        self.mark_transition(transition);
        // A dropped firing's function does not run on: `start` keeps the
        // firing's mark with its body, and `run` returns only once the body
        // returned or was given up at its limit, which is told as timed out.
        // Asked all the same.
        let running = flight.watch.abandon();
        let name = self.transitions[transition.0 as usize].name.clone();
        let (kind, error): (FailureKind, BoxedError) = match ending {
            Ending::Dropped => (FailureKind::Cancelled, DROPPED.into()),
            Ending::Cancelled => (FailureKind::Cancelled, CANCELLED.into()),
            Ending::TimedOut => (
                FailureKind::TimedOut,
                Box::new(TimedOut {
                    firing: id,
                    transition,
                    name: name.clone(),
                    limit: flight.watch.limit,
                    abandoned: running,
                }),
            ),
        };
        // Listed before the `Failed`, for an observer to read there.
        if running {
            let watch = Arc::clone(&flight.watch);
            self.abandon(
                (id, transition, kind, flight.launched_at),
                watch,
                (flight.reading, flight.shares),
            );
        } else {
            drop(flight.shares);
            self.touch_all(&flight.reading);
        }
        let failed = FiringFailed {
            firing: id,
            transition,
            name,
            kind,
            error: Arc::from(error),
            path: Vec::new(),
            nested_ids: Vec::new(),
        };
        // Ended before it is told, for an observer to read there; then a
        // result that came back and waits is let go of with the firing, and
        // one that comes back later is let go of as it comes.
        flight.end.ended(Outcome::Failed(failed.clone()));
        drop(flight.end.take());
        self.put_back_failed(
            transition,
            id,
            (flight.consumed, flight.arcs),
            (kind, running),
            &*failed.error,
            || None,
        );
        Firing::own(self.id, id, transition, flight.end)
    }

    /// Cancels every firing in flight, in this net and in every net inside
    /// it at any depth (since 2026-12-07), once each net has landed what
    /// has returned, as every call of the net does first
    /// ([`catch_up`](Net::catch_up)): each firing still in flight fails as
    /// [cancelled](FailureKind::Cancelled), its tokens put back where they
    /// were with their ids, its [`Event::Failed`] told to the observers and
    /// the record, and its [`Firing`] carrying that outcome. A function
    /// still running is abandoned: it runs on, listed in
    /// [`abandoned`](Net::abandoned), and the net launches nothing until it
    /// returns; a body that had not started never runs. Hands back every
    /// firing it ended, landed or failed, this net's own first, each net's
    /// as `catch_up` gives them and then those it cancelled, in the order of
    /// their ids, those of a net inside with the way down to it
    /// ([`Firing::path`]).
    ///
    /// For a program that is about to replace its net, as a runner does at
    /// a reset: it cancels, then hands the old net to
    /// [`continue_abandoned`](Net::continue_abandoned) of the new one.
    ///
    /// ```
    /// # use std::sync::{Arc, Barrier};
    /// # use petritype::{FailureKind, Lent, NetBuilder, TakeArc};
    /// // The body says it has started, then waits until the test lets it go.
    /// let (started, gate) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    /// let (starts, held) = (Arc::clone(&started), Arc::clone(&gate));
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [7]);
    /// let slow = b
    ///     .transition("Slow", (TakeArc::new(inbox).named("n"),), (out.named("out"),), move |n: Lent<u32>| {
    ///         starts.wait();
    ///         held.wait();
    ///         (*n,)
    ///     })
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let firing = net.fire(slow)?.expect("named");
    /// started.wait();
    /// assert_eq!(net.cancel_in_flight(), [firing.clone()]);
    /// let failure = firing.outcome().and_then(|outcome| outcome.failure()).expect("failed");
    /// assert_eq!(failure.kind, FailureKind::Cancelled);
    /// assert_eq!(net.count(inbox.id()), 1, "its token is back");
    /// assert_eq!(net.abandoned().len(), 1, "its function still runs");
    /// gate.wait();
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn cancel_in_flight(&mut self) -> Vec<Firing> {
        let mut ended = self.catch_up();
        ended.extend(self.cancel_own());
        let mut ways = Vec::new();
        self.ways_in_flight(&mut Vec::new(), &mut ways);
        ways.sort_by_key(Vec::len);
        for way in ways {
            let found = self.within_way(&way, |inner: &mut Net, _: &[Level]| {
                let mut ended = inner.catch_up();
                ended.extend(inner.cancel_own());
                ended
            });
            let Ok(firings) = found else {
                continue;
            };
            ended.extend(firings.into_iter().map(|mut firing| {
                firing.path = way.iter().map(|level| level.step.clone()).collect();
                firing.nested_ids = way.iter().map(|level| level.id).collect();
                firing
            }));
        }
        ended
    }

    /// Cancels this net's own firings in flight, in the order of their ids.
    fn cancel_own(&mut self) -> Vec<Firing> {
        let mut flights: Vec<(FiringId, TransitionId)> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .map(move |flight| (flight.id, TransitionId(index as u32)))
            })
            .collect();
        flights.sort_unstable_by_key(|&(id, _)| id.0);
        flights
            .into_iter()
            .map(|(id, transition)| self.end_flight(id, transition, Ending::Cancelled))
            .collect()
    }

    /// The way down to each net inside this one, at any depth, that has a
    /// firing in flight, shallower first, `way` being the way to this net.
    fn ways_in_flight(&self, way: &mut Way, out: &mut Vec<Way>) {
        self.each_net_within(&mut |step, inner| {
            way.push(Level { step, id: inner.id });
            if inner
                .transitions
                .iter()
                .any(|slot| !slot.flights.is_empty())
            {
                out.push(way.clone());
            }
            inner.ways_in_flight(way, out);
            way.pop();
        });
    }

    /// For a driver whose firing `firing`'s time is up: ends it as timed
    /// out if it is in flight and its body has not returned in time, with
    /// whatever else this net finds ended. `Some(Some(failure))` when it
    /// ended now, `Some(None)` when it is in flight and not ended, its body
    /// having returned in time, and `None` when it is not in flight here.
    pub(crate) fn end_if_timed_out(&mut self, firing: FiringId) -> Option<Option<FiringFailed>> {
        let in_flight = self
            .transitions
            .iter()
            .any(|slot| slot.flight(firing).is_some());
        if !in_flight {
            return None;
        }
        Some(
            self.sweep_firings()
                .into_iter()
                .find(|ended| ended.id == firing)
                .and_then(|ended| ended.outcome().and_then(Outcome::failure).cloned()),
        )
    }

    /// Logs [`Event::FunctionReturned`] for each of this net's abandoned
    /// functions that has returned, in the order they were abandoned, and
    /// forgets those of other nets that have.
    fn tell_returned(&mut self) {
        self.elsewhere.retain(|other| !other.watch.returned());
        if self.abandoned.iter().all(|each| !each.watch.released()) {
            return;
        }
        let (returned, running): (Vec<_>, Vec<_>) = std::mem::take(&mut self.abandoned)
            .into_iter()
            .partition(|each| each.watch.released());
        self.abandoned = running;
        self.kept.forget_summary();
        for AbandonedFunction {
            firing,
            transition,
            net,
            held,
            shares,
            ..
        } in returned
        {
            // The tokens it held are free from here, and no sooner.
            drop(shares);
            for (place, _) in held {
                self.touch(place);
            }
            self.emit(|| Event::FunctionReturned {
                firing,
                transition,
                net,
            });
        }
    }

    /// Lists the function of the firing `firing` of `transition`, which
    /// still runs, as abandoned, with the net's share of each token it
    /// reads: the tokens stay in use until the net finds it returned
    /// ([`tell_returned`](Net::tell_returned)), and not as its thread lets go
    /// of its own shares.
    pub(crate) fn abandon(
        &mut self,
        (firing, transition, kind, launched_at): (FiringId, TransitionId, FailureKind, SystemTime),
        watch: Arc<BodyWatch>,
        (reading, shares): (Vec<(PlaceId, TokenId)>, Vec<ErasedToken>),
    ) {
        self.abandoned.push(AbandonedFunction {
            firing,
            transition,
            net: self.id,
            name: self.transition_name(transition),
            kind,
            launched_at,
            watch,
            held: reading,
            shares,
        });
    }

    /// Adds to the abandoned function of `firing` the net's share of each
    /// token its firing took, `held`, now put back: it stays in use, as the
    /// function may still read it, until the net finds the function
    /// returned.
    pub(crate) fn keep_put_back(&mut self, firing: FiringId, held: &[(PlaceId, TokenId)]) {
        let shares: Vec<((PlaceId, TokenId), ErasedToken)> = held
            .iter()
            .filter_map(|&(place, token)| {
                let slot = slot_of(&self.places, place)?;
                let at = slot.position(token)?;
                Some(((place, token), Arc::clone(&slot.tokens[at].1)))
            })
            .collect();
        let own = self.id;
        if let Some(abandoned) = self
            .abandoned
            .iter_mut()
            .rev()
            .find(|each| each.firing == firing && each.net == own)
        {
            for (token, share) in shares {
                abandoned.held.push(token);
                abandoned.shares.push(share);
            }
        }
    }

    /// Marks what a token taken or read, or free again, in each place of
    /// `held` reaches.
    pub(crate) fn touch_all(&mut self, held: &[(PlaceId, TokenId)]) {
        for &(place, _) in held {
            self.touch(place);
        }
    }

    /// The functions the engine abandoned in this net's own firings, which
    /// had not returned when the net last looked, in the order they were
    /// abandoned (since 2026-12-06). While any function abandoned in this
    /// net, in a net inside it, or in a net around it that lent it by a
    /// scope still runs, the net launches nothing
    /// ([`FunctionStillRunning`](crate::FunctionStillRunning)). Each is
    /// dropped from the list, and [`Event::FunctionReturned`] logged, at
    /// the net's first call that changes it after the function returned
    /// ([`catch_up`](Net::catch_up) among them).
    pub fn abandoned(&self) -> Vec<Abandoned> {
        self.abandoned
            .iter()
            .map(|each| Abandoned {
                firing: each.firing,
                transition: each.transition,
                net: each.net,
                kind: each.kind,
                launched_at: each.launched_at,
            })
            .collect()
    }

    /// Takes on the abandoned functions of the net this one replaces,
    /// `before`, that still run, so that the net still launches nothing
    /// until they return: for a program that replaces its net by one
    /// rebuilt from the same recipe, as a runner does at a reset, which
    /// does not lift the refusal (since 2026-12-06). Call it beside
    /// [`continue_firing_ids`](Net::continue_firing_ids), after
    /// [`cancel_in_flight`](Net::cancel_in_flight) of `before`.
    ///
    /// The function of a firing still in flight in `before`, at any depth,
    /// whose body has not returned is taken on as abandoned too (since
    /// 2026-12-07), so that a program that replaces its net without
    /// cancelling first still launches nothing until it returns.
    ///
    /// Each of `before`'s own, and each it took on itself, is listed in
    /// [`abandoned`](Net::abandoned) here, under its firing's id and its
    /// transition in the net whose firing it was ([`Abandoned::net`]),
    /// whether or not this net has a transition of that name, and logged as
    /// returned here ([`Event::FunctionReturned`]); one of a firing still
    /// in flight is listed as cancelled. Those of nets inside `before`
    /// keep this net from launching and are not listed. Each calls what
    /// this net's [`wake_on_return`](Net::wake_on_return) gave, if it gave
    /// anything, when it returns.
    pub fn continue_abandoned(&mut self, before: &Net) {
        let in_flight = before
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights.iter().map(move |flight| AbandonedFunction {
                    firing: flight.id,
                    transition: TransitionId(index as u32),
                    net: before.id,
                    name: slot.name.clone(),
                    kind: FailureKind::Cancelled,
                    launched_at: flight.launched_at,
                    watch: Arc::clone(&flight.watch),
                    held: Vec::new(),
                    shares: Vec::new(),
                })
            });
        let own = before
            .abandoned
            .iter()
            .map(|each| AbandonedFunction {
                // Its tokens were the old marking's.
                held: Vec::new(),
                shares: Vec::new(),
                ..each.clone()
            })
            .chain(in_flight)
            .filter(|each| !each.watch.returned());
        self.abandoned.extend(own);
        let mut deeper = Vec::new();
        before.abandoned_within(&mut deeper);
        before.in_flight_within(&mut deeper);
        self.elsewhere
            .extend(before.elsewhere.iter().cloned().chain(deeper));
        self.elsewhere.retain(|other| !other.watch.returned());
        self.kept.forget_summary();
        if self.wake.is_some() {
            self.spread_wake();
        }
    }

    /// Every firing in flight in a net inside this one, at any depth, whose
    /// body has not returned, appended to `out` as a function that would
    /// be abandoned with it, each named in its own net.
    fn in_flight_within(&self, out: &mut Vec<Elsewhere>) {
        self.each_net_within(&mut |_, inner| {
            for (index, slot) in inner.transitions.iter().enumerate() {
                for flight in slot
                    .flights
                    .iter()
                    .filter(|flight| !flight.watch.returned())
                {
                    out.push(Elsewhere {
                        firing: flight.id,
                        transition: TransitionId(index as u32),
                        name: slot.name.clone(),
                        watch: Arc::clone(&flight.watch),
                    });
                }
            }
            inner.in_flight_within(out);
        });
    }

    /// The first function the engine abandoned that keeps this net from
    /// launching, if one still runs (since 2026-12-06): one of this net's
    /// own, of a net inside it at any depth, of a net around it that lent
    /// it by a scope, or of a net it replaced
    /// ([`continue_abandoned`](Net::continue_abandoned)). While one does,
    /// every launch here and in every net inside this one is refused with
    /// it. A read: it changes nothing, so a function that has returned is
    /// not listed here, though the net logs its return only at its next
    /// call that changes it.
    pub fn function_still_running(&self) -> Option<FunctionStillRunning> {
        self.refuse_while_abandoned().err()
    }

    /// Refuses a launch, here or in any net inside this one, while a
    /// function the engine abandoned still runs: one of this net's own, of a
    /// net inside it, of a net around it that lent it, or of a net it
    /// replaced. The first one found is named.
    pub(crate) fn refuse_while_abandoned(&self) -> Result<(), FunctionStillRunning> {
        let around = self.around.as_ref().and_then(std::sync::Weak::upgrade);
        let elsewhere = self
            .elsewhere
            .iter()
            .chain(around.iter().flat_map(|around| around.iter()))
            .find(|other| !other.watch.returned());
        if let Some(other) = elsewhere {
            return Err(FunctionStillRunning {
                firing: other.firing,
                transition: other.transition,
                name: other.name.clone(),
                path: Vec::new(),
                around: true,
            });
        }
        match self.still_running_within() {
            Some(refusal) => Err(refusal),
            None => Ok(()),
        }
    }

    /// The first function abandoned in this net's own firings, or in a net
    /// inside it at any depth, that still runs, named from here.
    fn still_running_within(&self) -> Option<FunctionStillRunning> {
        self.summary().still_running()
    }

    /// Every function abandoned in a net inside this one, at any depth,
    /// that still runs, appended to `out`, each named in its own net.
    fn abandoned_within(&self, out: &mut Vec<Elsewhere>) {
        self.each_net_within(&mut |_, inner| {
            out.extend(
                inner
                    .abandoned
                    .iter()
                    .filter(|each| !each.watch.returned())
                    .map(|each| Elsewhere {
                        firing: each.firing,
                        transition: each.transition,
                        name: each.name.clone(),
                        watch: Arc::clone(&each.watch),
                    }),
            );
            inner.abandoned_within(out);
        });
    }

    /// Every function abandoned that keeps this net from launching and still
    /// runs: its own, those of the nets inside it, of a net around it that
    /// lent it and of a net it replaced. What a scope lends the nets inside
    /// it with.
    pub(crate) fn abandoned_everywhere(&self) -> Vec<Elsewhere> {
        let mut out: Vec<Elsewhere> = self
            .abandoned
            .iter()
            .filter(|each| !each.watch.returned())
            .map(|each| Elsewhere {
                firing: each.firing,
                transition: each.transition,
                name: each.name.clone(),
                watch: Arc::clone(&each.watch),
            })
            .collect();
        self.abandoned_within(&mut out);
        let around = self.around.as_ref().and_then(std::sync::Weak::upgrade);
        out.extend(
            self.elsewhere
                .iter()
                .chain(around.iter().flat_map(|around| around.iter()))
                .filter(|other| !other.watch.returned())
                .cloned(),
        );
        out
    }

    /// Calls `visit` with every net one level inside this one, each with
    /// the step that leads to it: the nets of every token of every place
    /// that holds nets, passive places and tokens firings in flight took
    /// included, and the subnet of every subnet place.
    pub(crate) fn each_net_within(&self, visit: &mut dyn FnMut(PathStep, &Net)) {
        if !self.holds_nets {
            return;
        }
        for (index, slot) in self.places.iter().enumerate() {
            let place = PlaceId(index as u32);
            if let Some(subnet) = &slot.subnet {
                visit(PathStep::Subnet { place }, &subnet.net);
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            let at_rest = slot.tokens.iter().map(|(token, value)| (*token, value));
            let taken = slot.taken.iter().map(|taken| (taken.token, &taken.value));
            for (token, value) in at_rest.chain(taken) {
                let value: &dyn Any = &**value;
                for (name, inner) in (nested.nets)(value) {
                    let step = PathStep::Token {
                        place,
                        token,
                        net: name.to_owned(),
                    };
                    visit(step, inner);
                }
            }
        }
    }
}

/// A firing whose [`Launched`](super::Launched) or
/// [`Completed`](super::Completed), handed out by `launch` for this
/// crate's tests, is dropped instead of landed is a failed firing, of kind
/// `Cancelled`. The net notices at its next call that changes it: the
/// tokens the firing took go back where they were, with their ids, a
/// `Failed` is logged, the firing counts as failed, and its transition is
/// free. Until then every read still has it in flight. (A `Firing` that
/// `fire` hands back is a handle: dropping it leaves the firing to land.)
#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use crate::control::{Control, Value};
    use crate::drivers::{self, DriverError, Limits, Mode, RunSignal};
    use crate::error::{LandError, NetError};
    use crate::firing::Launched;
    use crate::test_support::{Gate, Waiting};
    use crate::{
        Command, Counts, Event, FailureKind, Firing, FiringId, Launch, Lent, Net, NetBuilder,
        Outcome, PlaceId, PlaceRef, PlacedToken, ReadArc, Stepping, SubnetRef, TakeArc, TokenId,
        TransitionId,
    };

    /// `Inbox` holding `1, 2, 3`, a port, and `Copy`, which passes each one
    /// on to `Out`; `Spare` holding one token, and `Other`, which passes it
    /// on to `Out` too; a nested place `Desks` holding one net and a subnet
    /// place `Room`, for the scopes; and a control `add` that puts a token
    /// in `Inbox`.
    struct Fixture {
        net: Net,
        inbox: PlaceRef<u32>,
        spare: PlaceRef<u32>,
        desks: PlaceRef<Net>,
        room: SubnetRef,
        copy: TransitionId,
        other: TransitionId,
    }

    fn fixture() -> Fixture {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let spare = b.place::<u32>("Spare");
        let out = b.place::<u32>("Out");
        let desks = b.place_nested::<Net>("Desks");
        b.port(inbox);
        b.port(spare);
        b.seed(inbox, [1, 2, 3]);
        b.seed(spare, [9]);
        b.seed(desks, [NetBuilder::new().build().expect("an empty net")]);
        b.stepping(desks, Stepping::Passive);
        let room = b.subnet_place("Room", NetBuilder::new().build().expect("an empty net"));
        let copy = b
            .transition(
                "Copy",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let other = b
            .transition(
                "Other",
                (TakeArc::new(spare).named("spare"),),
                (out.named("out"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        b.control(Control::inject("add", "Add", inbox, |_, _| 4));
        let net = b.build().expect("builds");
        Fixture {
            net,
            inbox,
            spare,
            desks,
            room,
            copy,
            other,
        }
    }

    fn ids(net: &Net, place: PlaceId) -> Vec<TokenId> {
        net.tokens(place).map(|(id, _)| id).collect()
    }

    fn values(net: &Net, place: PlaceId) -> Vec<u32> {
        net.tokens(place)
            .map(|(_, value)| *value.downcast_ref::<u32>().expect("a u32"))
            .collect()
    }

    /// The `Failed` events among `events`, as (firing, kind, put back).
    fn failures(events: &[Event]) -> Vec<(FiringId, FailureKind, Vec<PlacedToken>)> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Failed {
                    firing,
                    kind,
                    put_back,
                    ..
                } => Some((*firing, *kind, put_back.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_dropped_firing_is_in_flight_until_the_next_call_that_changes_the_net() {
        let Fixture {
            mut net,
            inbox,
            copy,
            ..
        } = fixture();
        net.record_events(true);
        let before = ids(&net, inbox.id());
        drop(net.launch(copy).expect("enabled"));
        net.drain_events().for_each(drop);

        // Every read still has it in flight, its token taken.
        assert_eq!(net.in_flight(), [copy]);
        assert!(net.is_in_flight(copy));
        assert!(!net.is_enabled(copy));
        assert_eq!(values(&net, inbox.id()), [2, 3]);
        assert_eq!(
            net.counts(),
            Counts {
                launched: 1,
                landed: 0,
                failed: 0
            }
        );
        assert_eq!(net.counts().in_flight(), 1);
        assert!(
            net.transitions()
                .any(|(id, info)| id == copy && info.in_flight)
        );

        // The next call that changes the net ends it before it does
        // anything else: the token is back where it was, with its id, ahead
        // of the new.
        let added = net.put(inbox, 4);
        assert!(net.in_flight().is_empty());
        assert!(net.is_enabled(copy), "its transition is free");
        assert_eq!(values(&net, inbox.id()), [1, 2, 3, 4]);
        let mut expected = before.clone();
        expected.push(added);
        assert_eq!(ids(&net, inbox.id()), expected);
        let counts = Counts {
            launched: 1,
            landed: 0,
            failed: 1,
        };
        assert_eq!(net.counts(), counts);
        assert_eq!(net.transition_counts(copy), counts);
        assert_eq!(net.counts().in_flight(), 0);

        let events: Vec<Event> = net.drain_events().collect();
        assert!(
            matches!(
                &events[..],
                [
                    Event::Failed { firing, transition, kind: FailureKind::Cancelled, error, .. },
                    Event::Added { token, .. },
                ] if *firing == FiringId::new(1)
                    && *transition == copy
                    && *token == added
                    && error == "the firing was dropped before it landed"
            ),
            "the Failed first, then what the call did: {events:?}"
        );
        assert_eq!(
            failures(&events)[0].2,
            [PlacedToken {
                arc: 0,
                place: inbox.id(),
                id: before[0]
            }],
            "the token it took, by its arc"
        );

        // And the transition fires again as any other.
        net.fire_and_wait(copy).expect("fires");
        assert_eq!(
            net.counts(),
            Counts {
                launched: 2,
                landed: 1,
                failed: 1
            }
        );
    }

    #[test]
    fn a_dropped_completed_fails_the_same_way_and_its_result_is_lost() {
        let Fixture {
            mut net,
            inbox,
            copy,
            ..
        } = fixture();
        net.record_events(true);
        let before = ids(&net, inbox.id());
        let completed = net.launch(copy).expect("enabled").run();
        assert!(completed.succeeded());
        drop(completed);
        assert_eq!(net.in_flight(), [copy], "a read still has it in flight");

        net.step_one()
            .expect("nothing fails")
            .expect("Copy fires again");
        let events: Vec<Event> = net.drain_events().collect();
        assert_eq!(
            failures(&events),
            [(
                FiringId::new(1),
                FailureKind::Cancelled,
                vec![PlacedToken {
                    arc: 0,
                    place: inbox.id(),
                    id: before[0]
                }]
            )]
        );
        assert_eq!(
            values(&net, inbox.id()),
            [2, 3],
            "Copy took the token put back, the oldest"
        );
        assert_eq!(
            net.counts(),
            Counts {
                launched: 2,
                landed: 1,
                failed: 1
            }
        );
    }

    /// A `Completed` that `Launched::start` hands over and the test drops
    /// fails its firing as cancelled, as a dropped `Launched` does.
    #[test]
    fn a_completed_handed_over_and_dropped_fails_as_cancelled() {
        let Fixture {
            mut net,
            inbox,
            copy,
            ..
        } = fixture();
        net.record_events(true);
        let (done, came) = mpsc::channel();
        net.launch(copy)
            .expect("enabled")
            .start(move |completed| done.send(completed).expect("the test listens"));
        drop(came.recv().expect("the body returns"));
        net.catch_up();
        let events: Vec<Event> = net.drain_events().collect();
        assert_eq!(
            failures(&events)
                .into_iter()
                .map(|(_, kind, _)| kind)
                .collect::<Vec<_>>(),
            [FailureKind::Cancelled]
        );
        assert_eq!(values(&net, inbox.id()), [1, 2, 3], "its token back");
    }

    /// Each call that launches, lands, puts or removes a token, imports,
    /// steps or lends a net inside, made after a firing was dropped, ends
    /// it first: its `Failed` is the first event the call logs. `land` is
    /// handed `Other`'s firing, launched by hand before the drop, and
    /// `wait` `Other`'s firing, ended before the drop.
    #[test]
    fn every_call_that_changes_the_net_ends_a_dropped_firing_first() {
        type Call = fn(&mut Fixture, Option<Launched>, Option<Firing>);
        let calls: Vec<(&str, Call)> = vec![
            ("launch", |f, _, _| {
                let firing = f.net.launch(f.copy).expect("free again, so enabled");
                f.net.land(firing.run()).expect("lands");
            }),
            ("land", |f, other, _| {
                let other = other.expect("Other in flight");
                f.net.land(other.run()).expect("lands");
            }),
            ("fire", |f, _, _| {
                let firing = f.net.fire(f.copy).expect("free again").expect("named");
                f.net.wait(&[firing]).expect("its own");
            }),
            ("unnamed fire", |f, _, _| {
                let firing = f.net.fire(None).expect("fires").expect("one fires");
                f.net.wait(&[firing]).expect("its own");
            }),
            ("step", |f, _, _| {
                let firings = f.net.step().expect("steps");
                assert_eq!(firings.len(), 2, "Copy and Other");
                f.net.wait(&firings).expect("its own");
            }),
            ("wait", |f, _, ended| {
                let ended = ended.expect("Other ended");
                f.net.wait(&[ended]).expect("its own");
            }),
            ("catch_up", |f, _, _| {
                f.net.catch_up();
            }),
            ("put", |f, _, _| {
                f.net.put(f.inbox, 4);
            }),
            ("try_put", |f, _, _| {
                f.net.try_put(f.inbox, 4).expect("a port");
            }),
            ("extend", |f, _, _| {
                f.net.extend(f.inbox, [4]);
            }),
            ("try_extend", |f, _, _| {
                f.net.try_extend(f.inbox, [4]).expect("a port");
            }),
            ("set_tokens", |f, _, _| f.net.set_tokens(f.inbox, [4])),
            ("try_set_tokens", |f, _, _| {
                f.net.try_set_tokens(f.inbox, [4]).expect("a port");
            }),
            ("remove", |f, _, _| {
                let token = ids(&f.net, f.spare.id())[0];
                f.net.remove(f.spare.id(), token).expect("there");
            }),
            ("replace", |f, _, _| {
                let token = ids(&f.net, f.spare.id())[0];
                f.net.replace(f.spare, token, 8).expect("there");
            }),
            ("apply", |f, _, _| {
                f.net.apply(Command::put(f.inbox, 4)).expect("a port");
            }),
            ("press", |f, _, _| {
                f.net.press("add", Value::None).expect("puts");
            }),
            ("nested_scope", |f, _, _| {
                let token = ids(&f.net, f.desks.id())[0];
                f.net
                    .nested_scope(f.desks.id(), token, |_| ())
                    .expect("lends");
            }),
            ("subnet_scope", |f, _, _| {
                f.net.subnet_scope(f.room.id(), |_| ()).expect("lends");
            }),
        ];
        for (name, call) in calls {
            let mut f = fixture();
            f.net.record_events(true);
            let other = (name == "land").then(|| f.net.launch(f.other).expect("enabled"));
            let ended = (name == "wait").then(|| {
                f.net
                    .fire_with(f.other, Launch::WAIT)
                    .expect("enabled")
                    .expect("named")
            });
            drop(f.net.launch(f.copy).expect("enabled"));
            f.net.drain_events().for_each(drop);
            assert_eq!(f.net.counts().failed, 0, "{name}: not yet");

            call(&mut f, other, ended);

            let events: Vec<Event> = f.net.drain_events().collect();
            assert!(
                matches!(
                    events.first(),
                    Some(Event::Failed { transition, kind: FailureKind::Cancelled, .. })
                        if *transition == f.copy
                ),
                "{name}: the Failed comes first: {events:?}"
            );
            assert_eq!(f.net.transition_counts(f.copy).failed, 1, "{name}");
            assert!(f.net.in_flight().is_empty(), "{name}: nothing is in flight");
        }
    }

    /// A run changes the net: a firing dropped before it is ended as the
    /// run begins, in every way of running, so the run fires its
    /// transition, the fuse sees it enabled, and nothing is left in flight
    /// when the run returns, one dropped by `each_round` included. A
    /// dropped firing is not the run's: it is neither counted in the run's
    /// summary nor stops the run.
    #[test]
    fn a_run_ends_a_dropped_firing_before_it_looks_at_what_is_enabled() {
        fn copier() -> (Net, PlaceRef<u32>, TransitionId) {
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            let out = b.place::<u32>("Out");
            b.port(inbox);
            b.seed(inbox, [1, 2]);
            let copy = b
                .transition(
                    "Copy",
                    (TakeArc::new(inbox).named("inbox"),),
                    (out.named("out"),),
                    |n: Lent<u32>| (n.pass_on(),),
                )
                .id();
            (b.build().expect("builds"), inbox, copy)
        }

        for mode in [Mode::Sequential, Mode::Concurrent] {
            let (mut net, inbox, copy) = copier();
            drop(net.launch(copy).expect("enabled"));
            let summary = drivers::run(&mut net, mode, Limits::default()).expect("quiesces");
            assert!(summary.quiesced, "{mode:?}");
            assert_eq!(summary.counts.landed, 2, "{mode:?}: both tokens");
            assert_eq!(summary.counts.failed, 0, "{mode:?}: not the run's");
            assert_eq!(net.counts().failed, 1, "{mode:?}: the net's");
            assert!(net.in_flight().is_empty(), "{mode:?}");
            assert_eq!(net.count(inbox.id()), 0, "{mode:?}");

            let (mut net, inbox, copy) = copier();
            drop(net.launch(copy).expect("enabled"));
            let fuse = Limits {
                error_after_n_firings: Some(0),
                ..Limits::default()
            };
            assert!(
                matches!(
                    drivers::run(&mut net, mode, fuse),
                    Err(DriverError::TooManyFirings { transition, .. }) if transition == copy
                ),
                "{mode:?}: the fuse sees Copy enabled once its dropped firing is ended"
            );
            assert_eq!(net.count(inbox.id()), 2, "{mode:?}: nothing consumed");

            let (mut net, _, copy) = copier();
            let signal = RunSignal::new();
            drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
                drop(net.launch(copy).expect("enabled"));
                signal.stop();
            })
            .expect("stops");
            assert!(
                net.in_flight().is_empty(),
                "{mode:?}: the firing each_round dropped is ended before the run returns"
            );
            assert_eq!(net.counts().failed, 1, "{mode:?}");
        }
    }

    #[test]
    fn firings_found_dropped_end_in_the_order_of_their_ids() {
        let Fixture {
            mut net,
            inbox,
            spare,
            copy,
            other,
            ..
        } = fixture();
        net.record_events(true);
        let first = net.launch(other).expect("enabled");
        let second = net.launch(copy).expect("enabled");
        drop(second);
        drop(first);
        net.drain_events().for_each(drop);
        net.put(inbox, 4);
        let events: Vec<Event> = net.drain_events().collect();
        let ended: Vec<(FiringId, PlaceId)> = failures(&events)
            .into_iter()
            .map(|(firing, _, put_back)| (firing, put_back[0].place))
            .collect();
        assert_eq!(
            ended,
            [
                (FiringId::new(1), spare.id()),
                (FiringId::new(2), inbox.id())
            ]
        );
        assert_eq!(net.counts().failed, 2);
    }

    /// With an auto-concurrency of two, one firing dropped fails alone, as
    /// cancelled, and its sibling lands.
    #[test]
    fn a_dropped_firing_fails_alone_and_its_sibling_lands() {
        let mut b = NetBuilder::new();
        let orders = b.place::<u32>("Orders");
        let plates = b.place::<u32>("Plates");
        b.seed(orders, [1, 2]);
        let cook = b
            .transition(
                "Cook",
                (TakeArc::new(orders).named("order"),),
                (plates.named("plate"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .auto_concurrency(2)
            .id();
        let mut net = b.build().expect("a kitchen");
        let kept = net.launch(cook).expect("enabled");
        let dropped = net.launch(cook).expect("a second cook");
        let dropped_id = dropped.id();
        drop(dropped);
        let ended = net.catch_up();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].id(), dropped_id);
        assert!(
            matches!(
                ended[0].outcome(),
                Some(Outcome::Failed(failed)) if failed.kind == FailureKind::Cancelled
            ),
            "{ended:?}"
        );
        assert!(net.is_in_flight(cook), "the other is still out");
        assert_eq!(net.enabling_degree(cook), 1, "its order is back");
        net.land(kept.run()).expect("its own");
        assert_eq!(net.count(plates.id()), 1);
        assert_eq!(net.transition_counts(cook).failed, 1);
    }

    #[test]
    fn a_dropped_reader_lets_go_of_what_it_read_at_once_and_puts_nothing_back() {
        let mut b = NetBuilder::new();
        let notes = b.place::<u32>("Notes");
        let out = b.place::<u32>("Out");
        b.seed(notes, [7]);
        let look = b
            .transition(
                "Look",
                (ReadArc::new(notes).named("notes"),),
                (out.named("out"),),
                |n: &u32| (*n,),
            )
            .id();
        let take = b
            .transition(
                "Take",
                (TakeArc::new(notes).named("notes"),),
                (out.named("out"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let mut net = b.build().expect("builds");
        net.record_events(true);
        drop(net.launch(look).expect("enabled"));
        // The read is let go of with the firing, so a take of the token can
        // launch, and the fire ends the reader first.
        let taking = net
            .fire(take)
            .expect("the token is no longer read")
            .expect("named");
        let events: Vec<Event> = net.drain_events().collect();
        assert_eq!(
            failures(&events),
            [(FiringId::new(1), FailureKind::Cancelled, Vec::new())],
            "a token only read never left its place"
        );
        assert!(net.wait(&[taking]).expect("its own")[0].landed());
        assert_eq!(
            net.transition_counts(look),
            Counts {
                launched: 1,
                landed: 0,
                failed: 1
            }
        );
    }

    #[test]
    fn a_dropped_firing_that_took_a_token_carrying_a_net_puts_it_back_held_by_nothing() {
        let mut b = NetBuilder::new();
        let desks = b.place_nested::<Net>("Desks");
        let gone = b.place_nested::<Net>("Gone");
        b.seed(desks, [NetBuilder::new().build().expect("an empty net")]);
        let move_desk = b
            .transition(
                "Move",
                (TakeArc::new(desks).named("desk"),),
                (gone.named("gone"),),
                |desk: Lent<Net>| (desk.pass_on(),),
            )
            .id();
        let mut net = b.build().expect("builds");
        let token = ids(&net, desks.id())[0];
        drop(net.launch(move_desk).expect("enabled"));
        net.nested_scope(desks.id(), token, |nets| {
            assert_eq!(nets.len(), 1, "back, and lent as any token is");
        })
        .expect("the token is back in its place, held by nothing");
        assert_eq!(ids(&net, desks.id()), [token]);
        assert_eq!(net.transition_counts(move_desk).failed, 1);
    }

    #[test]
    fn a_completed_from_another_net_is_refused_and_ends_nothing() {
        let Fixture { mut net, copy, .. } = fixture();
        net.record_events(true);
        let Fixture {
            net: mut elsewhere,
            copy: elsewhere_copy,
            ..
        } = fixture();
        drop(net.launch(copy).expect("enabled"));
        net.drain_events().for_each(drop);

        let foreign = elsewhere.launch(elsewhere_copy).expect("enabled").run();
        let refused: LandError = net.land(foreign).expect_err("another net's");
        assert!(
            matches!(refused.error(), NetError::ForeignFiring { .. }),
            "{refused:?}"
        );
        assert_eq!(net.in_flight(), [copy], "the refusal changed nothing");
        assert_eq!(net.drain_events().count(), 0);
        assert_eq!(net.counts().failed, 0);
        let (_, handed_back) = refused.into_parts();
        elsewhere
            .land(handed_back.expect("handed back"))
            .expect("lands where it was launched");
    }

    /// A `Completed` that `run` gave up on at its transition's real-time
    /// limit, then dropped, is a firing that ran out of time, its function
    /// abandoned, not a cancelled one.
    #[test]
    fn a_firing_given_up_at_its_limit_and_dropped_ran_out_of_time() {
        let limit = Duration::from_millis(20);
        let gate = Gate::default();
        let held = gate.clone();
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [7]);
        let work = b
            .transition(
                "Work",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                move |n: Lent<u32>| {
                    held.pass();
                    (n.pass_on(),)
                },
            )
            .real_time_limit(limit)
            .id();
        let mut net = b.build().expect("one transition");
        net.record_events(true);

        // `run` waits for the body until its limit and no longer: the body
        // is held at its gate meanwhile.
        let completed = net.launch(work).expect("enabled").run();
        assert!(!completed.succeeded());
        drop(completed);
        let failed = net.catch_up();
        assert_eq!(failed.len(), 1);
        let kinds: Vec<FailureKind> = failures(&net.drain_events().collect::<Vec<_>>())
            .into_iter()
            .map(|(_, kind, _)| kind)
            .collect();
        assert_eq!(kinds, [FailureKind::TimedOut]);
        assert!(
            matches!(failed[0].outcome(), Some(Outcome::Failed(failure)) if failure.kind == FailureKind::TimedOut)
        );
        assert_eq!(net.abandoned().len(), 1, "its function runs on");
        gate.open();
    }

    /// An import, which refuses while a firing is in flight, ends a dropped
    /// one first, and then goes ahead.
    #[cfg(feature = "serde")]
    #[test]
    fn an_import_ends_a_dropped_firing_and_then_loads() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.serializable(inbox);
        b.serializable(out);
        b.seed(inbox, [1]);
        let copy = b
            .transition(
                "Copy",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let mut net = b.build().expect("builds");
        net.record_events(true);
        drop(net.launch(copy).expect("enabled"));
        net.drain_events().for_each(drop);
        net.import_marking(&crate::Marking::new())
            .expect("nothing is in flight once the dropped firing is ended");
        let events: Vec<Event> = net.drain_events().collect();
        assert!(
            matches!(
                &events[..],
                [
                    Event::Failed {
                        kind: FailureKind::Cancelled,
                        ..
                    },
                    Event::Resynced
                ]
            ),
            "{events:?}"
        );
        assert_eq!(net.count(inbox.id()), 0, "the import emptied it");
    }
}
