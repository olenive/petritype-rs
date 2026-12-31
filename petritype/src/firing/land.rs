//! The landing of a firing, [`land`](Net::land): the in-flight mark
//! cleared first of all, then what the transition function produced landed
//! in its output places, or its failure accounted for.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use crate::amount_given::{AmountsRefused, Given, Position};
use crate::carried::{Act, Write};
use crate::clock::LandingBegan;
use crate::deep::Level;
use crate::encapsulated::{Hold, RefusedNets};
use crate::erased::{ArcAddress, ErasedOutcome, ErasedOutput, OutputTarget};
use crate::error::{
    FiringFailed, KeyRefused, LandError, LaterFailure, NetError, OutputFault, OutputRefused,
    Panicked, PassOnFault, PassOnRefused, PathStep, ReachRefused, ResultRefusal,
};
use crate::event::{Event, FailureKind, PlacedToken};
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::index::KeyValues;
use crate::lent::Ticket;
use crate::nested::NestedVtable;
use crate::net::{Net, refused_key, slot_of};
use crate::observe::Panic;
use crate::place::{ErasedToken, KeptKeys, PlaceSlot, Taken};
use crate::placement::PlacementError;
use crate::said::{Quotable, Said};
use crate::transition::{Amount, OutputRule};

use super::abandon::HeldBy;
use super::{Completed, End, Firing, Outcome};

/// A failure as a firing carries it.
type BoxedError = Box<dyn std::error::Error + Send + Sync>;

/// A failure as a firing carries it, shared.
type SharedError = Arc<dyn std::error::Error + Send + Sync>;

/// What landing works through: the firing, less what it produced.
struct Landing {
    transition: TransitionId,
    id: FiringId,
    consumed: Vec<(PlaceId, TokenId)>,
    /// Beside `consumed`, the input arc that took each token.
    arcs: Vec<usize>,
    /// Beside `consumed`, whether each token taken carries nets.
    carried: Vec<bool>,
    /// For a batch firing, its times: each output arc's fixed numbers
    /// count that many times over.
    times: Option<u64>,
    /// What it does at quantitative places, as its first moment had it.
    moves: Option<crate::amount_arcs::Moves>,
    /// Where its outcome is kept for the program.
    end: Arc<End>,
    /// The writes refused to its function, which its error may quote.
    met: Vec<Quotable>,
}

/// A firing's failure as its landing finds it: what it fails with, of which
/// kind, and what failed after that in the same firing, with the nets a
/// refused write that followed names, as the firing's hold recorded them.
struct Failure {
    error: SharedError,
    kind: FailureKind,
    later: Option<Box<LaterFailure>>,
    later_nets: Option<RefusedNets>,
}

impl Failure {
    /// A failure that nothing followed.
    fn alone(error: SharedError, kind: FailureKind) -> Failure {
        Failure {
            error,
            kind,
            later: None,
            later_nets: None,
        }
    }
}

/// Why a result is refused, with the output arc it is of, `None` for what goes
/// along no output arc of its transition.
type RefusedAlong = (Option<usize>, ResultRefusal);

/// Why [`prepare`](Net::prepare) did not prepare a landing: the error the
/// landing fails with, and the net it names by id, for a caller that names
/// nets its own way: the net the transition function's writes went into,
/// for writes that would leave a place below its minimum.
struct Unprepared {
    error: BoxedError,
    nets: Option<RefusedNets>,
}

impl From<BoxedError> for Unprepared {
    fn from(error: BoxedError) -> Unprepared {
        Unprepared { error, nets: None }
    }
}

/// Whether a failure of `kind`, alone, fails only its try while tries
/// remain (`rules/firing.md` 25): its transition function's or its
/// placement function's, or a try past its real-time limit. A result that
/// cannot be placed, a cancel, a passed deadline and a function the net is
/// given end the firing whatever tries remain.
fn tried_again(kind: FailureKind) -> bool {
    matches!(
        kind,
        FailureKind::TransitionFunction | FailureKind::PlacementFunction | FailureKind::TimedOut
    )
}

/// What a landing has checked and settled before it writes
/// ([`prepare`](Net::prepare)): each output resolved, beside the output arc
/// it goes by, the outputs whose nets were swapped in, and the keys of each
/// output. Those of what the transition function's writes put or move are
/// with each [`Write`], read as it was made.
struct Prepared {
    resolved: Vec<(PlaceId, Checked)>,
    out_arcs: Vec<usize>,
    swapped: Vec<usize>,
    out_keys: Vec<Option<KeyValues>>,
    /// What the transition function gave along the arcs that leave their
    /// amounts to it.
    given: Given,
}

/// One output, checked: a new token, the position among the tokens the
/// firing took of one passed on, or of one carried on with the new token
/// that carries its nets on.
enum Checked {
    New(ErasedToken),
    PassedOn(usize),
    CarriedOn(usize, ErasedToken),
}

/// Why a net a firing reaches is where the landing looks for it.
const NET_AT: &str = "a write names a net of a token the firing took";

/// Why a token a firing took is unshared at its landing: the firing's own
/// share is dropped first, and nothing else holds one, since an arc that
/// takes passes over a token being read, and no arc reads a token taken.
const UNSHARED: &str = "a token taken is its place's alone once its firing lands";

/// Why a place keeps a token its firing in flight took.
const KEPT: &str = "a place keeps the tokens a firing in flight took";

impl Net {
    // ----- landing --------------------------------------------------------

    /// Lands a firing whose transition function the caller ran itself, for
    /// this crate's unit tests. It clears the in-flight mark and writes what
    /// the transition function produced.
    ///
    /// All or nothing: every output, and every write the transition
    /// function made into a net it reaches, is checked before any token
    /// lands, its place, a token passed on, and the keys its place reads,
    /// so a firing that cannot be applied writes nothing at all and fails,
    /// its tokens back where they were and the nets it reaches as they
    /// were. The mark is cleared first of all, on the failing path too, so
    /// that a failure never strands the transition in flight. The firing's
    /// hold on the nets it lent its transition function ends then too: a
    /// token it used up is dropped held by nothing, and its `Drop` may work
    /// its nets as the program does.
    ///
    /// Emits [`Event::Landed`] naming the firing and the tokens that landed
    /// (or [`Event::Failed`] if the firing failed), and adds one to the
    /// transition's landed (or failed) [`counts`](Net::counts). A failed
    /// firing has
    /// its tokens back in their places before the `Failed` event is
    /// appended, so an observer that re-reads the marking when it sees that
    /// event sees them there.
    ///
    /// # Errors
    ///
    /// A [`LandError`], whose [`error`](LandError::error) is
    /// [`NetError::ForeignFiring`] if the `Completed` was launched by
    /// another net, [`NetError::NotInFlight`] if this net has not that
    /// firing in flight (its transition has none, or another), and
    /// [`NetError::FiringFailed`] if the
    /// transition function returned `Err` or panicked, named a place it may
    /// not write to, here or in a net it reaches, passed on or carried on a
    /// token it may not ([`PassOnRefused`]), or produced or wrote a token
    /// whose keys its place refuses ([`KeyRefused`](crate::KeyRefused), a
    /// key function's panic included). The net is untouched in the first
    /// two cases (the firings it finds dropped are not ended either), and
    /// the `Completed` comes back in the error
    /// ([`into_completed`](LandError::into_completed)), so that it can
    /// still land in the net that launched it. In the third the net is
    /// consistent, with the firing's tokens back in their places, and the
    /// transition no longer in flight: nothing comes back.
    ///
    /// `?` turns the error into a [`NetError`], dropping a `Completed` it
    /// carries.
    ///
    /// # Panics
    ///
    /// Not for a panicking transition function, whose panic arrives as a
    /// failure, nor for a key function's, which fails the firing, nor for a
    /// [`Nested::nets_mut`](crate::Nested::nets_mut) that panics as a token
    /// is carried on ([`Lent::carry_on`](crate::Lent::carry_on)). One that
    /// answered then and panics later, as the transition function's writes
    /// into the nets it reaches are applied, goes on to the caller. The
    /// mark is cleared by then, so the transition is not left in flight;
    /// what had been written stays, and the rest is lost.
    #[cfg(test)]
    pub(crate) fn land(&mut self, completed: Completed) -> Result<(), LandError> {
        self.one_call(Result::is_err, |net| {
            net.land_handed_into(completed, &mut Vec::new(), None)
        })
    }

    /// Lands a firing the call under way launched and ran, failing no other
    /// firing that is out of time.
    #[cfg(test)]
    pub(crate) fn land_handed_alone(&mut self, completed: Completed) -> Result<(), LandError> {
        self.one_call(Result::is_err, |net| {
            let completed = net.lands_here(completed)?;
            net.land_completed(completed).map_err(LandError::failed)
        })
    }

    /// Lands `completed`, every other firing out of time failed first and
    /// appended to `swept`, within the landing that `began`, if in one.
    fn land_handed_into(
        &mut self,
        completed: Completed,
        swept: &mut Vec<Firing>,
        began: Option<&LandingBegan>,
    ) -> Result<(), LandError> {
        let completed = self.lands_here(completed)?;
        swept.extend(self.sweep_firings_but(Some(completed.id), began));
        self.land_completed(completed).map_err(LandError::failed)
    }

    /// `completed`, of a firing in flight in this net, or its refusal.
    fn lands_here(&self, completed: Completed) -> Result<Completed, LandError> {
        // The stamp first, exactly as a `PlaceRef` is checked before it is
        // used as an index: a `TransitionId` from another net would otherwise
        // name whatever transition sits at that index here.
        if completed.net != self.id {
            let name = format!("{:?}", completed.transition);
            let foreign = NetError::ForeignFiring(Box::new(crate::error::FiringOutOfReach {
                net: self.id,
                firing: completed.id,
                transition: completed.transition,
                name,
                from: completed.net,
                why: crate::error::OutOfReach::AnotherTree,
                net_name: self.display_name(),
            }));
            return Err(LandError::handed_back(foreign, completed));
        }
        // By its id: a firing of the transition launched since this one
        // was ended is not this one.
        let in_flight = self
            .transitions
            .get(completed.transition.0 as usize)
            .is_some_and(|slot| slot.flight(completed.id).is_some());
        if !in_flight {
            let grounded = NetError::NotInFlight {
                transition: completed.transition,
                name: self.transition_name(completed.transition),
            };
            return Err(LandError::handed_back(grounded, completed));
        }
        Ok(completed)
    }

    /// Lands every firing of this net whose transition function had
    /// returned as the landing `began`, and whose result waits here, in the
    /// order the firings were launched: what every call that lands does
    /// first. Hands back what it landed or failed, each with its outcome,
    /// together with any other firing swept while doing so. One whose
    /// function returned since stays in flight, for the next landing.
    pub(crate) fn land_returned(&mut self, began: &LandingBegan) -> Vec<Firing> {
        let mut ready: Vec<FiringId> = self
            .transitions
            .iter()
            .flat_map(|slot| slot.flights.iter())
            .filter(|flight| flight.returned_by(began))
            .map(|flight| flight.id)
            .collect();
        if ready.is_empty() {
            return Vec::new();
        }
        ready.sort_unstable_by_key(|id| id.0);
        let mut ended = Vec::new();
        for id in ready {
            if let Some(handle) = self.land_firing_into(id, &mut ended, Some(began)) {
                ended.push(handle);
            }
        }
        ended
    }

    /// Lands firing `firing` of this net, if its transition function has
    /// returned and its result waits here: its handle, with its outcome.
    /// `None` when it is not in flight here, or its result does not wait
    /// here.
    /// Within the landing that `began`, if in one.
    pub(crate) fn land_firing(
        &mut self,
        firing: FiringId,
        began: Option<&LandingBegan>,
    ) -> Option<Firing> {
        self.land_firing_into(firing, &mut Vec::new(), began)
    }

    /// [`land_firing`](Net::land_firing), appending every firing swept before
    /// the landing to `swept`.
    pub(crate) fn land_firing_into(
        &mut self,
        firing: FiringId,
        swept: &mut Vec<Firing>,
        began: Option<&LandingBegan>,
    ) -> Option<Firing> {
        let handle = self.firing_in_flight(firing)?;
        if handle.end.cancel_asked() {
            // Whichever call lands it ends it as the cancel would.
            swept.extend(self.sweep_firings_but(None, began));
            return Some(handle);
        }
        let completed = handle.end.take()?;
        // Its failure is kept in its outcome.
        self.one_call(
            |()| false,
            |net| {
                let _ = net.land_handed_into(completed, swept, began);
            },
        );
        Some(handle)
    }

    /// Lands firing `firing` of this net where its transition function has
    /// returned and its result waits here, as
    /// [`land_firing`](Net::land_firing) does, but failing no other firing
    /// that is out of time: within a call under way.
    pub(crate) fn land_alone(&mut self, firing: FiringId) {
        let returned = self
            .firing_in_flight(firing)
            .filter(|handle| !handle.end.cancel_asked())
            .and_then(|handle| handle.end.take());
        if let Some(completed) = returned {
            // Its failure is kept in its outcome.
            let _ = self.land_completed(completed);
        }
    }

    // ----- the landing, written once --------------------------------------

    /// The landing, with the stamp and the in-flight slot already checked.
    /// The loans of an async function still out once it lands or fails are
    /// watched ([`watch_loans`](Net::watch_loans)).
    pub(super) fn land_completed(&mut self, completed: Completed) -> Result<(), FiringFailed> {
        let watch = Arc::clone(&completed.watch);
        let inline = self.transitions[completed.transition.0 as usize].inline;
        self.clock.shared().landing(&watch, inline);
        let held: Vec<(PlaceId, TokenId)> = if watch.loans_out() > 0 {
            self.transitions[completed.transition.0 as usize]
                .flight(completed.id)
                .map(|flight| flight.held().collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let by = (completed.id, completed.transition);
        let landed = self.land_completed_now(completed);
        self.watch_loans(by, &watch, held);
        landed
    }

    /// [`land_completed`](Net::land_completed), its loans not looked at.
    fn land_completed_now(&mut self, completed: Completed) -> Result<(), FiringFailed> {
        let Completed {
            transition,
            id,
            mut taken,
            reads,
            outcome,
            away,
            hold,
            watch,
            mark,
            ..
        } = completed;
        // Taken out before anything else can go wrong, on the failing path
        // too: DESIGN §7 promises a consistent net after a failure, and a
        // flight left in its slot would strand the transition in flight.
        // Taken before the firing's mark lapses below, so that the net never
        // takes this firing for a dropped one.
        let flight = self
            .take_flight(transition, id)
            .expect("a firing lands in the transition it is in flight in");
        drop(mark);
        self.mark_transition(transition);
        // What it came to is here: the copy its watch kept for a cancel that
        // found it not yet here is let go of.
        drop(watch.take_in_time());
        // The room it held is free again, whether it lands or fails: what
        // it produces lands in the same change. So is the room it reserved
        // in the nets it took, though a transition function abandoned below
        // keeps its hold. A firing that tries again holds both again.
        self.release_room(&flight.room);
        let kept_hold = flight.hold.upgrade();
        if let Some(hold) = &kept_hold {
            hold.ended();
        }
        // Whether a failure of a kind that is tried again tries again.
        let tries_left = flight.try_number < self.transitions[transition.0 as usize].tries();
        // A transition function that had not returned when it ran out of a
        // limit, or never started, or that returned late, fails as out of
        // time, by the limit it ran out of first, whatever it made: its
        // result and its writes are refused. One that has not returned is
        // abandoned.
        let let_go = watch.let_go_in_time();
        let late = match &outcome {
            None => Some(watch.abandon(let_go)),
            Some(_) if watch.returned_late() => Some(false),
            Some(_) => None,
        };
        if let Some(running) = late {
            // A task its executor let go of, waited for here, came back with
            // nothing: cancelled, or out of the limit that had passed by
            // then, whatever tries remain.
            let (mut kind, mut error): (FailureKind, SharedError) = if let_go {
                (FailureKind::Cancelled, Arc::new(super::LetGo::default()))
            } else {
                let (kind, error) = watch.ran_out_failure(
                    transition,
                    self.transition_name(transition),
                    (running, false),
                );
                (kind, error.into())
            };
            // What the function came to as it returned late or was stopped,
            // a write refused to it first, follows: the limit or the cancel
            // leads, whichever call ends the firing. Its result is refused.
            let came_to = watch.take_came_to();
            let later_nets = came_to.as_ref().and_then(|came_to| came_to.nets);
            let mut later = came_to.map(|came_to| Box::new(came_to.later));
            // Why its function is abandoned, if it is, which a wait
            // that fails below does not change.
            let abandoned_as = kind;
            if kind == FailureKind::TimedOut
                && tries_left
                && !watch.let_go_late()
                && later.as_ref().is_none_or(|later| tried_again(later.kind))
            {
                match self.next_try_due(transition, id, flight.try_number) {
                    Ok(next_try) => {
                        let tried = super::tries::Tried {
                            kind,
                            error,
                            nets: None,
                            later,
                            later_nets,
                            abandoned: running,
                            watch,
                            hold: hold.or(kept_hold),
                            next_try,
                        };
                        self.go_between_tries(transition, flight, tried);
                        drop(taken);
                        drop(reads);
                        if let Some(ended) = self.end_if_past_deadline(id, transition) {
                            return Err(ended
                                .outcome()
                                .and_then(Outcome::failure)
                                .cloned()
                                .expect("a firing past its deadline failed"));
                        }
                        return Ok(());
                    }
                    // The wait leads, and the try it followed is told
                    // after it, as its `TryFailed` would have told it.
                    Err(failed) => {
                        later = Some(Box::new(LaterFailure::tried(
                            (kind, error, None),
                            later,
                            later_nets,
                        )));
                        kind = FailureKind::NetFunction;
                        error = Arc::new(failed);
                    }
                }
            }
            drop(kept_hold);
            drop(hold);
            let carried = taken.iter().map(|holding| holding.carried).collect();
            drop(taken);
            drop(reads);
            let launched_at = flight
                .launched_at()
                .expect("a firing whose time is up was launched");
            let firing = Landing {
                transition,
                id,
                consumed: flight.consumed,
                arcs: flight.arcs,
                carried,
                times: flight.times,
                moves: flight.moves,
                end: flight.end,
                met: watch.refused(),
            };
            // Listed before the `Failed`, for an observer to read there.
            let held_by = if running {
                self.abandon(
                    (id, transition, abandoned_as, launched_at),
                    watch,
                    (flight.reading, flight.shares),
                );
                HeldBy::Function
            } else {
                self.let_go_unless_held(
                    (id, transition),
                    watch,
                    away,
                    (flight.reading, flight.shares),
                )
            };
            let failure = Failure {
                error,
                kind,
                later,
                later_nets,
            };
            let failed = self.fail_so(firing, failure, held_by, None);
            return Err(failed);
        }
        let outcome = outcome.expect("a function that returned in time has an outcome");
        // Told only if the firing lands: `land_outcome` drops it otherwise.
        let note = watch.take_note();
        self.landing_took = watch.took().map(|took| (id, took));
        // The transition function has returned, so the firing's hold on the
        // nets it lent ends here, its writes and its refusal taken out
        // first: a token used up below is held by nothing, and its `Drop`
        // may do what it likes with its nets.
        let writes = hold.as_deref().map(Hold::take_writes).unwrap_or_default();
        let refused_nets = hold.as_deref().and_then(Hold::refused_nets);
        let limited = hold.as_deref().is_some_and(Hold::wrote_limited);
        let carried: Vec<bool> = taken.iter().map(|holding| holding.carried).collect();
        // The firing's own failure, decided before anything is let go of,
        // with its kind: the transition function returned `Err`, panicked
        // or wrote where it may not, or its writes take a place over its
        // capacity as they land together, each as it was asked as it was
        // made; its placement function panicked; or its deadline failed at
        // the launch, which is no failure of either. A firing with tries
        // left tries again, but for a failure of a function the net is
        // given, and one a result that cannot be placed follows.
        let (produced, mut failure): (_, Option<Failure>) = match outcome {
            ErasedOutcome::Ok(produced) => {
                let refused = if limited {
                    self.check_written_room(&flight.consumed, &writes).err()
                } else {
                    None
                };
                (
                    Some(produced),
                    refused
                        .map(|error| Failure::alone(error.into(), FailureKind::TransitionFunction)),
                )
            }
            ErasedOutcome::Err(error) => {
                let kind = if error.is::<crate::error::DeadlineFailed>() {
                    FailureKind::NetFunction
                } else {
                    FailureKind::TransitionFunction
                };
                (None, Some(Failure::alone(error, kind)))
            }
            ErasedOutcome::PlacementPanicked(panicked) => (
                None,
                Some(Failure::alone(
                    Arc::new(panicked),
                    FailureKind::PlacementFunction,
                )),
            ),
            // A write refused that the transition function did not pass on
            // fails the firing, and what the function came to after it is
            // told after it.
            ErasedOutcome::Refused(refused) => {
                let (refusal, then) = *refused;
                let later = match then {
                    ErasedOutcome::Ok(produced) => {
                        // Its shares let go of first, as for a landing, so
                        // that the nets of a token carried on can be swapped.
                        taken.clear();
                        let landing = Landing {
                            transition,
                            id,
                            consumed: flight.consumed.clone(),
                            arcs: flight.arcs.clone(),
                            carried: carried.clone(),
                            times: flight.times,
                            moves: flight.moves.clone(),
                            end: Arc::clone(&flight.end),
                            met: Vec::new(),
                        };
                        self.would_fail(&landing, produced, &writes, limited)
                            .map(|(error, kind, nets)| (SharedError::from(error), kind, nets))
                    }
                    ErasedOutcome::Err(error) => {
                        Some((error, FailureKind::TransitionFunction, None))
                    }
                    ErasedOutcome::PlacementPanicked(panicked) => Some((
                        Arc::new(panicked) as SharedError,
                        FailureKind::PlacementFunction,
                        None,
                    )),
                    ErasedOutcome::Refused(_) => {
                        unreachable!("a function's outcome is told with one refusal")
                    }
                };
                let later_nets = later.as_ref().and_then(|(.., nets)| *nets);
                let failure = Failure {
                    error: refusal,
                    kind: FailureKind::TransitionFunction,
                    later: later
                        .map(|(error, kind, _)| Box::new(LaterFailure::shared(kind, error))),
                    later_nets,
                };
                (None, Some(failure))
            }
        };
        // A failure that a later one follows is tried again only where
        // each alone would be: a refused write and then a result that
        // cannot be placed end the firing at once.
        if tries_left
            && failure.as_ref().is_some_and(|failure| {
                tried_again(failure.kind)
                    && failure
                        .later
                        .as_ref()
                        .is_none_or(|later| tried_again(later.kind))
            })
            && let Some(Failure {
                error,
                kind,
                later,
                later_nets,
            }) = failure.take()
        {
            match self.next_try_due(transition, id, flight.try_number) {
                Ok(next_try) => {
                    let tried = super::tries::Tried {
                        kind,
                        error,
                        nets: refused_nets,
                        later,
                        later_nets,
                        abandoned: false,
                        watch,
                        hold: hold.or(kept_hold),
                        next_try,
                    };
                    self.go_between_tries(transition, flight, tried);
                    drop(taken);
                    drop(reads);
                    if let Some(ended) = self.end_if_past_deadline(id, transition) {
                        return Err(ended
                            .outcome()
                            .and_then(Outcome::failure)
                            .cloned()
                            .expect("a firing past its deadline failed"));
                    }
                    return Ok(());
                }
                // The wait leads, and the try it followed is told after it,
                // as its `TryFailed` would have told it.
                Err(failed) => {
                    failure = Some(Failure {
                        later: Some(Box::new(LaterFailure::tried(
                            (kind, error, refused_nets),
                            later,
                            later_nets,
                        ))),
                        ..Failure::alone(Arc::new(failed), FailureKind::NetFunction)
                    });
                }
            }
        }
        drop(kept_hold);
        drop(hold);
        // Then the firing's shares: each token it took is its place's
        // alone, to put back, move, or write into the nets of, and each
        // token it read is free again, whether it lands or fails.
        drop(taken);
        drop(reads);
        drop(flight.shares);
        self.freed(&flight.reading);
        let firing = Landing {
            transition,
            id,
            consumed: flight.consumed,
            arcs: flight.arcs,
            carried,
            times: flight.times,
            moves: flight.moves,
            end: flight.end,
            met: watch.refused(),
        };
        // What the error said goes beside the `Failed`, for a caller that
        // names nets its own way.
        match (produced, failure) {
            (Some(produced), None) => {
                self.land_outcome(firing, produced, (writes, limited), refused_nets, note)
            }
            (_, Some(failure)) => Err(self.fail(firing, failure, refused_nets)),
            (None, None) => unreachable!("a function that failed has its failure"),
        }
    }

    /// Places what the transition function produced and applies what it
    /// wrote into the nets it reaches, or accounts for its failure.
    ///
    /// All or nothing, in four passes. The first checks every output, as
    /// DESIGN §6.2 asks, and every token passed on or moved into a port:
    /// one this firing took, once. The second puts the real nets into each
    /// token carried on, in place of its stand-ins, so that its keys read
    /// them. The third reads the keys of every token that would land, in a
    /// place here or in a port of a net the function reaches. Until here a
    /// failure undoes the swaps and puts every token back. The fourth
    /// writes: the function's writes into each net, then the outputs.
    ///
    /// The function's own failure was found before: anything that goes
    /// wrong here fails the firing as [`FailureKind::Unplaced`], which is
    /// never tried again. The function's `note` is told with the landing,
    /// and dropped with a failure.
    fn land_outcome(
        &mut self,
        firing: Landing,
        produced: crate::erased::Produced,
        (writes, limited): (Vec<Write>, bool),
        refused_nets: Option<RefusedNets>,
        note: Option<String>,
    ) -> Result<(), FiringFailed> {
        self.one_call(
            |_| false,
            |net| net.land_prepared(firing, produced, (writes, limited), refused_nets, note),
        )
    }

    /// [`land_outcome`](Net::land_outcome), within its call.
    fn land_prepared(
        &mut self,
        firing: Landing,
        produced: crate::erased::Produced,
        (writes, limited): (Vec<Write>, bool),
        refused_nets: Option<RefusedNets>,
        note: Option<String>,
    ) -> Result<(), FiringFailed> {
        let prepared = match self.prepare(&firing, produced, &writes, limited) {
            Ok(prepared) => prepared,
            Err(Unprepared { error, nets }) => {
                let failure = Failure::alone(error.into(), FailureKind::Unplaced);
                return Err(self.fail(firing, failure, nets.or(refused_nets)));
            }
        };
        let Prepared {
            mut resolved,
            out_arcs,
            out_keys,
            given,
            ..
        } = prepared;

        // The firing stands, and lands as one change, noted once its tokens
        // have moved and before its `Landed` is told. Nothing between lets
        // a panic go: an observer's is kept until the landing is whole.
        self.begin_change();
        // Each place's keeping of what it took ends.
        let Landing {
            transition,
            id,
            consumed,
            arcs,
            moves,
            end: firing_end,
            ..
        } = firing;
        let mut kept: Vec<Option<Taken>> = consumed
            .iter()
            .map(|&(place, token)| Some(self.release_taken(place, token)))
            .collect();
        if self.transitions[transition.0 as usize].frees_room {
            self.touch_out(&consumed);
        }
        if self.transitions[transition.0 as usize].frees_levels {
            self.touch_levels(&consumed);
        }
        // What is reserved in the nets of the tokens an arc that cancels it
        // took is cancelled now, the firing standing and nothing landed yet,
        // the transition function's writes after it; told before the
        // `Landed`.
        let (cancelled, cancelling) =
            self.cancel_reserved_taken(transition, (&consumed, &arcs), &mut kept, &mut resolved);
        let (mut written, panicked) = self.apply_writes(
            id,
            (&consumed, &cancelled),
            &mut kept,
            &mut resolved,
            writes,
        );
        for (written, cancelled) in written.iter_mut().zip(cancelled) {
            *written |= cancelled;
        }

        // A token passed on back to the place it was taken from is where it
        // stood, since it never left; to another place of its net it keeps
        // its id and arrives as the newest; through a port into another net
        // it takes an id of that net, since ids are per net. A token carried
        // on is a new token, under a new id.
        // What the `Landed` lists and the outcome keeps; and the tokens
        // whose nets may have something to tell.
        let mut landed = Vec::with_capacity(resolved.len());
        let mut carrying = Vec::new();
        for (((place, output), values), arc) in resolved.into_iter().zip(out_keys).zip(out_arcs) {
            let changed = match &output {
                Checked::PassedOn(at) | Checked::CarriedOn(at, _) => written[*at],
                Checked::New(_) => false,
            };
            let token = match output {
                Checked::New(value) | Checked::CarriedOn(_, value) => {
                    self.push_produced(place, value, values)
                }
                Checked::PassedOn(at) => {
                    let mut taken = kept[at]
                        .take()
                        .expect("a token is passed on once, as checked");
                    let (from, token) = consumed[at];
                    if from == place {
                        taken.keys = KeptKeys::Known(values);
                        self.settle(place, taken);
                        token
                    } else if self.same_holder(from, place) {
                        self.arrive(place, token, taken.value, values);
                        token
                    } else {
                        self.push_produced(place, taken.value, values)
                    }
                }
            };
            // The keys read as the landing was checked are those from before
            // its nets were written, or what is reserved there cancelled.
            if changed {
                self.landed_keys_changed(place, token);
            }
            landed.push(PlacedToken {
                arc,
                place,
                id: token,
            });
            if self.places[place.0 as usize].meta.nested.is_some() {
                carrying.push((place, token));
            }
        }
        // What was neither passed on nor moved is used up here, a token
        // carried on with the stand-ins it was left with.
        for (&(place, _), taken) in consumed.iter().zip(&kept) {
            if let Some(taken) = taken
                && let Some(nested) = slot_of(&self.places, place).and_then(|slot| slot.meta.nested)
            {
                self.keys_due_in_used_up(place, nested, &taken.value);
            }
        }
        drop(kept);
        // Work in flight in a net moved here stands elsewhere in the walk now.
        if self.transitions[transition.0 as usize]
            .whole
            .contains(&true)
        {
            self.restand();
        }

        // What the transition function wrote into a nested token that
        // landed is logged before the event that ends the firing, under the
        // place and the id that event announces for it. An observer that
        // panics as they are told does so once the firing has landed whole.
        let ((), lifting) = self.keeping_panics(|net| {
            for (place, token) in carrying {
                net.lift(place, token);
            }
        });
        // Its amounts land once its tokens have, in the same change.
        self.let_go_amounts(transition, (id, moves.as_ref()), Some(&given));
        self.end_change();
        // What it took and read was told at launch. Counted first, so that
        // an observer reads the net as the landing left it.
        self.transitions[transition.0 as usize].counts.landed += 1;
        let produced = if self.observed() {
            landed.clone()
        } else {
            Vec::new()
        };
        firing_end.ended(Outcome::Landed {
            produced: landed,
            note: note.clone(),
        });
        let told = TransitionId::of(self.family(), transition.0 as usize);
        let amounts = self.amounts_told(transition, moves.as_ref(), Some(&given));
        self.emit(|| Event::Landed {
            firing: id,
            transition: told,
            produced,
            note,
            amounts,
        });
        if let Some(panic) = cancelling.or(panicked).or(lifting) {
            std::panic::resume_unwind(panic);
        }
        Ok(())
    }

    /// The first three passes of [`land_outcome`](Net::land_outcome), which
    /// write nothing: every output and every token passed on or moved
    /// checked, the nets of each token carried on swapped in, and the keys
    /// of every token that would land read. An error is what the landing
    /// fails with, every net swapped back.
    fn prepare(
        &mut self,
        firing: &Landing,
        produced: crate::erased::Produced,
        writes: &[Write],
        limited: bool,
    ) -> Result<Prepared, Unprepared> {
        // A positional element's or a field's index came from the
        // transition function's return type, which was matched against the
        // output arcs at compile time, and a routed payload's from the
        // table resolved when the transition was declared, so their target
        // is an index and the bound stays a `debug_assert!`. A
        // [`Placement`](crate::Placement) names its arcs itself, from data,
        // so its targets are checked here, in the order of its list.
        //
        // A placement's tokens land in the order of its list, so two arcs
        // into one place may be interleaved; every other result lands arc by
        // arc, in the order the arcs are declared, each arc's tokens in the
        // order the result gave them. A placement is the one result whose
        // tokens are addressed by arc.
        // The amounts the function gave are judged first, and every one at fault is
        // told in the order declared, among what is wrong along the arcs of tokens.
        let moved = firing.moves.as_ref();
        let (produced, given, amounts) =
            self.part_given(firing.transition, firing.id, produced, moved);
        let placed = produced
            .iter()
            .any(|(target, _)| matches!(target, OutputTarget::Arc(_)));
        let mut passed = vec![false; firing.consumed.len()];
        let mut resolved = Vec::with_capacity(produced.len());
        // Beside `resolved`, the output arc each token goes by.
        let mut out_arcs = Vec::with_capacity(produced.len());
        // Every reason the result is refused, each with its output arc: of each
        // arc the first is told, after each name that is no output arc. What the
        // function put into the nets it reached comes after them all.
        let mut refused: Vec<RefusedAlong> = Vec::new();
        for (at, (target, output)) in produced.into_iter().enumerate() {
            match self.check_output(firing, &mut passed, (at, target), output) {
                Ok((arc, checked)) => {
                    out_arcs.push(arc);
                    resolved.push(checked);
                }
                Err(refusal) => refused.push(*refusal),
            }
        }
        // A tuple or a struct of outputs gives its tokens arc by arc
        // already; a routed `Vec` may not, and a stable sort puts them so.
        // Everything after follows the order then settled: the checks of
        // each token, the order tokens enter their places and are given ids,
        // and the `Landed`.
        if !placed && !out_arcs.is_sorted() {
            let mut by_arc: Vec<_> = out_arcs.into_iter().zip(resolved).collect();
            by_arc.sort_by_key(|&(arc, _)| arc);
            (out_arcs, resolved) = by_arc.into_iter().unzip();
        }
        let mut moves = Vec::new();
        let sound: Vec<bool> = (writes.iter())
            .map(|write| {
                let Act::Move(ticket) = write.act else {
                    return true;
                };
                let checked = self.check_ticket(firing, &mut passed, ticket);
                checked
                    .map_err(|refused| moves.push(ResultRefusal::PassOn(refused)))
                    .is_ok()
            })
            .collect();
        moves.dedup();
        self.check_arcs(firing, &out_arcs, &resolved, &mut refused);
        let reaches = self.check_reaches(firing, writes, &sound).into_iter();
        moves.extend(reaches.map(ResultRefusal::Reach));
        let slot = &self.transitions[firing.transition.0 as usize];
        let of_amounts = |faults| AmountsRefused {
            transition: TransitionId::of(self.family(), firing.transition.0 as usize),
            name: slot.name.clone(),
            faults,
            also: Vec::new(),
        };
        if refused.is_empty() && moves.is_empty() && !amounts.is_empty() {
            // One error of them all, which says its transition once.
            let faults = amounts.into_iter().map(|(_, fault)| fault).collect();
            return Err((Box::new(of_amounts(faults)) as BoxedError).into());
        }
        // Each arc by its position among them all, those of tokens numbered apart
        // where some leave their amounts to the function.
        let positions = slot.amounts.as_deref().map(|amounts| &amounts.positions);
        for arc in refused.iter_mut().filter_map(|(arc, _)| arc.as_mut()) {
            let mut positions = positions.into_iter().flatten();
            let at = positions.position(|each| *each == Position::Tokens(*arc));
            *arc = at.unwrap_or(*arc);
        }
        refused.extend(amounts.into_iter().map(|(at, fault)| {
            let refusal = ResultRefusal::Amount(of_amounts(vec![fault]));
            (Some(at), refusal)
        }));
        refused.sort_by_key(|&(arc, _)| arc);
        refused.dedup_by(|(arc, _), (before, _)| arc.is_some() && arc == before);
        let along = refused.into_iter().map(|(_, refusal)| refusal);
        if let Some(refused) = ResultRefusal::told(along.chain(moves).collect()) {
            return Err(refused.into());
        }
        // A transition function's removals meet the minimum here alone, on
        // the whole of its writes into each place, before anything lands.
        if limited {
            self.check_written_minimum(&firing.consumed, writes)
                .map_err(|(error, net)| Unprepared {
                    error,
                    nets: Some(RefusedNets { net, around: None }),
                })?;
        }

        let mut swapped = Vec::new();
        if let Err(error) = self.swap_nets(firing, &mut resolved, &mut swapped) {
            self.swap_back(firing, &mut resolved, &swapped);
            return Err(error.into());
        }
        // Every output's keys are read for its place, once: a number with a
        // fraction that is not finite, or a key function that panics, fails
        // the firing, and the values read are the ones the token is indexed
        // by when it lands. A token that carries nets the transition
        // function wrote into is read again once they are written. The keys
        // of what the function put were read as it was put.
        match self.read_landing_keys(firing, &resolved, writes) {
            Ok(out_keys) => Ok(Prepared {
                resolved,
                out_arcs,
                swapped,
                out_keys,
                given,
            }),
            Err(error) => {
                self.swap_back(firing, &mut resolved, &swapped);
                Err(error.into())
            }
        }
    }

    /// What landing `produced`, the result of a transition function whose
    /// write was refused, with the writes it made, would have failed with,
    /// nothing written: what it fails with alone, to be told after the
    /// refusal ([`FiringFailed::later`]). Its writes are checked as a
    /// landing checks them before it tries again, and then its result as
    /// [`prepare`](Net::prepare) does, every net swapped back.
    fn would_fail(
        &mut self,
        firing: &Landing,
        produced: crate::erased::Produced,
        writes: &[Write],
        limited: bool,
    ) -> Option<(BoxedError, FailureKind, Option<RefusedNets>)> {
        if limited && let Err(error) = self.check_written_room(&firing.consumed, writes) {
            return Some((error, FailureKind::TransitionFunction, None));
        }
        match self.prepare(firing, produced, writes, limited) {
            Ok(mut prepared) => {
                self.swap_back(firing, &mut prepared.resolved, &prepared.swapped);
                None
            }
            Err(Unprepared { error, nets }) => Some((error, FailureKind::Unplaced, nets)),
        }
    }

    /// Cancels every firing reserved in the nets of each token that an
    /// input arc of `transition` that
    /// [cancels what is reserved](crate::TakeArc::cancels_reserved) took, at
    /// any depth ([`cancel_reserved_deep`](Net::cancel_reserved_deep)): the
    /// arcs in declaration order, each arc's tokens in the order taken, a
    /// token's nets in order. Each net is lent the way down from where its
    /// token was taken from, so that observers around hear it there, and
    /// what it tells is lifted into this net under that place and the
    /// token's id there. A net whose kept summary counts nothing reserved is
    /// not looked into. Gives, per token taken, whether its nets changed,
    /// and the first panic of an observer, kept until the landing is whole.
    fn cancel_reserved_taken(
        &mut self,
        transition: TransitionId,
        (consumed, arcs): (&[(PlaceId, TokenId)], &[usize]),
        kept: &mut [Option<Taken>],
        resolved: &mut [(PlaceId, Checked)],
    ) -> (Vec<bool>, Option<Panic>) {
        let mut changed = vec![false; consumed.len()];
        let mut first = None;
        let cancels = &self.transitions[transition.0 as usize].cancels_reserved;
        let taken: Vec<usize> = (0..cancels.len())
            .filter(|&arc| cancels[arc])
            .flat_map(|arc| (0..consumed.len()).filter(move |&at| arcs[at] == arc))
            .collect();
        for carrier in taken {
            let (from, token) = consumed[carrier];
            let nested = self.nested_at(from);
            let window = self.places[from.0 as usize].meta.window;
            let mut lifted = Vec::new();
            let value = carrier_value(resolved, kept, carrier);
            for (name, inner) in (nested.nets_mut)(Arc::get_mut(value).expect(UNSHARED)) {
                if inner.summary().waiting() == 0 {
                    continue;
                }
                let step = |place| PathStep::Token {
                    place,
                    token,
                    net: name.to_owned(),
                };
                let mut lent = self.observation.lend(|| step(from));
                if let Some(window) = window
                    && let Some(subnet) = self.places[window.subnet.0 as usize].subnet.as_deref()
                {
                    subnet
                        .net()
                        .observation
                        .lend_also(&mut lent, || step(window.port));
                }
                inner.set_lent(lent);
                let (kept, panicked) =
                    inner.joined(|net| net.keeping_panics(Net::cancel_reserved_deep));
                inner.set_lent(None);
                first = first.or(kept).or(panicked);
                lifted.push((name.to_owned(), inner.id(), inner.take_lifted()));
            }
            self.record_through(window, token, &lifted);
            for (name, nested_id, lifted) in lifted {
                changed[carrier] |= lifted.changed();
                let level = Level::of_token(from, token, name, nested_id);
                let ((), panicked) = self.keeping_panics(|net| net.lift_in(lifted, &level));
                first = first.or(panicked);
            }
        }
        (changed, first)
    }

    /// One output of a firing, the one at `at`, resolved and checked, nothing written: the
    /// output arc it goes by, its place, and the token, new, or the
    /// position of one the firing took, passed on or carried on. An error
    /// is what the firing fails with, and the arc, `None` where it goes along no
    /// output arc.
    fn check_output(
        &self,
        firing: &Landing,
        passed: &mut [bool],
        (at, target): (usize, OutputTarget),
        output: ErasedOutput,
    ) -> Result<(usize, (PlaceId, Checked)), Box<RefusedAlong>> {
        let transition = firing.transition;
        let outputs = &self.transitions[transition.0 as usize].outputs;
        // The arc it goes along, where that is one of the transition's.
        let own = match &target {
            OutputTarget::Index(index) => Some(*index),
            OutputTarget::Arc(arc) => self.arc_at(transition, arc),
        };
        let pass_on = |refused| Box::new((own, ResultRefusal::PassOn(refused)));
        let checked = match output {
            ErasedOutput::New(value) => Checked::New(value),
            ErasedOutput::PassedOn(ticket, carried_on) => {
                self.check_ticket(firing, passed, ticket).map_err(pass_on)?;
                match carried_on {
                    None => Checked::PassedOn(ticket.token),
                    // Only a loan of a token that carries nets is carried
                    // on, which `carry_on` makes sure of in the transition
                    // function.
                    Some(_) if !firing.carried[ticket.token] => {
                        return Err(pass_on(
                            self.refused(transition, PassOnFault::NotThisFiring),
                        ));
                    }
                    Some(value) => Checked::CarriedOn(ticket.token, value),
                }
            }
        };
        let value = match &checked {
            Checked::New(value) | Checked::CarriedOn(_, value) => value,
            Checked::PassedOn(at) => {
                let (from, token) = firing.consumed[*at];
                &self.kept(from, token).value
            }
        };
        let (arc, place) = match target {
            OutputTarget::Index(index) => {
                debug_assert!(
                    index < outputs.len(),
                    "output index {index} is past the outputs of transition {transition:?}"
                );
                (index, outputs[index])
            }
            OutputTarget::Arc(arc) => {
                let arc = self
                    .placed_arc(transition, (at, &arc), value)
                    .map_err(|refused| Box::new((own, ResultRefusal::Placement(*refused))))?;
                (arc, outputs[arc])
            }
        };
        if let Checked::New(value) = &checked
            && holds_stand_in(slot_of(&self.places, place), &**value)
        {
            return Err(pass_on(self.refused(transition, PassOnFault::StandIn)));
        }
        Ok((arc, (place, checked)))
    }

    /// Checks what a firing's result put along each output arc against
    /// what the arc declares: a token passed on only along an arc that
    /// passes on the input arc that took it, and only such tokens there; and
    /// as many tokens along each arc as it allows, a count that names an
    /// input arc read as the number that arc took in this firing. A token
    /// carried on is a new token. Each reason is added to `refused` with its arc,
    /// that of a token before that of the number, which may follow from it.
    fn check_arcs(
        &self,
        firing: &Landing,
        out_arcs: &[usize],
        resolved: &[(PlaceId, Checked)],
        refused: &mut Vec<RefusedAlong>,
    ) {
        let slot = &self.transitions[firing.transition.0 as usize];
        let mut refuse = |arc: usize, why: OutputFault| {
            let refusal = OutputRefused {
                transition: firing.transition,
                name: slot.name.clone(),
                arc: slot.output_names[arc].clone(),
                why,
                also: Vec::new(),
            };
            refused.push((Some(arc), ResultRefusal::Output(refusal)));
        };
        let input = |at: usize| slot.input_names[at].clone();
        for (&arc, (_, checked)) in out_arcs.iter().zip(resolved) {
            match (checked, slot.output_rules[arc].passes_on) {
                (Checked::PassedOn(at), None) => {
                    refuse(
                        arc,
                        OutputFault::Undeclared {
                            from: input(firing.arcs[*at]),
                        },
                    );
                }
                (Checked::PassedOn(at), Some(passes_on)) if firing.arcs[*at] != passes_on => {
                    refuse(
                        arc,
                        OutputFault::FromAnotherArc {
                            passes_on: input(passes_on),
                            from: input(firing.arcs[*at]),
                        },
                    );
                }
                (Checked::New(_) | Checked::CarriedOn(..), Some(passes_on)) => {
                    refuse(
                        arc,
                        OutputFault::New {
                            passes_on: input(passes_on),
                        },
                    );
                }
                _ => {}
            }
        }
        let mut produced = vec![0u32; slot.outputs.len()];
        for &arc in out_arcs {
            produced[arc] += 1;
        }
        let took = |at: usize| firing.arcs.iter().filter(|&&arc| arc == at).count() as u32;
        // A batch firing carries each fixed number once for each time, and
        // as many as an arc took in the whole firing.
        let times = firing.times.unwrap_or(1);
        let amount = |amount: Amount| match amount {
            Amount::Number(number) => crate::limits::of_times(number, times),
            Amount::Took(arc) => took(arc),
        };
        for (arc, (rule, &produced)) in slot.output_rules.iter().zip(&produced).enumerate() {
            let least = amount(rule.at_least);
            let most = rule.at_most.map(amount);
            if produced >= least && most.is_none_or(|most| produced <= most) {
                continue;
            }
            let named = match (rule.at_least, rule.at_most) {
                (Amount::Took(at), _) | (_, Some(Amount::Took(at))) => Some(took(at)),
                _ => None,
            };
            refuse(
                arc,
                OutputFault::Count {
                    count: slot.output_counts[arc].clone(),
                    passes_on: slot.passes_on[arc].clone(),
                    took: named,
                    produced,
                    times: firing.times,
                },
            );
        }
    }

    /// What is wrong with what the transition function put into the nets of the
    /// tokens it took, where it does not keep to the reaches of the arcs that took
    /// them: of each place reached, in each net, the first reason, the tokens put
    /// there before the numbers, and nothing of one a write that is not `sound`
    /// goes to. So a token the firing took moved into a place whose reach does
    /// not pass on that token's arc, or a new token put where it passes on;
    /// or, in a net a token taken carries that has a place of its arc's
    /// reach, a number put there that the entry does not allow, none
    /// included, or a number removed there below the least the entry
    /// states, or other than its exact number; read
    /// before the nets are swapped, in the tokens taken.
    fn check_reaches(
        &self,
        firing: &Landing,
        writes: &[Write],
        sound: &[bool],
    ) -> Vec<ReachRefused> {
        let slot = &self.transitions[firing.transition.0 as usize];
        let refused = |arc: usize, place: &str, why: OutputFault| ReachRefused {
            transition: firing.transition,
            name: slot.name.clone(),
            arc: slot.input_names[arc].clone(),
            place: place.to_owned(),
            why,
            also: Vec::new(),
        };
        let mut found = Vec::new();
        // Each place of a net taken of which a reason is told.
        let mut judged = std::collections::HashSet::new();
        for (write, _) in writes.iter().zip(sound).filter(|(_, sound)| !**sound) {
            judged.insert((write.at, write.place));
        }
        let input = |at: usize| slot.input_names[at].clone();
        let entry = |arc: usize, name: &str| {
            let at = slot.reaches[arc]
                .iter()
                .position(|reach| reach.place == name)?;
            Some((&slot.reaches[arc][at], slot.reach_rules[arc][at]))
        };
        // Whose tokens each put is.
        for write in writes {
            let arc = firing.arcs[write.at.0];
            let net = self.landing_net(&firing.consumed, &[], write.at);
            let name = &net.places[write.place.0 as usize].meta.name;
            let Some((_, rule)) = entry(arc, name) else {
                continue;
            };
            let why = match (&write.act, rule.passes_on) {
                (Act::Move(ticket), None) => OutputFault::Undeclared {
                    from: input(firing.arcs[ticket.token]),
                },
                (Act::Move(ticket), Some(passes_on)) if firing.arcs[ticket.token] != passes_on => {
                    OutputFault::FromAnotherArc {
                        passes_on: input(passes_on),
                        from: input(firing.arcs[ticket.token]),
                    }
                }
                (Act::Put(_), Some(passes_on)) => OutputFault::New {
                    passes_on: input(passes_on),
                },
                _ => continue,
            };
            if judged.insert((write.at, write.place)) {
                found.push(refused(arc, name, why));
            }
        }
        // How many, in each net a token taken carries that has the place.
        let took = |at: usize| firing.arcs.iter().filter(|&&arc| arc == at).count() as u32;
        for (carrier, &arc) in firing.arcs.iter().enumerate() {
            let counted =
                |rule: &OutputRule| rule.at_least != Amount::Number(0) || rule.at_most.is_some();
            let removes = |reach: &crate::Reach| reach.removes_least() > 0;
            if !firing.carried[carrier]
                || !(slot.reach_rules[arc].iter().any(counted)
                    || slot.reaches[arc].iter().any(removes))
            {
                continue;
            }
            let (place, token) = firing.consumed[carrier];
            let nested = self.nested_at(place);
            let value = &self.kept(place, token).value;
            for (index, (_, net)) in (nested.nets)(&**value).into_iter().enumerate() {
                for (reach, rule) in slot.reaches[arc].iter().zip(slot.reach_rules[arc].iter()) {
                    if !counted(rule) && !removes(reach) {
                        continue;
                    }
                    let Some(at) = net.place_named(&reach.place) else {
                        continue;
                    };
                    if judged.contains(&((carrier, index), at)) {
                        continue;
                    }
                    // What it removed: a removal beyond the most was refused
                    // as it was made, so the least is what is left to judge.
                    if let Some(removal) = reach.removes {
                        let removed = writes
                            .iter()
                            .filter(|write| {
                                write.at == (carrier, index)
                                    && write.place == at
                                    && matches!(write.act, Act::Remove(_))
                            })
                            .count() as u32;
                        let (least, most) = removal.allows();
                        if removed < least || most.is_some_and(|most| removed > most) {
                            let why = OutputFault::Removed {
                                removes: removal,
                                removed,
                            };
                            found.push(refused(arc, &reach.place, why));
                            continue;
                        }
                    }
                    if !counted(rule) {
                        continue;
                    }
                    let put = writes
                        .iter()
                        .filter(|write| {
                            write.at == (carrier, index)
                                && write.place == at
                                && !matches!(write.act, Act::Remove(_))
                        })
                        .count() as u32;
                    let least = rule.at_least.of(took);
                    let most = rule.at_most.map(|most| most.of(took));
                    if put >= least && most.is_none_or(|most| put <= most) {
                        continue;
                    }
                    let named = match (rule.at_least, rule.at_most) {
                        (Amount::Took(at), _) | (_, Some(Amount::Took(at))) => Some(took(at)),
                        _ => None,
                    };
                    let count = reach
                        .count
                        .clone()
                        .expect("a reach that counts declares a number");
                    let why = OutputFault::Count {
                        count,
                        passes_on: reach.passes_on.clone(),
                        took: named,
                        produced: put,
                        times: None,
                    };
                    found.push(refused(arc, &reach.place, why));
                }
            }
        }
        found
    }

    /// Checks a token passed on, or moved into a port: one this firing
    /// took, and once.
    fn check_ticket(
        &self,
        firing: &Landing,
        passed: &mut [bool],
        ticket: Ticket,
    ) -> Result<(), PassOnRefused> {
        if ticket.net != self.id
            || ticket.firing != firing.id
            || ticket.token >= firing.consumed.len()
        {
            return Err(self.refused(firing.transition, PassOnFault::NotThisFiring));
        }
        if std::mem::replace(&mut passed[ticket.token], true) {
            return Err(self.refused(firing.transition, PassOnFault::Twice));
        }
        Ok(())
    }

    /// A [`PassOnRefused`] of `transition`, for `why`.
    fn refused(&self, transition: TransitionId, why: PassOnFault) -> PassOnRefused {
        PassOnRefused {
            transition,
            name: self.transition_name(transition),
            why,
            also: Vec::new(),
        }
    }

    /// The token a firing in flight took from `place`, as the place keeps
    /// it.
    pub(super) fn kept(&self, place: PlaceId, token: TokenId) -> &Taken {
        let slot = slot_of(&self.places, place).expect(KEPT);
        let at = slot
            .taken
            .binary_search_by_key(&token, |taken| taken.token)
            .expect(KEPT);
        &slot.taken[at]
    }

    /// [`kept`](Net::kept), to change.
    fn kept_mut(&mut self, place: PlaceId, token: TokenId) -> &mut Taken {
        let (holder, at) = self.holder_mut(place);
        let slot = &mut holder.places[at.0 as usize];
        let at = slot
            .taken
            .binary_search_by_key(&token, |taken| taken.token)
            .expect(KEPT);
        &mut slot.taken[at]
    }

    /// The vtable of the nested place a token that carries nets was taken
    /// from.
    fn nested_at(&self, place: PlaceId) -> NestedVtable {
        slot_of(&self.places, place)
            .and_then(|slot| slot.meta.nested)
            .expect("a token that carries nets was taken from a nested place")
    }

    /// Puts the real nets of each token carried on into the new token, in
    /// place of its stand-ins, and the stand-ins into the token taken,
    /// noting each in `swapped`. The new token must list as many nets as
    /// the old, under the same names, each a stand-in; a `nets` or
    /// `nets_mut` that panics fails the firing.
    fn swap_nets(
        &mut self,
        firing: &Landing,
        resolved: &mut [(PlaceId, Checked)],
        swapped: &mut Vec<usize>,
    ) -> Result<(), BoxedError> {
        for (index, (_, checked)) in resolved.iter_mut().enumerate() {
            let Checked::CarriedOn(at, value) = checked else {
                continue;
            };
            let (from, token) = firing.consumed[*at];
            let nested = self.nested_at(from);
            let old = &self.kept(from, token).value;
            let fault = catch_unwind(AssertUnwindSafe(|| {
                let old = (nested.nets)(&**old);
                let new = (nested.nets)(&**value);
                if old.len() != new.len() || old.iter().zip(&new).any(|(a, b)| a.0 != b.0) {
                    Some(PassOnFault::NetsDiffer)
                } else if new.iter().any(|(_, net)| !net.is_stand_in()) {
                    Some(PassOnFault::RealNet)
                } else {
                    None
                }
            }))
            .map_err(|payload| Box::new(Panicked::from_payload(payload)) as BoxedError)?;
            if let Some(why) = fault {
                return Err(self.refused(firing.transition, why).into());
            }
            let old = self.kept_mut(from, token);
            swap(nested, &mut old.value, value)?;
            swapped.push(index);
        }
        Ok(())
    }

    /// Undoes [`swap_nets`](Net::swap_nets) for the tokens in `swapped`.
    ///
    /// # Panics
    ///
    /// If a `nets_mut` that answered once panics now: the caller's panic.
    fn swap_back(
        &mut self,
        firing: &Landing,
        resolved: &mut [(PlaceId, Checked)],
        swapped: &[usize],
    ) {
        for &index in swapped {
            let Checked::CarriedOn(at, value) = &mut resolved[index].1 else {
                unreachable!("only a token carried on is swapped");
            };
            let (from, token) = firing.consumed[*at];
            let nested = self.nested_at(from);
            let old = self.kept_mut(from, token);
            if let Err(panicked) = swap(nested, &mut old.value, value) {
                panic!("{panicked}");
            }
        }
    }

    /// The transition function's writes into the nets it reaches into a
    /// place with a limit, by net and place in the order of the first write
    /// to each: how many go in, and how many leave. Read before the nets
    /// are swapped, in the tokens taken.
    fn written_tally(
        &self,
        consumed: &[(PlaceId, TokenId)],
        writes: &[Write],
    ) -> Vec<((usize, usize), PlaceId, usize, usize)> {
        let mut tally: Vec<((usize, usize), PlaceId, usize, usize)> = Vec::new();
        for write in writes {
            let net = self.landing_net(consumed, &[], write.at);
            if !slot_of(&net.places, write.place)
                .is_some_and(|slot| slot.meta.capacity.is_some() || slot.meta.minimum > 0)
            {
                continue;
            }
            let (adding, leaving) = match write.act {
                Act::Remove(_) => (0, 1),
                Act::Put(_) | Act::Move(_) => (1, 0),
            };
            match tally
                .iter_mut()
                .find(|(at, place, ..)| *at == write.at && *place == write.place)
            {
                Some((_, _, added, removed)) => {
                    *added += adding;
                    *removed += leaving;
                }
                None => tally.push((write.at, write.place, adding, leaving)),
            }
        }
        tally
    }

    /// Refuses the transition function's writes into the nets it reaches,
    /// should they, landing together, take a place with a capacity over it,
    /// as each write was asked as it was made
    /// ([`CarriedNet::put`](crate::CarriedNet::put)).
    fn check_written_room(
        &self,
        consumed: &[(PlaceId, TokenId)],
        writes: &[Write],
    ) -> Result<(), BoxedError> {
        for (at, place, added, removed) in self.written_tally(consumed, writes) {
            let net = self.landing_net(consumed, &[], at);
            net.check_room(place, added, removed)?;
        }
        Ok(())
    }

    /// Refuses the transition function's writes into the nets it reaches,
    /// should they, judged on the whole for each place, leave it with fewer
    /// tokens present than before and fewer than its minimum: a
    /// [`NetError::BelowMinimum`] naming the net, for the first such place
    /// in the order of the function's first write to each. Tokens out with
    /// a firing reserved or in flight are not present, and neither are
    /// those a cancel of what is reserved would put back, since this comes
    /// before it.
    fn check_written_minimum(
        &self,
        consumed: &[(PlaceId, TokenId)],
        writes: &[Write],
    ) -> Result<(), (BoxedError, NetId)> {
        for (at, place, added, removed) in self.written_tally(consumed, writes) {
            if removed <= added {
                continue;
            }
            let net = self.landing_net(consumed, &[], at);
            if let Err(NetError::BelowMinimum {
                place,
                name,
                minimum,
                present,
                left,
                ..
            }) = net.check_minimum(place, removed, added)
            {
                let refused = NetError::BelowMinimum {
                    place,
                    name,
                    minimum,
                    present,
                    left,
                    landing: Some(net.display_name()),
                    also: Box::default(),
                };
                return Err((Box::new(refused), net.id()));
            }
        }
        Ok(())
    }

    /// The net `at` names, as the landing finds it once the nets are
    /// swapped: in the token that carries it on, or in the token taken.
    fn landing_net<'n>(
        &'n self,
        consumed: &[(PlaceId, TokenId)],
        resolved: &'n [(PlaceId, Checked)],
        (carrier, net): (usize, usize),
    ) -> &'n Net {
        let (place, token) = consumed[carrier];
        let nested = self.nested_at(place);
        let value = resolved
            .iter()
            .find_map(|(_, checked)| match checked {
                Checked::CarriedOn(at, value) if *at == carrier => Some(value),
                _ => None,
            })
            .unwrap_or_else(|| &self.kept(place, token).value);
        (nested.nets)(&**value)
            .into_iter()
            .nth(net)
            .expect(NET_AT)
            .1
    }

    /// The key values of every output, each refused when it carries a net
    /// from another clock with a firing reserved or in flight
    /// ([`admit_nets`](Net::admit_nets)). A write was asked both as it was
    /// made ([`CarriedNet::put`](crate::CarriedNet::put)); what it puts must
    /// hold no stand-in.
    fn read_landing_keys(
        &self,
        firing: &Landing,
        resolved: &[(PlaceId, Checked)],
        writes: &[Write],
    ) -> Result<Vec<Option<KeyValues>>, BoxedError> {
        let boxed = |refused: Box<KeyRefused>| refused as BoxedError;
        let mut out = Vec::with_capacity(resolved.len());
        for (place, checked) in resolved {
            let (value, kept) = match checked {
                Checked::New(value) | Checked::CarriedOn(_, value) => (value, None),
                Checked::PassedOn(at) => {
                    let (from, token) = firing.consumed[*at];
                    let taken = self.kept(from, token);
                    // Passed on back to its place, it keeps the keys it was
                    // taken with: nothing changed it since. One that rested
                    // without keys, or whose keys are still to be worked
                    // out, has them worked out as it lands.
                    let kept = taken.keys.worked_out().filter(|_| from == *place);
                    (&taken.value, kept)
                }
            };
            // A net from another clock with a firing reserved or in flight
            // comes under none (`admit_nets`).
            self.admit_nets(*place, value)
                .map_err(|refused| Box::new(refused) as BoxedError)?;
            out.push(match kept {
                Some(keys) => {
                    let meta = &self.places[place.0 as usize].meta;
                    if let Some(refused) = refused_key(self.id, *place, meta, Some(keys)) {
                        return Err(boxed(Box::new(refused)));
                    }
                    Some(keys.clone())
                }
                None => self.read_keys(*place, &**value).map_err(boxed)?,
            });
        }
        for write in writes {
            let net = self.landing_net(&firing.consumed, resolved, write.at);
            match &write.act {
                Act::Remove(_) | Act::Move(_) => {}
                Act::Put(value) => {
                    if holds_stand_in(slot_of(&net.places, write.place), &**value) {
                        return Err(self.refused(firing.transition, PassOnFault::StandIn).into());
                    }
                }
            }
        }
        Ok(out)
    }

    /// Applies what the transition function wrote into the nets it reaches,
    /// each net's writes in the order it made them, those into a token
    /// moved into a port before it moves, with the keys worked out as each
    /// token was put or moved, worked out again for a token moved whose
    /// own nets were written, or `cancelled` says changed. Gives, per token
    /// taken, whether its nets were written, and the first panic of an
    /// observer told of a write, kept to go on once the firing has landed.
    ///
    /// A net written here is lent, if this one is observed, a deferral:
    /// its events wait to be told until the token that carries it has its
    /// place, which the way down to it names, and are told as they are
    /// lifted there.
    fn apply_writes(
        &mut self,
        firing: FiringId,
        (consumed, cancelled): (&[(PlaceId, TokenId)], &[bool]),
        kept: &mut [Option<Taken>],
        resolved: &mut [(PlaceId, Checked)],
        writes: Vec<Write>,
    ) -> (Vec<bool>, Option<Panic>) {
        let mut written = vec![false; consumed.len()];
        let mut panicked = None;
        if writes.is_empty() {
            return (written, panicked);
        }
        let mut by_carrier: Vec<Vec<Write>> = (0..consumed.len()).map(|_| Vec::new()).collect();
        for write in writes {
            written[write.at.0] = true;
            by_carrier[write.at.0].push(write);
        }
        // A token moved into a port has its own writes applied first: the
        // moves of one transition function make a forest, since each loan
        // is spent once.
        let mut order = Vec::with_capacity(consumed.len());
        let mut seen = vec![false; consumed.len()];
        for carrier in 0..consumed.len() {
            visit(carrier, &by_carrier, &mut seen, &mut order);
        }
        // Whose nets this landing changes, each moved token's own writes
        // applied before it moves.
        let changed: Vec<bool> = written
            .iter()
            .zip(cancelled)
            .map(|(written, cancelled)| *written || *cancelled)
            .collect();
        for carrier in order {
            let nested = self.nested_at(consumed[carrier].0);
            // The writes into each net are one change of it, noted once
            // they are all made: the nets written, by position.
            let mut written_nets: Vec<usize> = Vec::new();
            for write in std::mem::take(&mut by_carrier[carrier]) {
                let keys = write.keys;
                let moved = match write.act {
                    Act::Move(ticket) => Some((
                        kept[ticket.token]
                            .take()
                            .expect("a token is moved once, as checked")
                            .value,
                        changed[ticket.token],
                    )),
                    _ => None,
                };
                let holder = carrier_value(resolved, kept, carrier);
                let mut nets = (nested.nets_mut)(Arc::get_mut(holder).expect(UNSHARED));
                let net = &mut *nets.get_mut(write.at.1).expect(NET_AT).1;
                if !written_nets.contains(&write.at.1) {
                    net.begin_change();
                    written_nets.push(write.at.1);
                }
                net.set_lent(self.observation.lend_deferred());
                let ((), kept_panic) = net.keeping_panics(|net| match (write.act, moved) {
                    (Act::Put(value), _) => {
                        net.push_read(write.place, value, (keys, false), firing);
                    }
                    (Act::Remove(token), _) => {
                        net.remove_reached(write.place, token, firing).expect(
                            "a token a function removes is in its net, held still, and no firing \
                             reads it, as checked when the function removed it",
                        )
                    }
                    (Act::Move(_), Some((value, changed))) => {
                        // Worked out again where its own nets changed just
                        // now.
                        net.push_read(write.place, value, (keys, changed), firing);
                    }
                    (Act::Move(_), None) => unreachable!("a move has its token"),
                });
                net.set_lent(None);
                if let Some(panic) = kept_panic {
                    panicked.get_or_insert(panic);
                }
            }
            for at in written_nets {
                let holder = carrier_value(resolved, kept, carrier);
                let mut nets = (nested.nets_mut)(Arc::get_mut(holder).expect(UNSHARED));
                nets.get_mut(at).expect(NET_AT).1.end_change();
            }
        }
        (written, panicked)
    }

    /// The token a firing took from `place`, out of the keeping of the net
    /// that holds the place's tokens: this net, or for a window its subnet.
    /// Where the place holds nets, that net forgets its summary, which
    /// counted the nets the token carries while the firing held it: the
    /// token goes back, elsewhere, or nowhere.
    fn release_taken(&mut self, place: PlaceId, token: TokenId) -> Taken {
        let (holder, at) = self.holder_mut(place);
        let slot = &mut holder.places[at.0 as usize];
        let taken = slot.release_taken(token);
        if slot.meta.nested.is_some() {
            holder.kept.forget_summary();
        }
        // It is out no more, which a completion criterion of a subnet on its port
        // counts, and nothing else tells the subnet.
        holder.kept.forget_completion();
        if let Some(refused) = taken.keys.untold_failure() {
            self.key_failed_in_hold(place, token, refused);
        }
        taken
    }

    /// A token back in the place it was taken from, where it stood among
    /// the tokens there, by when it arrived, with its id and its keys: a
    /// failed firing's, or one passed on back.
    fn settle(&mut self, place: PlaceId, taken: Taken) {
        let (holder, at) = self.holder_mut(place);
        let slot = &mut holder.places[at.0 as usize];
        holder
            .index
            .enter_values(&slot.meta, at, taken.arrival, taken.keys.indexed());
        let (token, due) = (taken.token, taken.keys.is_stale());
        slot.put_back(taken);
        if due {
            self.keys_still_due(place, token);
        }
        self.touch(place);
    }

    /// The token that a firing which failed took from `place`, back there.
    pub(crate) fn put_back_taken(&mut self, place: PlaceId, token: TokenId) {
        let taken = self.release_taken(place, token);
        self.settle(place, taken);
    }

    /// A failed firing accounted for: every token it took back in its
    /// place, where it was among the others, with its id; and the
    /// [`Failed`](Event::Failed), of its kind.
    fn fail(
        &mut self,
        firing: Landing,
        failure: Failure,
        refused_nets: Option<RefusedNets>,
    ) -> FiringFailed {
        self.fail_so(firing, failure, HeldBy::Nothing, refused_nets)
    }

    /// [`fail`](Net::fail), saying what still holds the tokens it held: its
    /// function, abandoned and not yet returned, or its transition
    /// function's thread.
    fn fail_so(
        &mut self,
        firing: Landing,
        failure: Failure,
        held_by: HeldBy,
        refused_nets: Option<RefusedNets>,
    ) -> FiringFailed {
        let Landing {
            transition,
            id,
            consumed,
            arcs,
            moves,
            end,
            met,
            ..
        } = firing;
        let Failure {
            error,
            kind,
            later,
            later_nets,
        } = failure;
        let mut failed = FiringFailed {
            firing: id,
            transition,
            name: self.transitions[transition.0 as usize].name.as_str().into(),
            kind,
            error,
            later,
            path: Vec::new(),
            nested_ids: Vec::new(),
            names: None,
            switched_off: false,
        };
        self.marks_switch(transition, &mut failed);
        // Ended before it is told, for an observer to read there.
        end.ended(Outcome::Failed(failed.clone()));
        self.put_back_failed(
            transition,
            (id, moves.as_ref()),
            (consumed, arcs),
            (kind, held_by),
            &failed,
            || {
                Said::of_failure(
                    (&*failed.error, refused_nets),
                    failed.later.as_deref().map(|later| (later, later_nets)),
                    &met,
                )
                .map(Box::new)
            },
        );
        self.tell_listeners(&failed);
        self.switch_off_for(transition, &failed);
        failed
    }

    /// The end of a failed firing, the one of transition `transition` with
    /// id `id`, which did as `moves` has it at quantitative places, written once: every token it took, `consumed` in arc order
    /// beside the arcs that took them, back in its place, where it was among
    /// the others, with its id; the [`Failed`](Event::Failed), of `kind`,
    /// saying what `failed` failed with; and the transition's failed count
    /// up by one.
    pub(super) fn put_back_failed(
        &mut self,
        transition: TransitionId,
        (id, moves): (FiringId, Option<&crate::amount_arcs::Moves>),
        (consumed, arcs): (Vec<(PlaceId, TokenId)>, Vec<usize>),
        (kind, held_by): (FailureKind, HeldBy),
        failed: &FiringFailed,
        said: impl FnOnce() -> Option<Box<Said>>,
    ) {
        // The tokens go back first, held still by an abandoned function not
        // yet returned or a thread not done with the firing, and the failure
        // is counted, so that the net is whole when an observer reads it at
        // the `Failed`.
        for &(place, token) in &consumed {
            self.put_back_or_wait(place, token);
        }
        // What it took of an amount is free at once, whoever still holds its
        // tokens: a function is handed numbers, which are copies.
        self.let_go_amounts(transition, (id, moves), None);
        self.keep_put_back(id, held_by, &consumed);
        // The function of its last try, where it ended between tries, runs on too.
        let mut listed = self.abandoned.iter();
        let abandoned = held_by == HeldBy::Function
            || listed.any(|each| (each.net, each.firing) == (self.id, id));
        self.transitions[transition.0 as usize].counts.failed += 1;
        // The text and the list are made only for a net something observes.
        let told = TransitionId::of(self.family(), transition.0 as usize);
        let amounts = self.amounts_told(transition, moves, None);
        self.emit_said(|| {
            let event = Event::Failed {
                firing: id,
                transition: told,
                kind,
                error: failed.error_text(),
                put_back: put_back(consumed.into_iter(), arcs.into_iter()),
                abandoned,
                amounts,
            };
            (event, said())
        });
    }

    /// Checks the pair at `pair` of a [`Placement`](crate::Placement) against this
    /// transition, and answers with the output arc to send its token along.
    ///
    /// Three things are asked, in the order they can go wrong:
    ///
    /// - the handle was stamped with a net of this one's family, so that an
    ///   arc into a place of another net is caught rather than read as an
    ///   index into this one;
    /// - an output arc of this transition has the handle's name and goes
    ///   into its place, because the outputs are what a diagram draws and a
    ///   firing may not write outside them;
    /// - the token really is of that place's type. The typed API has already
    ///   guaranteed this ([`Placement::along`](crate::Placement::along)
    ///   takes an `OutputArcRef<T>` and a `T`), so it is a cheap defence,
    ///   and not a check the author is meant to rely on.
    fn placed_arc(
        &self,
        transition: TransitionId,
        (pair, arc): (usize, &ArcAddress),
        token: &ErasedToken,
    ) -> Result<usize, Box<PlacementError>> {
        let slot = &self.transitions[transition.0 as usize];
        let output_arcs = || {
            let amounts = slot.amount_arcs(crate::amount_arcs::AmountArcDoes::Put);
            let amounts = amounts.map(|arc| arc.name.clone());
            slot.output_names.iter().cloned().chain(amounts).collect()
        };
        if !self.takes.has(arc.net) {
            return Err(Box::new(PlacementError::ForeignArc {
                transition,
                transition_name: slot.name.clone(),
                arc: arc.name.to_string(),
                from: arc.net,
                pair,
                output_arcs: output_arcs(),
                also: Vec::new(),
            }));
        }
        let Some(at) = self.arc_at(transition, arc) else {
            return Err(Box::new(PlacementError::NotAnOutputArc {
                transition,
                transition_name: slot.name.clone(),
                arc: arc.name.to_string(),
                place: arc.place,
                name: self.place_name(arc.place),
                pair,
                output_arcs: output_arcs(),
                also: Vec::new(),
            }));
        };
        let meta = &self.places[arc.place.0 as usize].meta;
        // `(**token)` and not `token`: an `Arc<dyn Any + ..>` is itself `Any`,
        // so asking the pointer would answer with the pointer's own type.
        if (**token).type_id() != meta.type_id {
            return Err(Box::new(PlacementError::WrongType {
                transition,
                transition_name: slot.name.clone(),
                arc: arc.name.to_string(),
                place: arc.place,
                name: meta.name.clone(),
                expected: meta.type_name,
                also: Vec::new(),
            }));
        }
        Ok(at)
    }

    /// The output arc of `transition` that `arc` names, by its index, `None` for
    /// none.
    fn arc_at(&self, transition: TransitionId, arc: &ArcAddress) -> Option<usize> {
        let slot = &self.transitions[transition.0 as usize];
        let mut arcs = slot.output_names.iter().zip(&slot.outputs);
        let named = |(name, &place): (&String, &PlaceId)| **name == *arc.name && place == arc.place;
        arcs.position(named).filter(|_| self.takes.has(arc.net))
    }
}

/// The tokens `consumed` a failed firing puts back, beside the `arcs` that
/// took them, as its [`Failed`](Event::Failed) tells them.
pub(super) fn put_back(
    consumed: impl Iterator<Item = (PlaceId, TokenId)>,
    arcs: impl Iterator<Item = usize>,
) -> Vec<PlacedToken> {
    consumed
        .zip(arcs)
        .map(|((place, id), arc)| PlacedToken { arc, place, id })
        .collect()
}

/// Swaps the nets of `old`, a token taken, with those of `new`, the token
/// that carries them on, pair by pair: a `nets_mut` that panics, which it
/// does before anything moves, is the firing's failure.
fn swap(
    nested: NestedVtable,
    old: &mut ErasedToken,
    new: &mut ErasedToken,
) -> Result<(), BoxedError> {
    let old = Arc::get_mut(old).expect(UNSHARED);
    let new = Arc::get_mut(new).expect("a token a function built is its own");
    catch_unwind(AssertUnwindSafe(|| {
        let olds = (nested.nets_mut)(old);
        let news = (nested.nets_mut)(new);
        for ((_, old), (_, new)) in olds.into_iter().zip(news) {
            std::mem::swap(old, new);
        }
    }))
    .map_err(|payload| Box::new(Panicked::from_payload(payload)) as BoxedError)
}

/// Whether `value`, a token for `slot`, holds a stand-in: only a token of
/// a nested place can.
fn holds_stand_in(slot: Option<&PlaceSlot>, value: &dyn std::any::Any) -> bool {
    let Some(nested) = slot.and_then(|slot| slot.meta.nested) else {
        return false;
    };
    (nested.nets)(value)
        .iter()
        .any(|(_, net)| net.is_stand_in())
}

/// The token taken at `carrier` whose nets a landing writes into: the new
/// token that carries them on, if there is one, else the one taken.
fn carrier_value<'a>(
    resolved: &'a mut [(PlaceId, Checked)],
    kept: &'a mut [Option<Taken>],
    carrier: usize,
) -> &'a mut ErasedToken {
    resolved
        .iter_mut()
        .find_map(|(_, checked)| match checked {
            Checked::CarriedOn(at, value) if *at == carrier => Some(value),
            _ => None,
        })
        .unwrap_or_else(|| &mut kept[carrier].as_mut().expect(NET_AT).value)
}

/// Puts `carrier` in `order` after every token moved into its nets.
fn visit(carrier: usize, writes: &[Vec<Write>], seen: &mut [bool], order: &mut Vec<usize>) {
    if std::mem::replace(&mut seen[carrier], true) {
        return;
    }
    for write in &writes[carrier] {
        if let Act::Move(ticket) = write.act {
            visit(ticket.token, writes, seen, order);
        }
    }
    if !writes[carrier].is_empty() {
        order.push(carrier);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arc::TakeArc;
    use crate::ids::NetId;
    use crate::{Event, Lent, NetBuilder};

    /// [`NetError::NotInFlight`] is a guard the safe API cannot reach: a
    /// [`Completed`] is minted only by [`Net::launch`], which leaves its
    /// transition in flight, and [`Net::land`] consumes the one it is
    /// given, so there is never a second one to hand over. It is exercised
    /// from in here, where a `Completed` for a transition no longer in
    /// flight can be built by hand.
    #[test]
    fn landing_a_transition_that_is_not_in_flight_is_refused() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1]);
        let copy = b
            .transition(
                "Copy",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let mut net = b.build().expect("a one-transition net");
        net.record_events(true);

        let firing = net.launch_by_hand(copy).expect("enabled");
        net.land(firing.run()).expect("in flight");
        assert!(net.in_flight().is_empty(), "the firing has landed");

        let ghost = Completed {
            net: net.id(),
            transition: copy,
            id: FiringId::new(u64::MAX),
            taken: Vec::new(),
            reads: Vec::new(),
            outcome: Some(ErasedOutcome::Ok(Vec::new())),
            away: false,
            hold: None,
            watch: Arc::new(crate::firing::FunctionWatch::new(
                FiringId::new(u64::MAX),
                std::time::Duration::from_secs(1),
                net.clock.shared(),
            )),
            mark: Arc::new(crate::transition::FlightMark),
        };
        let refused = net
            .land(ghost)
            .expect_err("the firing has landed, so nothing is in flight");
        assert!(refused.completed().is_some(), "the ghost is handed back");
        let error = NetError::from(refused);
        assert!(
            matches!(error, NetError::NotInFlight { transition, .. } if transition == copy),
            "{error:?}",
        );
        assert_eq!(
            error.to_string(),
            format!("transition \"Copy\" ({copy:?}) is not in flight"),
            "the name is what a reader needs once the error has left the net",
        );

        assert_eq!(
            net.counts().landed,
            1,
            "the rejected firing changed nothing"
        );
        assert_eq!(net.count(out.id()), 1);
        let events: Vec<Event> = net.drain_events().collect();
        assert!(
            matches!(events[..], [Event::Launched { .. }, Event::Landed { .. }]),
            "the one firing that did happen, and nothing since: {events:?}"
        );
    }

    /// A `Completed` of a firing the net has ended as dropped, whose
    /// transition has a firing of its own in flight since, is not that
    /// firing: `land` refuses it and changes nothing, and the firing in
    /// flight lands as itself. The safe API cannot reach it either, since a
    /// `Completed` holds its firing's mark, so it is built here by hand.
    #[test]
    fn a_completed_of_a_firing_ended_as_dropped_is_refused() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1, 2]);
        let copy = b
            .transition(
                "Copy",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let mut net = b.build().expect("a one-transition net");

        let dropped = net.launch_by_hand(copy).expect("enabled");
        let dropped_id = dropped.id();
        drop(dropped);
        let firing = net
            .launch_by_hand(copy)
            .expect("the dropped one is ended first");
        assert_ne!(firing.id(), dropped_id);
        net.drain_events().for_each(drop);

        let ghost = Completed {
            net: net.id(),
            transition: copy,
            id: dropped_id,
            taken: Vec::new(),
            reads: Vec::new(),
            outcome: Some(ErasedOutcome::Ok(Vec::new())),
            away: false,
            hold: None,
            watch: Arc::new(crate::firing::FunctionWatch::new(
                dropped_id,
                std::time::Duration::from_secs(1),
                net.clock.shared(),
            )),
            mark: Arc::new(crate::transition::FlightMark),
        };
        let refused = net.land(ghost).expect_err("that firing has ended");
        assert!(refused.completed().is_some(), "the ghost is handed back");
        assert!(
            matches!(refused.error(), NetError::NotInFlight { transition, .. } if *transition == copy),
            "{refused:?}"
        );
        assert_eq!(net.in_flight(), [copy], "the firing in flight is as it was");
        assert_eq!(net.drain_events().count(), 0, "nothing logged");

        net.land(firing.run()).expect("lands as itself");
        assert_eq!(net.count(out.id()), 1);
        assert_eq!(
            net.count(inbox.id()),
            1,
            "the dropped firing's token is back"
        );
    }

    /// The [`PlacementError`] messages, taken straight from the check that
    /// produces them.
    ///
    /// [`WrongType`](PlacementError::WrongType) cannot be reached through
    /// the safe API at all ([`Placement::along`](crate::Placement::along)
    /// takes an `OutputArcRef<T>` and a `T`), so each is asked of
    /// `placed_arc` directly.
    #[test]
    fn a_refused_placement_names_the_transition_the_arc_and_the_place() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let uploads = b.place::<u32>("Uploads");
        let elsewhere = b.place::<u32>("Elsewhere");
        b.seed(inbox, [1]);
        let weigh = b
            .transition(
                "Weigh",
                (TakeArc::new(inbox).named("inbox"),),
                (uploads.named("uploads").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let net = b.build().expect("a one-transition net");
        let arc =
            |place: crate::PlaceRef<u32>, name: &str| place.named(name).arc_ref().address().clone();

        // The arc found is the output arc of that name into that place.
        assert_eq!(
            net.placed_arc(weigh, (0, &arc(uploads, "uploads")), &erased(1u32)),
            Ok(0)
        );

        // An arc into a place of this net that is no output arc of this
        // transition, by its place or by its name.
        for (place, name, place_name) in [
            (elsewhere, "uploads", "Elsewhere"),
            (uploads, "downloads", "Uploads"),
        ] {
            let error = net
                .placed_arc(weigh, (2, &arc(place, name)), &erased(1u32))
                .expect_err("no output arc of Weigh");
            assert_eq!(
                error.to_string(),
                format!(
                    "transition \"Weigh\" ({weigh:?}): pair 2 of its placement names {name:?} \
                     into place {place_name:?} ({:?}), which is not an output arc of the \
                     transition; its output arcs are \"uploads\"",
                    place.id(),
                ),
            );
        }

        // A handle stamped with another net, whose places this one cannot
        // name.
        let foreign = ArcAddress {
            net: NetId(u64::MAX),
            ..arc(uploads, "uploads")
        };
        let error = net
            .placed_arc(weigh, (3, &foreign), &erased(1u32))
            .expect_err("the stamp is checked before the index is used");
        assert_eq!(
            *error,
            PlacementError::ForeignArc {
                transition: weigh,
                transition_name: String::from("Weigh"),
                arc: String::from("uploads"),
                from: NetId(u64::MAX),
                pair: 3,
                output_arcs: vec![String::from("uploads")],
                also: Vec::new()
            }
        );
        assert_eq!(
            error.to_string(),
            format!(
                "transition \"Weigh\" ({weigh:?}): pair 3 of its placement names \"uploads\" into a \
                 place of another net, which is not an output arc of the transition; its output \
                 arcs are \"uploads\""
            ),
        );

        // An output arc of this transition, and a token its place cannot
        // hold.
        let error = net
            .placed_arc(
                weigh,
                (0, &arc(uploads, "uploads")),
                &erased(String::from("x")),
            )
            .expect_err("Uploads holds u32");
        assert_eq!(
            error.to_string(),
            format!(
                "transition \"Weigh\" ({weigh:?}) placed a token along output arc \
                 \"uploads\" into place \"Uploads\" ({:?}), which holds u32",
                uploads.id(),
            ),
        );
    }

    /// One token with its type forgotten, as a firing's outputs reach
    /// [`Net::placed_arc`].
    fn erased<T: Send + Sync + 'static>(token: T) -> ErasedToken {
        std::sync::Arc::new(token)
    }

    /// A token passed on twice in one result, which the safe API cannot
    /// write (a loan is passed on once, and a `PassOn` is not `Clone`), and
    /// one named in another net, are each refused at landing: the firing
    /// fails, nothing lands, and the token is back where it was.
    #[test]
    fn a_ticket_used_twice_or_from_another_net_fails_the_firing() {
        use crate::Lent;
        use crate::erased::ErasedOutput;
        use crate::error::{PassOnFault, PassOnRefused};
        use crate::lent::Ticket;

        for (fault, twice) in [
            (PassOnFault::Twice, true),
            (PassOnFault::NotThisFiring, false),
        ] {
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            let out = b.place::<u32>("Out");
            b.seed(inbox, [1, 2]);
            let echo = b
                .transition(
                    "Echo",
                    (TakeArc::new(inbox).named("inbox"),),
                    (out.named("out").passing_on("inbox"),),
                    |n: Lent<u32>| (n.pass_on(),),
                )
                .id();
            let mut net = b.build().expect("a one-transition net");
            let before: Vec<TokenId> = net.tokens(inbox.id()).map(|(id, _)| id).collect();

            let mut completed = net.launch_by_hand(echo).expect("enabled").run();
            let ticket = Ticket {
                net: if twice { net.id() } else { NetId(u64::MAX) },
                firing: completed.id,
                token: 0,
            };
            let mut produced = vec![(OutputTarget::Index(0), ErasedOutput::PassedOn(ticket, None))];
            if twice {
                produced.push((OutputTarget::Index(0), ErasedOutput::PassedOn(ticket, None)));
            }
            completed.outcome = Some(ErasedOutcome::Ok(produced));
            let failed = match net.land(completed).map_err(NetError::from) {
                Err(NetError::FiringFailed(failed)) => failed,
                other => panic!("a failed firing, not {other:?}"),
            };
            let refused = failed
                .error
                .downcast_ref::<PassOnRefused>()
                .expect("the ticket is refused");
            assert_eq!(refused.why, fault);
            assert_eq!(net.count(out.id()), 0, "{fault:?}: nothing landed");
            assert_eq!(
                net.tokens(inbox.id()).map(|(id, _)| id).collect::<Vec<_>>(),
                before,
                "{fault:?}: the token is back"
            );
        }
    }

    /// A token moved into a net the function reached and passed on along an output
    /// arc too, which the safe API cannot write either, is told after what is
    /// wrong along the output arcs; and nothing else is told of the place it was
    /// moved to.
    #[test]
    fn a_token_moved_and_passed_on_is_told_after_the_output_arcs() {
        use crate::erased::ErasedOutput;
        use crate::error::{OutputRefused, PassOnFault, PassOnRefused, ResultRefusal};
        use crate::{Lent, PassOn};

        for enough in [false, true] {
            let mut b = NetBuilder::new();
            let seats = b.place::<u32>("Seats");
            b.port(seats);
            let bus = b.build().unwrap();
            let mut b = NetBuilder::new();
            b.exposed();
            let queue = b.place::<u32>("Queue");
            let stop = b.place_nested::<Net>("Stop");
            let out = b.place::<u32>("Out");
            b.seed(queue, [1]);
            b.seed(stop, [bus]);
            let inputs = (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(stop).reaching(["Seats"]).named("bus"),
            );
            let slips = b.place::<u32>("Slips");
            let outputs = (
                out.named("back").passing_on("rider").at_least(0),
                slips.named("slip"),
            );
            let board = b
                .transition(
                    "Board",
                    inputs,
                    outputs,
                    |rider: Lent<u32>, bus: Lent<Net>| {
                        let seats = bus.place_ref::<u32>("Seats").expect("seats");
                        bus.net().put_lent(seats, rider)?;
                        Ok::<_, NetError>((Vec::<PassOn<u32>>::new(), 5))
                    },
                )
                .id();
            let mut net = b.build().expect("sound");
            let mut completed = net.launch_by_hand(board).expect("enabled").run();
            let ticket = crate::lent::Ticket {
                net: net.id(),
                firing: completed.id,
                token: 0,
            };
            let mut produced = vec![(OutputTarget::Index(0), ErasedOutput::PassedOn(ticket, None))];
            if enough {
                produced.push((OutputTarget::Index(1), ErasedOutput::New(erased(5_u32))));
            }
            completed.outcome = Some(ErasedOutcome::Ok(produced));
            let failed = match net.land(completed).map_err(NetError::from) {
                Err(NetError::FiringFailed(failed)) => failed,
                other => panic!("a failed firing, not {other:?}"),
            };
            let twice = |refused: &PassOnRefused| refused.why == PassOnFault::Twice;
            if enough {
                let refused = failed.error.downcast_ref::<PassOnRefused>();
                assert!(refused.is_some_and(|refused| twice(refused) && refused.also.is_empty()));
            } else {
                let refused = failed
                    .error
                    .downcast_ref::<OutputRefused>()
                    .expect("too few");
                assert!(
                    matches!(&refused.also[..], [ResultRefusal::PassOn(refused)] if twice(refused)),
                    "{failed}"
                );
            }
        }
    }

    /// The smallest net to launch and land: one token in, twice as much
    /// out.
    fn doubling_net() -> (Net, TransitionId, crate::PlaceRef<u32>, PlaceId) {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [21]);
        b.port(inbox);
        let double = b
            .transition(
                "Double",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                |n: Lent<u32>| (*n * 2,),
            )
            .id();
        (
            b.build().expect("a one-transition net"),
            double,
            inbox,
            out.id(),
        )
    }

    /// `land` refuses a firing another net launched, changes nothing, and
    /// hands it back to be landed where it was launched.
    #[test]
    fn a_firing_from_another_net_is_refused_and_changes_nothing() {
        let (mut here, double, _, out) = doubling_net();
        here.record_events(true);
        let (mut there, elsewhere, _, _) = doubling_net();

        let foreign = there.launch_by_hand(elsewhere).expect("enabled").run();
        let net_id = there.id();
        here.drain_events().for_each(drop);

        let refused = here.land(foreign).expect_err("another net's firing");
        match refused.error() {
            NetError::ForeignFiring(refused) => {
                assert_eq!(refused.transition, elsewhere);
                assert_eq!(refused.from, net_id, "the net that launched it, named");
            }
            other => panic!("expected a foreign firing, got {other:?}"),
        }
        assert_eq!(refused.to_string(), refused.error().to_string());
        let source = std::error::Error::source(&refused).expect("the error is the source");
        assert_eq!(source.to_string(), refused.error().to_string());

        assert_eq!(here.count(out), 0, "nothing was written");
        assert_eq!(here.counts().landed, 0);
        assert!(here.in_flight().is_empty(), "this net launched nothing");
        assert_eq!(here.drain_events().count(), 0);
        assert_eq!(
            there.in_flight(),
            [elsewhere],
            "the net it belongs to keeps the transition in flight until it lands"
        );

        // The firing comes back with the error, and lands where it was
        // launched, so the transition is not in flight for good.
        let (_, handed_back) = refused.into_parts();
        let handed_back = handed_back.expect("a refused firing is handed back");
        assert_eq!(handed_back.transition, elsewhere);
        there.land(handed_back).expect("its own net");
        assert!(there.in_flight().is_empty(), "the function is home");
        assert_eq!(there.counts().landed, 1);

        // The net that was written to at least still works.
        let firing = here
            .fire_with(double, crate::Launch::WAIT)
            .expect("enabled")
            .expect("named");
        assert!(firing.outcome().is_some_and(Outcome::landed));
        assert_eq!(here.count(out), 1);
    }

    /// `land`'s error goes with `?` whichever error a caller returns: a
    /// `NetError`, which drops the firing it carries, or a boxed error,
    /// which keeps it whole.
    #[test]
    fn a_land_error_goes_with_the_question_mark() {
        fn as_net_error(net: &mut Net, completed: Completed) -> Result<(), NetError> {
            net.land(completed)?;
            Ok(())
        }
        type Boxed = Box<dyn std::error::Error + Send + Sync>;
        fn as_boxed(net: &mut Net, completed: Completed) -> Result<(), Boxed> {
            net.land(completed)?;
            Ok(())
        }

        let (mut here, double, _, _) = doubling_net();
        let (mut there, elsewhere, inbox, _) = doubling_net();
        there.put(inbox, 4);
        let foreign = there.launch_by_hand(elsewhere).expect("enabled").run();
        let boxed = as_boxed(&mut here, foreign).expect_err("another net's firing");
        let refused = boxed.downcast::<LandError>().expect("the error, whole");
        let (_, handed_back) = refused.into_parts();
        there
            .land(handed_back.expect("handed back"))
            .expect("its own net");

        let foreign = there.launch_by_hand(elsewhere).expect("enabled").run();
        let error = as_net_error(&mut here, foreign).expect_err("another net's firing");
        assert!(
            matches!(error, NetError::ForeignFiring(refused) if refused.transition == elsewhere)
        );
        assert_eq!(there.in_flight(), [elsewhere], "dropped with the firing");

        let own = here.launch_by_hand(double).expect("enabled").run();
        as_net_error(&mut here, own).expect("its own net");
    }

    /// `land` reports a transition function's failure as its error, with
    /// nothing handed back: the firing is no longer in flight.
    #[test]
    fn a_failure_landed_by_hand_hands_nothing_back() {
        #[derive(Debug)]
        struct Refused;
        impl std::fmt::Display for Refused {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("refused")
            }
        }
        impl std::error::Error for Refused {}

        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1, 2]);
        let fussy = b
            .transition(
                "Fussy",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                |n: Lent<u32>| -> Result<(u32,), Refused> {
                    if *n == 1 { Err(Refused) } else { Ok((*n,)) }
                },
            )
            .id();
        let mut net = b.build().expect("one transition");

        let completed = net.launch_by_hand(fussy).expect("enabled").run();
        assert!(!completed.succeeded(), "the function returned Err");
        match net.land(completed).map_err(LandError::into_parts) {
            Err((NetError::FiringFailed(failure), None)) => {
                assert_eq!(failure.transition, fussy);
                assert_eq!(failure.error.to_string(), "refused");
            }
            other => panic!("expected a wrapped firing failure, got {other:?}"),
        }
        assert!(!net.is_in_flight(fussy));
        assert_eq!(net.count(inbox.id()), 2, "the token is back");
    }
}
