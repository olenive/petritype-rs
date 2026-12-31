//! What the net notices of its firings at each call that launches, lands,
//! waits or cancels: a firing dropped, or out of its real-time limit or its
//! net-time deadline, ends as failed; and a function the engine abandoned,
//! which keeps the net and every net inside it from launching until it
//! returns.

use std::any::Any;
use std::sync::{Arc, OnceLock};

use crate::clock::{LandingBegan, SystemTime};
use crate::deep::{Level, Way};
use crate::encapsulated::Hold;
use crate::error::{
    FiringFailed, FunctionStillRunning, LaterFailure, NetError, NotReserved, PathStep,
};
use crate::event::{Event, FailureKind};
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::net::{Net, arc_slot, slot_of};
use crate::place::ErasedToken;
use crate::place::exclusive;
use crate::summary::Summary;
use crate::thread_limit::Counted;
use crate::transition::{Abandoned, AbandonedFunction, Flight, Stage, Unreleased};

use super::hand_over::{CameTo, Limit, Overdue, SharedError, own_failure, told_after};
use super::land::put_back;
use super::tries::along;
use super::{Firing, FunctionWatch, Outcome, Reservation};
use crate::observe::{Lifted, resume};
use crate::one_call::Part;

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
    pub(crate) watch: Arc<FunctionWatch>,
    /// Whether its transition resolves to `switched_off_when_failed`: a
    /// run waits for its return rather than end.
    pub(crate) waited_for: bool,
    /// Why it was abandoned, as [`Abandoned::kind`](crate::Abandoned::kind)
    /// says.
    pub(crate) kind: FailureKind,
    /// Where its net stands in the tree of the net it keeps from launching;
    /// `None` for one of a net that this one replaced.
    pub(crate) stands: Option<crate::thread_limit::Stands>,
}

/// What the [`Failed`](Event::Failed) of a firing the library cancels
/// says, the Python library's words: true of one reserved, in flight or
/// between tries. What became of an async function the cancel stopped
/// follows ([`FunctionWatch::stopped_by_cancel`]).
pub(super) const CANCELLED: &str = "the firing was cancelled before it landed";

/// What a firing cancelled or dropped fails with, `words`, then what
/// `became` of the function the cancel stopped, and, where its function
/// came to a failure of its own before then, that failure as its
/// [`source`](std::error::Error::source), as a limit keeps it
/// ([`TimedOut`](crate::TimedOut)).
fn unlanded(words: &str, became: Option<&str>, own: Option<SharedError>) -> BoxedError {
    let words = match became {
        Some(became) => format!("{words}: {became}"),
        None => words.to_owned(),
    };
    match own {
        Some(failure) => Box::new(Unlanded { words, failure }),
        None => words.into(),
    }
}

/// See [`unlanded`].
#[derive(Debug)]
struct Unlanded {
    words: String,
    failure: SharedError,
}

impl std::fmt::Display for Unlanded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.words)
    }
}

impl std::error::Error for Unlanded {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.failure)
    }
}

/// What a firing whose async function's executor let go of its task fails
/// with, as cancelled: no cancel was asked for, so it ends a run. Let go of
/// past a limit of the firing, or once its cancel was asked, it is told
/// after that instead, a panic of the function's future as it was dropped
/// its [`source`](std::error::Error::source).
#[derive(Debug, Default)]
pub(crate) struct LetGo {
    /// That panic, once the future is dropped.
    pub(super) panicked: OnceLock<SharedError>,
}

impl std::fmt::Display for LetGo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "the executor of its async function let go of its task before the function returned",
        )
    }
}

impl std::error::Error for LetGo {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        let panicked = self.panicked.get()?;
        Some(&**panicked)
    }
}

/// What still holds the tokens a failed firing held, read or taken and put
/// back, beside their places: what keeps them in use until the net finds
/// it done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeldBy {
    /// Nothing: they are free.
    Nothing,
    /// Its function, abandoned and not yet returned
    /// ([`AbandonedFunction`]).
    Function,
    /// Its transition function's thread, not yet done with the firing,
    /// though its function does not run on ([`Unreleased`]).
    Thread,
}

/// How a firing found by a sweep, or cancelled, ends.
enum Ending {
    Dropped,
    /// The executor of its async function let go of its task before the
    /// firing ran out of a limit.
    LetGo,
    /// It ran out of its real-time limit or its deadline: its watch says
    /// which.
    RanOut,
    Cancelled,
    /// Between tries, its wait failed for a changed parameter.
    WaitFailed(crate::error::WaitFailed),
    /// Its try ran out of its real-time limit, and its wait between tries
    /// then failed: the wait leads, and the try follows it.
    TryThenWait(crate::error::WaitFailed),
    /// Between tries, the copy of a net parameter its next try reads
    /// panicked as that try was to launch.
    ParameterCopy(crate::error::Panicked),
}

/// How `flight`, in a net a firing held or a function keeps, ends once the
/// net is let go, if it does though no function of it returns: as cancelled
/// where a cancel left it, else by its deadline where the clock reads it.
/// Never by its wait: the call that launched the firing that holds the net
/// first failed every firing there whose wait had failed, and a held net
/// takes no parameter that would make one fail since.
fn over(flight: &Flight) -> Option<Ending> {
    if flight.is_left() {
        return Some(Ending::Cancelled);
    }
    (flight.is_between_tries() && flight.watch.overdue() != Overdue::No).then_some(Ending::RanOut)
}

impl Net {
    /// Ends every firing of this net found dropped or out of time, and
    /// logs [`Event::FunctionReturned`] for each function the engine
    /// abandoned that has returned. Returns the firings ended, each with
    /// its outcome, in the order of their ids.
    ///
    /// A firing is dropped when the firing launched with its transition
    /// function in hand, or what that function returned, was
    /// dropped without landing, which its lapsed mark says; out of time
    /// when it has run out of its real-time limit or its net's clock reads
    /// its deadline and its transition function has not returned, or
    /// returned late, also where it was then dropped, or when it was given
    /// up at a limit and then dropped: a landing would have told it so.
    /// One a cancel left in a net then held is ended as that cancel ends it.
    /// Each has the tokens it took put back where they were, with their
    /// ids, as a failure puts them back; an [`Event::Failed`] of kind
    /// [`FailureKind::Cancelled`], or [`FailureKind::TimedOut`] or
    /// [`FailureKind::DeadlinePassed`] by the limit it ran out of first; a
    /// failed count; and its transition free. A function that has begun and
    /// not returned, one on a thread whether or not its thread has called
    /// it, is abandoned and listed in [`abandoned`](Net::abandoned) until
    /// it returns.
    ///
    /// The one place this is noticed, called first by every call of the
    /// net's that launches, lands, waits or cancels: a fire, a step, a run, a
    /// launch of a reservation, [`wait`](Net::wait),
    /// [`catch_up`](Net::catch_up), [`cancel`](Net::cancel) and
    /// [`cancel_in_flight`](Net::cancel_in_flight). Every other call notices
    /// nothing: a write, a load, a setting, and lending a net inside for any
    /// of these. Until one of these is called such a firing is in flight,
    /// its tokens taken, and a write meets the net as it stands. A net
    /// inside this one notices its own at its own calls and at those of the
    /// nets around it.
    pub(crate) fn sweep_firings(&mut self) -> Vec<Firing> {
        self.sweep_firings_but(None, None)
    }

    /// [`sweep_firings`](Net::sweep_firings), leaving out the firing
    /// `but`, which the caller is landing. Within the landing that `began`,
    /// if in one, which tells the return of no abandoned function that has
    /// returned since.
    pub(crate) fn sweep_firings_but(
        &mut self,
        but: Option<FiringId>,
        began: Option<&LandingBegan>,
    ) -> Vec<Firing> {
        self.tell_returned(began);
        let mut ended: Vec<(FiringId, TransitionId, Ending)> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| slot.flights.iter().map(move |flight| (index, flight)))
            .filter(|&(_, flight)| but.is_none_or(|but| but != flight.id))
            .filter_map(|(index, flight)| {
                // Given up at a limit before it was dropped, or its
                // function returned past one, a firing ran out of time;
                // dropped otherwise, it was cancelled. A task its executor
                // let go of counts as a function returned past a limit
                // where one had passed by then. The mark is read
                // once: a task let go of on another thread is marked so
                // before its mark lapses, and a second read could find it
                // lapsed where the first found it not, a firing let go of
                // taken for one dropped.
                let dropped = flight.mark.strong_count() == 0;
                let ending = if flight.is_left() {
                    // Before its deadline is read, which may have passed since.
                    Ending::Cancelled
                } else if flight.watch.given_up() || (dropped && flight.watch.returned_late()) {
                    Ending::RanOut
                } else if dropped && flight.watch.let_go_in_time() {
                    Ending::LetGo
                } else if dropped {
                    Ending::Dropped
                } else if flight.watch.overdue() != Overdue::No {
                    Ending::RanOut
                } else if let Stage::BetweenTries(between) = &flight.stage
                    && let Some(failed) = &between.wait_failed
                {
                    Ending::WaitFailed(failed.clone())
                } else {
                    return None;
                };
                Some((flight.id, TransitionId::new(index as u32), ending))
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
            .filter_map(|(id, transition, ending)| self.end_or_try_again(id, transition, ending))
            .collect()
    }

    /// Ends firing `id` of `transition` as [`end_flight`](Net::end_flight)
    /// does, but for a try that ran out of its real-time limit with tries
    /// left, which goes between tries unless its net-time deadline has also
    /// passed: `None` then. One whose executor let go of its task past the
    /// limit is tried no more.
    fn end_or_try_again(
        &mut self,
        id: FiringId,
        transition: TransitionId,
        ending: Ending,
    ) -> Option<Firing> {
        let mut ending = ending;
        if matches!(ending, Ending::RanOut) {
            let index = transition.0 as usize;
            let slot = &self.transitions[index];
            let flight = slot.flight(id)?;
            let again = !flight.is_waiting()
                && flight.try_number < slot.tries()
                && flight.watch.limit_reached() == Limit::RealTime
                && !flight.watch.let_go_late();
            if again {
                match self.next_try_due(transition, id, flight.try_number) {
                    Ok(next_try) => {
                        self.time_out_between_tries(id, transition, next_try);
                        return self.end_if_past_deadline(id, transition);
                    }
                    Err(failed) => ending = Ending::TryThenWait(failed),
                }
            }
        }
        Some(self.end_flight(id, transition, ending))
    }

    /// Ends firing `id` of `transition`, between tries, whose next try was
    /// to launch when the copy of a net parameter it reads panicked, as
    /// `panicked` says: of kind [`FailureKind::ParameterCopy`], whatever
    /// tries remain, its tokens back. Its handle, ended.
    pub(super) fn fail_try_unlaunched(
        &mut self,
        id: FiringId,
        transition: TransitionId,
        panicked: crate::error::Panicked,
    ) -> Firing {
        self.end_flight(id, transition, Ending::ParameterCopy(panicked))
    }

    /// Ends firing `id` of `transition` as past its deadline if it is now
    /// between tries and the net's clock already reads its deadline.
    pub(super) fn end_if_past_deadline(
        &mut self,
        id: FiringId,
        transition: TransitionId,
    ) -> Option<Firing> {
        self.past_deadline(id, transition)
            .then(|| self.end_flight(id, transition, Ending::RanOut))
    }

    /// Ends firing `id` of `transition`, which waits, where its wait is over
    /// ([`waits_over_by`](Net::waits_over_by)): as cancelled where a cancel
    /// left it, else by its deadline.
    pub(super) fn end_if_wait_over(
        &mut self,
        id: FiringId,
        transition: TransitionId,
    ) -> Option<Firing> {
        let flight = self.transitions[transition.0 as usize].flight(id)?;
        let ending = over(flight)?;
        Some(self.end_flight(id, transition, ending))
    }

    /// Whether the net's clock reads the deadline of firing `id` of
    /// `transition`, between tries.
    pub(super) fn past_deadline(&self, id: FiringId, transition: TransitionId) -> bool {
        self.transitions[transition.0 as usize]
            .flight(id)
            .is_some_and(|flight| flight.watch.overdue() != Overdue::No)
    }

    /// Keeps firing `id` of `transition`, whose try ran out of its
    /// real-time limit, between tries: its function, if it has not
    /// returned, abandoned, and a result that came back late let go of.
    fn time_out_between_tries(
        &mut self,
        id: FiringId,
        transition: TransitionId,
        next_try: super::tries::NextTry,
    ) {
        let flight = self
            .take_flight(transition, id)
            .expect("a firing that tries again is in flight until it does");
        self.release_room(&flight.room);
        let hold = flight.hold.upgrade();
        if let Some(hold) = &hold {
            hold.ended();
        }
        self.mark_transition(transition);
        let watch = Arc::clone(&flight.watch);
        let running = watch.abandon(false);
        if watch.loans_out() > 0 {
            let held: Vec<(PlaceId, TokenId)> = flight.held().collect();
            self.watch_loans((id, transition), &watch, held);
        }
        let away = flight.end.take().is_none();
        if !running && away && watch.held_by_thread() {
            let shares = flight.shares.iter().map(Arc::clone).collect();
            self.unreleased.push(Unreleased {
                transition,
                firing: id,
                watch: Arc::clone(&watch),
                held: flight.reading.clone(),
                shares,
            });
        }
        let (kind, error) = watch.ran_out_failure(
            transition,
            self.transition_name(transition),
            (running, false),
        );
        let came_to = watch.take_came_to();
        let tried = super::tries::Tried {
            kind,
            error: error.into(),
            nets: None,
            later_nets: came_to.as_ref().and_then(|came_to| came_to.nets),
            later: came_to.map(|came_to| Box::new(came_to.later)),
            abandoned: running,
            watch,
            hold,
            next_try,
        };
        self.go_between_tries(transition, flight, tried);
    }

    /// Ends firing `id` of `transition`, in flight, as failed so: its tokens
    /// put back, its failure counted and told, its function abandoned if it
    /// has not returned, and its outcome set. Its handle, ended.
    fn end_flight(&mut self, id: FiringId, transition: TransitionId, ending: Ending) -> Firing {
        self.one_call(|_| false, |net| net.end_in_flight(id, transition, ending))
    }

    /// [`end_flight`](Net::end_flight), within its call.
    fn end_in_flight(&mut self, id: FiringId, transition: TransitionId, ending: Ending) -> Firing {
        let Flight {
            consumed,
            arcs,
            reading,
            stage,
            shares,
            watch,
            end,
            room,
            hold,
            moves,
            ..
        } = self
            .take_flight(transition, id)
            .expect("a firing that is ended is in flight until it is ended");
        // Its tokens go back below, into the room they kept; the room it
        // reserved in the nets it took is given back now, whoever still
        // holds its hold.
        self.release_room(&room);
        if let Some(hold) = hold.upgrade() {
            hold.ended();
        }
        // A firing between tries runs no function: past its deadline, its
        // next try never runs.
        let between = matches!(stage, Stage::BetweenTries(_));
        // The try it last failed, of one between tries.
        let mut last_try = None;
        // A reserved firing, which the net kept, is let go of first, as a
        // dropped one was: its hold on the nets it took ends, and its
        // shares of its tokens go.
        let launched_at = match stage {
            Stage::Reserved(reserved) => {
                drop(reserved);
                None
            }
            Stage::Launched(at) => Some(at),
            Stage::BetweenTries(between) => {
                let crate::transition::BetweenTries {
                    launched,
                    launched_at,
                    tried,
                    ..
                } = *between;
                drop(launched);
                last_try = Some(tried);
                Some(launched_at)
            }
        };
        self.mark_transition(transition);
        // Asked before the cancel abandons the function here.
        let let_go = matches!(ending, Ending::Cancelled)
            .then(|| watch.let_go_failure())
            .flatten();
        // A dropped firing's function does not run on: `start` keeps the
        // firing's mark with its transition function, and `run` returns
        // only once the function returned or was given up at a limit, which
        // is told as out of time. Asked all the same. A cancel or a drop is
        // why, where nothing abandoned it before.
        let running = watch.abandon(matches!(
            ending,
            Ending::Dropped | Ending::LetGo | Ending::Cancelled
        ));
        let loan_watch = Arc::clone(&watch);
        let loaned: Vec<(PlaceId, TokenId)> = if watch.loans_out() > 0 {
            consumed.iter().chain(&reading).copied().collect()
        } else {
            Vec::new()
        };
        let name = self.transitions[transition.0 as usize].name.clone();
        // A dropped firing's mark has lapsed: every share of a token it held
        // is let go of.
        let dropped = matches!(ending, Ending::Dropped | Ending::LetGo);
        let after_try = matches!(ending, Ending::TryThenWait(_));
        // Ended between tries by its deadline, a cancel or a copy that failed
        // as its next try was to launch, it tells the try it last failed
        // after that, as its `TryFailed` told it; a wait that failed for a
        // changed parameter is told alone. No function of it ran since, so
        // nothing else follows.
        let last_try = last_try.filter(|_| {
            matches!(
                ending,
                Ending::RanOut | Ending::Cancelled | Ending::ParameterCopy(_)
            )
        });
        let kind = match &ending {
            Ending::Dropped | Ending::LetGo | Ending::Cancelled => FailureKind::Cancelled,
            Ending::RanOut => watch.ran_out_kind(),
            Ending::WaitFailed(_) | Ending::TryThenWait(_) => FailureKind::NetFunction,
            Ending::ParameterCopy(_) => FailureKind::ParameterCopy,
        };
        // Why its function is abandoned, if it is: why its firing
        // failed, but for a try out of time whose wait then failed, which
        // fails the firing as a net function's failure: its function ran
        // out of time.
        let abandoned_as = match kind {
            FailureKind::NetFunction => watch.ran_out_kind(),
            kind => kind,
        };
        // What the function came to follows what ended the firing, a write
        // refused to it first: kept as it was abandoned, returned late or
        // was stopped, or, for a cancel or a drop of a function that
        // returned in time, in its result that waits here, which is let go
        // of with the firing, or as its watch kept it as it returned, its
        // result not yet here.
        let waiting = end.take();
        let in_time = watch.take_in_time();
        let mut away = waiting.is_none() && !dropped;
        let mut own = None;
        let came_to = match (kind, &let_go) {
            // Its executor let go of its task before the cancel was asked.
            (_, Some(let_go)) => {
                own = Some(Arc::clone(let_go));
                Some(CameTo {
                    later: LaterFailure::shared(
                        FailureKind::TransitionFunction,
                        Arc::clone(let_go),
                    ),
                    nets: None,
                })
            }
            // A wait that failed between tries follows no function but
            // the try it was asked for, and a try whose parameter could not
            // be copied follows none.
            (FailureKind::NetFunction | FailureKind::ParameterCopy, _) if !after_try => None,
            // The result of a function abandoned as it ran, which returned
            // before this call ended its firing, is told with its return.
            _ => watch.take_came_to().or_else(|| {
                if running {
                    return None;
                }
                let (outcome, nets) = match waiting {
                    Some(waiting) => (
                        waiting.outcome?,
                        waiting.hold.as_deref().and_then(Hold::refused_nets),
                    ),
                    None => in_time?.outcome(),
                };
                let (told, mut rest) = told_after(outcome);
                let (later, refused) = told?;
                // After a refusal, the function's own failure is the
                // cancel's source.
                own = if refused {
                    own_failure(&mut rest)
                } else {
                    Some(Arc::clone(&later.error))
                };
                Some(CameTo {
                    later,
                    nets: if refused { nets } else { None },
                })
            }),
        };
        // What the function failed with of its own, as it returned late or
        // was stopped, or in its result that waits here: the source of a
        // cancel or a drop, as of a limit.
        let own = own.or_else(|| watch.failed_late());
        let error: BoxedError = match ending {
            Ending::Dropped => unlanded(DROPPED, None, own),
            Ending::LetGo => Box::new(LetGo::default()),
            Ending::Cancelled => {
                let became = (!running).then(|| watch.stopped_by_cancel()).flatten();
                unlanded(CANCELLED, became, own)
            }
            Ending::RanOut => {
                watch
                    .ran_out_failure(transition, name.clone(), (running, between))
                    .1
            }
            Ending::WaitFailed(failed) | Ending::TryThenWait(failed) => Box::new(failed),
            Ending::ParameterCopy(panicked) => Box::new(panicked),
        };
        let later_nets = came_to.as_ref().and_then(|came_to| came_to.nets);
        let mut later = came_to.map(|came_to| Box::new(came_to.later));
        // A wait that failed after a try out of time leads, and the try
        // follows it, as its `TryFailed` would have told it.
        if after_try {
            let (tried, error) = watch.ran_out_failure(transition, name.clone(), (running, false));
            later = Some(Box::new(LaterFailure::tried(
                (tried, error.into(), None),
                later,
                later_nets,
            )));
        }
        if let Some(tried) = last_try {
            later = Some(Box::new(tried));
        }
        let mut failed = FiringFailed {
            firing: id,
            transition,
            name: name.into_boxed_str(),
            kind,
            error: Arc::from(error),
            later,
            path: Vec::new(),
            nested_ids: Vec::new(),
            names: None,
            switched_off: false,
        };
        self.marks_switch(transition, &mut failed);
        // Ended before it is told, for an observer to read there; then a
        // result that came back meanwhile is let go of with the firing, and
        // one that comes back later is let go of as it comes, on its
        // transition function's thread, which keeps the firing's shares
        // until then.
        end.ended(Outcome::Failed(failed.clone()));
        away &= end.take().is_none();
        // Listed before the `Failed`, for an observer to read there.
        let held_by = if running {
            let launched_at = launched_at.expect("a function that runs was launched");
            self.abandon(
                (id, transition, abandoned_as, launched_at),
                watch,
                (reading, shares),
            );
            HeldBy::Function
        } else {
            self.let_go_unless_held((id, transition), watch, away, (reading, shares))
        };
        self.put_back_failed(
            transition,
            (id, moves.as_ref()),
            (consumed, arcs),
            (kind, held_by),
            &failed,
            || {
                crate::said::Said::of_failure(
                    (&*failed.error, None),
                    failed.later.as_deref().map(|later| (later, later_nets)),
                    &loan_watch.refused(),
                )
                .map(Box::new)
            },
        );
        // Its tokens are where they will stay: the loans still out keep
        // them in use.
        self.watch_loans((id, transition), &loan_watch, loaned);
        self.tell_listeners(&failed);
        self.switch_off_for(transition, &failed);
        Firing::own((self.id, self.family()), id, transition, end)
    }

    /// Cancels every firing in flight, in this net and in every net inside
    /// it at any depth, once the tree has landed what has returned, told
    /// the return of each abandoned function that has returned, and failed
    /// what is out of time and each firing whose wait between tries
    /// has failed at a changed parameter ([`catch_up`](Net::catch_up)), but
    /// for the tries due, which it does not launch: each firing, one whose
    /// function returned while that landing went on among them,
    /// still in flight fails as [cancelled](FailureKind::Cancelled), its
    /// tokens put back where they were with their ids, its [`Event::Failed`]
    /// told to the observers and the record, and its [`Firing`] carrying
    /// that outcome. The cancel of every firing it will end is asked before
    /// it ends any: from then a function whose firing it has not yet come to
    /// finds its firing [abandoned](crate::FiringInfo::abandoned), and every
    /// write it asks is refused at once as cancelled
    /// ([`NetError::FiringAbandoned`]); a result it then returns is let go of
    /// with its firing. A function on a thread that has not returned is
    /// abandoned, listed in [`abandoned`](Net::abandoned), and the net
    /// launches nothing until it returns: it runs on, or, if its thread had
    /// not yet called it, never runs, its thread letting go of it. An async
    /// one is stopped, or never begins, and its firing's failure says so
    /// where none of its code can run any more. Depth first: in
    /// each net, its own firings first, then the nets inside it, listed
    /// once those are cancelled, so that a carrier a cancelled firing held
    /// is looked into where it stands again, in walk order, each with
    /// everything inside it before the next.
    ///
    /// The nets of a token that an abandoned function not yet returned keeps
    /// are not changed under it, at any depth. Each firing reserved, between
    /// tries or in flight there has its cancel asked and is handed back still
    /// under way, its [`outcome`](Firing::outcome) `None`: it launches no
    /// more, its result is refused, an async function of it is stopped, and
    /// the first call that lands once the function that keeps the net has
    /// returned ends it as cancelled, this one again among them, which until
    /// then hands it back again. One already past its net-time deadline or
    /// its real-time limit there, or whose function has returned, is
    /// not asked and not handed back: it fails by that limit, or lands, then.
    ///
    /// An observer attached to stop that panics does so once every firing it
    /// ends has ended. Hands back every firing it ended or whose cancel it
    /// asked: first those landed or failed, each net's as `catch_up` gives
    /// them, then the others, each net's in the order launched, the nets in
    /// walk order, those of a net inside with the way down to it
    /// ([`Firing::path`]). In a net a firing held, what is out
    /// of time fails once the cancel has ended that firing, and comes among
    /// the cancelled. No other call comes between a cancel being asked and
    /// the firing's end, since this one borrows the net, so none ends a
    /// firing this hands back.
    ///
    /// For a program that is about to replace its net, as a runner does at
    /// a reset: it cancels, then hands the old net to
    /// [`continue_abandoned`](Net::continue_abandoned) of the new one.
    ///
    /// ```
    /// # use std::sync::{Arc, Barrier};
    /// # use petritype::{FailureKind, Lent, NetBuilder, TakeArc};
    /// // The transition function says it has started, then waits until the
    /// // test lets it go.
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
        self.one_call(
            |_| false,
            |net| {
                let mut ended = Vec::new();
                let mut landed = Vec::new();
                let began = net.clock.shared().landing_begins();
                net.land_for_cancel(&[], &began, &mut ended, &mut landed);
                net.ask_cancels(false);
                let (first, panicked) =
                    net.keeping_panics(|net| net.cancel_from(&[], &landed, &mut ended));
                resume(first.or(panicked));
                ended
            },
        )
    }

    /// What [`cancel_in_flight`](Net::cancel_in_flight) does first, from this
    /// net, `way` the way down to it from the net asked: lands what has
    /// returned, tells the return of each abandoned function that has
    /// returned and fails what is out of time, here and then in each net
    /// inside it with a firing in flight, reserved or between tries, a
    /// function listed as abandoned, or a token let go of by a try that had
    /// ended, there or below, in walk order, into
    /// `ended`, each net reached kept in `landed`; one landing, that `began`.
    fn land_for_cancel(
        &mut self,
        way: &[Level],
        began: &LandingBegan,
        ended: &mut Vec<Firing>,
        landed: &mut Vec<NetId>,
    ) {
        landed.push(self.id);
        // No try launches here, to be cancelled at once.
        ended.extend(
            self.land_and_fail(began)
                .into_iter()
                .map(|firing| along(way, firing)),
        );
        for level in self
            .nets_inside(|has| has.is_under_way() || !has.abandoned.is_empty() || has.has_let_go())
        {
            let deeper: Way = way.iter().cloned().chain([level.clone()]).collect();
            // A net no longer where it was listed, or one a firing reads,
            // is passed over.
            let _ = self.within_way(
                std::slice::from_ref(&level),
                |inner: &mut Net, _: &[Level]| {
                    inner.land_for_cancel(&deeper, began, ended, landed);
                },
            );
        }
    }

    /// Asks the cancel of every firing reserved, between tries or in flight
    /// here and in every net inside, at any depth; but, where a firing or a
    /// function has the token that carries this net, `held`, of none whose
    /// function has returned or that is out of a limit, which lands, or fails
    /// by that, once the net is let go (`firing.md` 23).
    fn ask_cancels(&self, held: bool) {
        if !self.summary().is_under_way() {
            return;
        }
        let clock = self.clock.shared();
        for flight in self.transitions.iter().flat_map(|slot| slot.flights.iter()) {
            let asked = match flight.is_waiting() {
                true => over(flight).is_none(),
                false => !(held && flight.ends_before_a_cancel()),
            };
            if asked {
                flight.ask_cancel(&clock);
            }
        }
        self.each_inside(&mut |inside| {
            let held = held || !inside.at_rest || inside.is_had();
            inside.net.ask_cancels(held);
        });
    }

    /// [`cancel_in_flight`](Net::cancel_in_flight) of this net once every
    /// cancel in flight is asked, `way` the way down to it from the net asked,
    /// into `ended`: its own firings first; then, listed once those are
    /// cancelled, so that a carrier a cancelled firing held is looked into
    /// where it stands again, each net inside it with a firing in flight,
    /// reserved or between tries there or below, in walk order, depth
    /// first, each with everything inside it before the next, a net a function
    /// keeps by its token only asked
    /// ([`ask_and_leave`](Net::ask_and_leave)). A net not in
    /// `landed`, found only once a firing that held its token was cancelled,
    /// lands and fails first, as every other did before the cancels were
    /// asked, a landing of its own, and gives those among the cancelled in the
    /// order launched.
    /// The first panic of an observer attached to stop in a net
    /// inside, kept until all is cancelled, is handed back.
    fn cancel_from(
        &mut self,
        way: &[Level],
        landed: &[NetId],
        ended: &mut Vec<Firing>,
    ) -> Option<crate::observe::Panic> {
        let mut own = if landed.contains(&self.id) {
            Vec::new()
        } else {
            self.land_and_fail(&self.clock.shared().landing_begins())
        };
        own.extend(self.cancel_own());
        own.sort_by_key(|firing| firing.id.0);
        ended.extend(own.into_iter().map(|firing| along(way, firing)));
        let mut first = None;
        for level in self.nets_to_cancel() {
            let deeper: Way = way.iter().cloned().chain([level.clone()]).collect();
            let reached = self
                .within_way(
                    std::slice::from_ref(&level),
                    |inner: &mut Net, _: &[Level]| {
                        let (kept, panicked) =
                            inner.keeping_panics(|inner| inner.cancel_from(&deeper, landed, ended));
                        first = first.take().or(panicked).or(kept);
                    },
                )
                .is_ok();
            // Every firing of this net's has ended, so a net not reached is
            // kept by what a function of one still holds.
            if !reached && let Some(kept) = self.step_into(&level.step) {
                kept.ask_and_leave(&deeper, ended);
            }
        }
        first
    }

    /// Asks the cancel of each firing under way in this net,
    /// whose token a function keeps, and in every net inside it, at any
    /// depth, those of the tokens its firings took included, and leaves
    /// them so, for the first call that lands once the token is let go to
    /// end ([`Flight::is_left`]): nothing here changes meanwhile
    /// (`nets-inside-nets.md` 20). An async function of one is stopped now.
    /// One out of a limit, or whose function has returned, is not
    /// asked, and fails by that limit, or lands, then. Each asked,
    /// here or by a cancel before, goes into `ended`, a net's own first in
    /// the order launched, `way` the way down to this net.
    fn ask_and_leave(&self, way: &[Level], ended: &mut Vec<Firing>) {
        if !self.summary().is_under_way() {
            return;
        }
        let mut own: Vec<(TransitionId, &Flight)> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                let transition = TransitionId::of(self.family(), index);
                slot.flights.iter().map(move |flight| (transition, flight))
            })
            .filter(|(_, flight)| matches!(over(flight), None | Some(Ending::Cancelled)))
            .filter(|(_, flight)| !flight.ends_before_a_cancel())
            .collect();
        own.sort_unstable_by_key(|(_, flight)| flight.id.0);
        for (transition, flight) in own {
            flight.ask_cancel(&self.clock.shared());
            if !flight.is_waiting() && flight.watch.is_async() {
                flight.watch.abandon(true);
            }
            let asked = Firing::own(
                (self.id, self.family()),
                flight.id,
                transition,
                Arc::clone(&flight.end),
            );
            ended.push(along(way, asked));
        }
        self.each_net_within(&mut |step, inner| {
            let deeper: Way = way
                .iter()
                .cloned()
                .chain([Level { step, id: inner.id }])
                .collect();
            inner.ask_and_leave(&deeper, ended);
        });
    }

    /// Ends every firing [`cancel_in_flight`](Net::cancel_in_flight) left
    /// under way in a net an abandoned function keeps, one past its deadline
    /// or its real-time limit there among them, and one whose function has
    /// returned, as cancelled: for a net about to be replaced, in which no later
    /// call lands. Each has its outcome set and its [`Event::Failed`] told to
    /// the observers and to this net's record, as a call that ended it once
    /// the function had returned would tell it, but the kept nets themselves
    /// do not change, since the function may still read them: there the firing
    /// stands under way, its tokens out. So this net is not to be called again.
    ///
    /// Hidden: for the runner crate, at a `reset` or a `load`.
    #[doc(hidden)]
    pub fn end_left(&mut self) {
        self.one_call(|_| false, |net| resume(net.end_left_down()));
    }

    /// [`end_left`](Net::end_left), within its call, in every net inside
    /// this one: the first panic of an observer, kept until all is told.
    fn end_left_down(&mut self) -> Option<crate::observe::Panic> {
        // A firing past its deadline says which function held its net, as it
        // would once that had returned.
        for each in self.abandoned.iter().filter(|each| each.net == self.id) {
            let firing = (each.firing, each.transition);
            self.lets_go(each.held.iter().copied(), firing, Some(each.kind));
        }
        let mut first = None;
        for level in self.nets_to_cancel() {
            let within = self.within_way(
                std::slice::from_ref(&level),
                |inner: &mut Net, _: &[Level]| inner.end_left_down(),
            );
            let panicked = match within {
                Ok(panicked) => panicked,
                Err(_) => {
                    let mut told = None;
                    let lifted = self
                        .step_into(&level.step)
                        .map(|kept| kept.tell_left_ended(&mut told))
                        .unwrap_or_default();
                    let ((), lifting) = self.keeping_panics(|net| net.lift_in(lifted, &level));
                    told.or(lifting)
                }
            };
            first = first.or(panicked);
        }
        first
    }

    /// Ends each firing under way in this net, which a function keeps, and
    /// in every net inside it, this net's own first by firing id, changing
    /// nothing here: what the net around lifts of it. A panic of an observer
    /// goes to `first`, where none is there.
    fn tell_left_ended(&self, first: &mut Option<crate::observe::Panic>) -> Lifted {
        let mut lifted = Lifted::default();
        if !self.summary().is_under_way() {
            return lifted;
        }
        let mut own: Vec<(usize, &Flight)> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| slot.flights.iter().map(move |flight| (index, flight)))
            .collect();
        own.sort_unstable_by_key(|(_, flight)| flight.id.0);
        let mut switched_off = Vec::new();
        // What each quantitative place would stand at, as the events tell it.
        let mut quantities = Vec::new();
        for (index, flight) in own {
            let ending = match over(flight) {
                Some(ending) => ending,
                None if flight.is_waiting() => continue,
                None if flight.watch.is_late() => Ending::RanOut,
                None => Ending::Cancelled,
            };
            let running = !flight.is_waiting() && flight.watch.abandon(true);
            let amounts = self.transitions[index].amounts.as_deref();
            let amounts = amounts.zip(flight.moves.as_ref());
            let amounts = amounts.map_or_else(Vec::new, |(amounts, moves)| {
                amounts
                    .of_a_firing(moves)
                    .told_as_failed(&self.places, flight.id, &mut quantities)
            });
            let failed = self.failed_where_it_is(index, flight, (ending, running));
            let transition = TransitionId::of(self.family(), index);
            let said = crate::said::Said::of_failure(
                (&*failed.error, None),
                failed.later.as_deref().map(|later| (later, None)),
                &flight.watch.refused(),
            );
            let event = Event::Failed {
                firing: flight.id,
                transition,
                kind: failed.kind,
                error: failed.error_text(),
                put_back: put_back(flight.consumed.iter().copied(), flight.arcs.iter().copied()),
                abandoned: running,
                amounts,
            };
            let switches = failed.switched_off
                && self.transitions[index].switched_on
                && !switched_off.contains(&index);
            flight.end.ended(Outcome::Failed(failed));
            self.tell_unchanged((event, said.map(Box::new)), &mut lifted, first);
            if switches {
                switched_off.push(index);
                let event = Event::Switched {
                    transition,
                    switched_on: false,
                };
                self.tell_unchanged((event, None), &mut lifted, first);
            }
        }
        self.each_net_within(&mut |step, inner| {
            let level = Level { step, id: inner.id };
            let inside = inner.tell_left_ended(first);
            lifted.wrap_in(inside, &level, |event| {
                let panicked = self.tell_lifted(event);
                *first = first.take().or(panicked);
            });
        });
        lifted
    }

    /// The failure of `flight`, of the transition at `index`, ended as
    /// `ending` says while its net is kept ([`over`]), its function `running`
    /// on or not: as [`end_in_flight`](Net::end_in_flight) words it.
    fn failed_where_it_is(
        &self,
        index: usize,
        flight: &Flight,
        (ending, running): (Ending, bool),
    ) -> FiringFailed {
        let transition = TransitionId::new(index as u32);
        let name = self.transitions[index].name.clone();
        let last_try = match &flight.stage {
            Stage::BetweenTries(between) => Some(Box::new(between.tried.clone())),
            _ => None,
        };
        let (kind, error) = match ending {
            Ending::RanOut => {
                let (kind, error) = flight.watch.ran_out_failure(
                    transition,
                    name.clone(),
                    (running, flight.is_between_tries()),
                );
                (kind, error)
            }
            _ => {
                let became = (!running)
                    .then(|| flight.watch.stopped_by_cancel())
                    .flatten();
                (FailureKind::Cancelled, unlanded(CANCELLED, became, None))
            }
        };
        let mut failed = FiringFailed {
            firing: flight.id,
            transition,
            name: name.into_boxed_str(),
            kind,
            error: Arc::from(error),
            later: last_try,
            path: Vec::new(),
            nested_ids: Vec::new(),
            names: None,
            switched_off: false,
        };
        self.marks_switch(transition, &mut failed);
        failed
    }

    /// The nets one level inside this one with a firing in flight, reserved
    /// or between tries there or below, in walk order.
    fn nets_to_cancel(&self) -> Vec<Level> {
        self.nets_inside(Summary::is_under_way)
    }

    /// The nets one level inside this one whose summary is one `wanted`, in
    /// walk order, of those with a firing under way or a function abandoned
    /// ([`each_at_work`](Net::each_at_work)).
    fn nets_inside(&self, wanted: impl Fn(&Summary) -> bool) -> Vec<Level> {
        let mut inside = Vec::new();
        self.each_at_work(&mut |each, summary| {
            if wanted(summary) {
                inside.push(Level {
                    step: each.step,
                    id: each.net.id,
                });
            }
        });
        inside
    }

    /// Cancels one reserved firing, named as a [`launch`](Net::launch)
    /// names it: the oldest reservation of the transition named, or the
    /// firing named by its id ([`Reservation`]). It fails as each
    /// reservation fails when [`cancel_in_flight`](Net::cancel_in_flight)
    /// cancels it: [cancelled](FailureKind::Cancelled), its tokens back
    /// where they stood with their ids, the room it held free, counted
    /// failed, its [`Event::Failed`] told. Hands back the firing, its
    /// [`outcome`](Firing::outcome) set. It works whether the transition is
    /// switched on or off; a firing in flight is not cancelled this way.
    /// Like a launch, it first lands what has returned and fails what is out
    /// of time, in this net and every net inside it, and launches the tries
    /// due here ([`catch_up`](Net::catch_up)).
    ///
    /// ```
    /// use petritype::{FailureKind, Lent, NetBuilder, NetError, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [7]);
    /// let approve = b
    ///     .transition("Approve", (TakeArc::new(inbox).named("n"),), (out.named("out"),), |n: Lent<u32>| (*n,))
    ///     .waits_for_launch()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let reserved = net.fire(approve)?.expect("named");
    /// net.switch_off(approve)?;
    /// assert_eq!(net.cancel(reserved.id())?, reserved);
    /// let failure = reserved.outcome().and_then(|outcome| outcome.failure()).expect("failed");
    /// assert_eq!(failure.kind, FailureKind::Cancelled);
    /// assert_eq!(net.count(inbox.id()), 1, "its token is back");
    /// assert!(matches!(net.cancel(approve), Err(NetError::NotReserved(_))));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Refused as a launch is for naming what it cancels, the first that
    /// applies, nothing cancelled:
    /// [`NetError::UnknownTransition`], then [`NetError::NotReserved`] when
    /// nothing named is reserved. Before either, and as any call that lands,
    /// [`NetError::ThreadUnavailable`] for a try due anywhere in the tree
    /// that the system refuses a thread ([`catch_up`](Net::catch_up)). A
    /// firing whose later try it launched and that failed is told beside the
    /// refusal by [`failed_beside_call_error`](Net::failed_beside_call_error).
    pub fn cancel(&mut self, reserved: impl Into<Reservation>) -> Result<Firing, NetError> {
        let reserved = reserved.into();
        self.one_call(Result::is_err, |net| {
            net.landing_where_it_fails(|net, launched| net.catch_up_and_cancel(reserved, launched))
        })
    }

    /// [`cancel`](Net::cancel), within its call, each firing whose later try
    /// it launches added to `launched`.
    fn catch_up_and_cancel(
        &mut self,
        reserved: Reservation,
        launched: &mut Vec<Firing>,
    ) -> Result<Firing, NetError> {
        self.land_and_launch_due(launched)?;
        if let Reservation::Oldest(transition) = reserved
            && !self.knows(transition)
        {
            return Err(NetError::UnknownTransition { transition });
        }
        // A firing between tries is cancelled by its id too.
        if let Reservation::Firing(firing) = reserved
            && let Some(between) = self.firing_between_tries(firing)
        {
            return Ok(self.cancel_named(firing, between.transition));
        }
        let (transition, id) = self
            .reserved_named(reserved)
            .map_err(|refused| NotReserved {
                cancel: true,
                ..refused
            })?;
        Ok(self.cancel_named(id, transition))
    }

    /// Cancels firing `id` of `transition`, reserved or between tries, which
    /// a [`cancel`](Net::cancel) names: that call's own change
    /// ([`take_own_change`](Net::take_own_change)).
    fn cancel_named(&mut self, id: FiringId, transition: TransitionId) -> Firing {
        if let Some(flight) = self.transitions[transition.0 as usize].flight(id) {
            let named = Firing::own(
                (self.id, self.family()),
                id,
                transition,
                Arc::clone(&flight.end),
            );
            self.own_change.cancels(named);
        }
        self.keys_due.is_at(Some(Part::Own));
        self.end_flight(id, transition, Ending::Cancelled)
    }

    /// Cancels every firing reserved in this net and in every net resting
    /// inside it, at any depth, as [`cancel`](Net::cancel) cancels one: this
    /// net's own first, in the order of their ids, then each net inside in
    /// walk order (places in declaration order, a subnet at its place, a
    /// place's tokens oldest first, a token's nets in order), each with
    /// everything inside it before the next. The nets inside are looked at
    /// once this net's own are cancelled, so that a carrier a reservation
    /// put back is looked into too. A net whose kept summary counts nothing
    /// reserved is not looked into, a token a firing reads is passed over,
    /// and a firing in flight is left as it is. What each net inside tells
    /// is lifted into the net around it, as a deep step lifts it. The first
    /// panic of an observer is handed back, kept until all is cancelled.
    pub(crate) fn cancel_reserved_deep(&mut self) -> Option<crate::observe::Panic> {
        if self.summary().waiting() == 0 {
            return None;
        }
        let mut own: Vec<(FiringId, TransitionId)> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .filter(|flight| flight.is_waiting())
                    .map(move |flight| (flight.id, TransitionId::new(index as u32)))
            })
            .collect();
        own.sort_unstable_by_key(|&(id, _)| id.0);
        let several = own.len() > 1;
        let cancel = |net: &mut Net| {
            for (id, transition) in own {
                net.end_flight(id, transition, Ending::Cancelled);
            }
        };
        let ((), mut first) = self.keeping_panics(|net| {
            if several {
                net.one_change(cancel);
            } else {
                cancel(net);
            }
        });
        if !self.holds_nets {
            return first;
        }
        for index in 0..self.places.len() {
            let place = PlaceId(index as u32);
            // A window's tokens are its subnet's, and found there.
            if self.places[index].meta.window.is_some() {
                continue;
            }
            if self.places[index].subnet.is_some() {
                let lent = self.observation.lend(|| PathStep::Subnet { place });
                // One that a firing reads whole is not changed under it.
                let Some(subnet) = self.places[index].subnet_net_mut() else {
                    continue;
                };
                if subnet.summary().waiting() == 0 {
                    continue;
                }
                subnet.set_lent(lent);
                let (kept, panicked) =
                    subnet.joined(|net| net.keeping_panics(Net::cancel_reserved_deep));
                subnet.set_lent(None);
                let (id, lifted) = (subnet.id, subnet.take_lifted());
                first = first.or(kept).or(panicked);
                self.lift_subnet(place, id, lifted);
                continue;
            }
            let Some(nested) = self.places[index].meta.nested else {
                continue;
            };
            for at in 0..self.places[index].tokens.len() {
                let token = self.places[index].tokens[at].0;
                let mut lifted = Vec::new();
                let slot = &mut self.places[index];
                // A token a firing reads is not changed under it.
                let Some(value) = exclusive(slot.tokens.value_mut(at)) else {
                    continue;
                };
                for (name, inner) in (nested.nets_mut)(value) {
                    if inner.summary().waiting() == 0 {
                        continue;
                    }
                    inner.set_lent(self.observation.lend(|| PathStep::Token {
                        place,
                        token,
                        net: name.to_owned(),
                    }));
                    let (kept, panicked) =
                        inner.joined(|net| net.keeping_panics(Net::cancel_reserved_deep));
                    inner.set_lent(None);
                    first = first.or(kept).or(panicked);
                    lifted.push((name.to_owned(), inner.id, inner.take_lifted()));
                }
                for (name, id, lifted) in lifted {
                    let (told, panicked) =
                        self.keeping_panics(|net| net.lift_token(place, token, name, id, lifted));
                    first = first.or(told).or(panicked);
                }
            }
        }
        first
    }

    /// Cancels this net's own firings in flight, in the order of their ids,
    /// several [one change](Net::one_change).
    fn cancel_own(&mut self) -> Vec<Firing> {
        let mut flights: Vec<(FiringId, TransitionId)> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .map(move |flight| (flight.id, TransitionId::new(index as u32)))
            })
            .collect();
        flights.sort_unstable_by_key(|&(id, _)| id.0);
        let several = flights.len() > 1;
        let cancel = |net: &mut Net| -> Vec<Firing> {
            flights
                .into_iter()
                .map(|(id, transition)| net.end_flight(id, transition, Ending::Cancelled))
                .collect()
        };
        if several {
            self.one_change(cancel)
        } else {
            cancel(self)
        }
    }

    /// For a driver whose firing `firing` has run out of a limit: ends it
    /// as out of time if it is in flight and its transition function has
    /// not returned in time, with whatever else this net finds ended.
    /// `Some(Some(failure))` when it ended now, `Some(None)` when it is in
    /// flight and not ended, its function having returned in time, and
    /// `None` when it is not in flight here.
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
    /// forgets those of other nets that have; and frees what a thread done
    /// with a failed firing kept in use ([`Unreleased`]). Within a landing,
    /// one that had returned as it `began`.
    fn tell_returned(&mut self, began: Option<&LandingBegan>) {
        self.elsewhere.retain(|other| !other.watch.released());
        self.let_go_released();
        self.let_go_loaned();
        let has_returned = |each: &AbandonedFunction| match began {
            Some(began) => each.watch.released_by(began),
            None => each.watch.released(),
        };
        if !self.abandoned.iter().any(has_returned) {
            return;
        }
        let (mut returned, running): (Vec<_>, Vec<_>) = std::mem::take(&mut self.abandoned)
            .into_iter()
            .partition(has_returned);
        self.abandoned = running;
        self.kept.forget_summary();
        for each in returned.iter().filter(|each| each.net == self.id) {
            let firing = (each.firing, each.transition);
            self.lets_go(each.held.iter().copied(), firing, Some(each.kind));
        }
        // Every one that has returned is counted out before the first is
        // told, as it leaves the list.
        for each in &mut returned {
            if each.counted.take().is_some() {
                self.share_given_back();
            }
        }
        for AbandonedFunction {
            firing,
            transition,
            net,
            held,
            shares,
            watch,
            ..
        } in returned
        {
            // The tokens it held are free from here, and no sooner.
            drop(shares);
            self.freed(&held);
            // What its late error said goes beside it, for a caller that
            // names nets its own way.
            self.emit_said(|| {
                (
                    Event::FunctionReturned {
                        firing,
                        transition,
                        net,
                        error: watch.late_error(),
                    },
                    watch.late_said(),
                )
            });
        }
    }

    /// Tells the return of every function abandoned in a net inside this
    /// one, at any depth, that has returned, in that net
    /// ([`tell_returned`](Net::tell_returned)), what each net logged lifted
    /// into the net around it on the way back up: what a call that lands
    /// deep records before it judges the thread limit, so that a
    /// share no call inside would free is free. A net in a driven place is
    /// told as any is; one in a token a firing reads or took is passed
    /// over, its net held.
    pub(crate) fn tell_returned_within(&mut self) {
        let mut returned = Vec::new();
        self.each_at_work(&mut |inside, summary| {
            if summary.abandoned.iter().any(|each| each.watch.released()) {
                returned.push(Level {
                    step: inside.step,
                    id: inside.net.id,
                });
            }
        });
        for level in returned {
            let _ = self.within_way(std::slice::from_ref(&level), |inner: &mut Net, _: &[_]| {
                inner.tell_returned(None);
                inner.tell_returned_within();
            });
        }
    }

    /// Lists the function of the firing `firing` of `transition`, which
    /// has not returned, as abandoned, with the net's share of each token it
    /// reads: the tokens stay in use, and a function on a thread counts
    /// against its tree's thread limit, until the net tells it returned
    /// ([`tell_returned`](Net::tell_returned)), and not as its thread lets go.
    pub(crate) fn abandon(
        &mut self,
        (firing, transition, kind, launched_at): (FiringId, TransitionId, FailureKind, SystemTime),
        watch: Arc<FunctionWatch>,
        (reading, shares): (Vec<(PlaceId, TokenId)>, Vec<ErasedToken>),
    ) {
        let waited_for = self.transitions[transition.0 as usize].switches_off_when_failed();
        let counted = self.count_call(transition, firing, true);
        self.abandoned.push(AbandonedFunction {
            firing,
            transition: TransitionId::of(self.family(), transition.0 as usize),
            net: self.id,
            waited_for,
            counted,
            name: self.transition_name(transition),
            kind,
            launched_at,
            watch,
            held: reading,
            shares,
        });
    }

    /// What the net does with its own share of each token a failed firing
    /// held, `reading` and `shares`, when its function does not run on:
    /// lets go of them, unless the firing is `away`, its result not handed
    /// back, and its transition function's thread may still hold shares of
    /// its own, out of the net's sight. Then it keeps them, with the tokens
    /// the failure puts back ([`keep_put_back`](Net::keep_put_back)), until
    /// it finds that thread done with the firing: the tokens come free at a
    /// call on the net, as an abandoned function's do, and never as that
    /// thread lets go.
    pub(crate) fn let_go_unless_held(
        &mut self,
        (firing, transition): (FiringId, TransitionId),
        watch: Arc<FunctionWatch>,
        away: bool,
        (reading, shares): (Vec<(PlaceId, TokenId)>, Vec<ErasedToken>),
    ) -> HeldBy {
        if away && watch.held_by_thread() {
            self.unreleased.push(Unreleased {
                firing,
                transition,
                watch,
                held: reading,
                shares,
            });
            self.kept.forget_summary();
            return HeldBy::Thread;
        }
        drop(shares);
        self.freed(&reading);
        HeldBy::Nothing
    }

    /// Lets go of what the net kept for each failed firing whose transition
    /// function's thread it finds done with it, in the order they failed:
    /// the tokens it held are free from here, and no sooner. Nothing is
    /// told, as no function ran on.
    fn let_go_released(&mut self) {
        if self.unreleased.iter().all(|each| !each.watch.released()) {
            return;
        }
        let (done, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.unreleased)
            .into_iter()
            .partition(|each| each.watch.released());
        self.unreleased = waiting;
        self.observation.freed_untold();
        for Unreleased { held, shares, .. } in done {
            drop(shares);
            self.freed(&held);
        }
    }

    /// Watches the loans of the try `watch` watches, of `firing` of
    /// `transition`, while any is still out,
    /// the net being done with the try, with the net's own share of each
    /// token of `held` it took or read that is still in the net: the tokens
    /// stay in use until the net finds the last loan dropped
    /// ([`let_go_loaned`](Net::let_go_loaned)), and never as it is dropped,
    /// as for a thread not yet done with a firing. A try that handed out no
    /// loan, or whose loans are all back, is not watched.
    pub(crate) fn watch_loans(
        &mut self,
        (firing, transition): (FiringId, TransitionId),
        watch: &Arc<FunctionWatch>,
        held: Vec<(PlaceId, TokenId)>,
    ) {
        if watch.loans_out() == 0 {
            return;
        }
        let shares = held
            .iter()
            .filter_map(|&(place, token)| {
                let slot = arc_slot(&self.places, place)?;
                match slot.position(token) {
                    Some(at) => Some(Arc::clone(&slot.tokens[at].1)),
                    None => slot
                        .taken
                        .iter()
                        .find(|taken| taken.token == token)
                        .map(|taken| Arc::clone(&taken.value)),
                }
            })
            .collect();
        self.loaned.push(crate::transition::Loaned {
            firing,
            transition,
            watch: Arc::clone(watch),
            held,
            shares,
        });
        self.kept.forget_summary();
    }

    /// Lets go of what the net kept for each try whose loans are now all
    /// back: the tokens are free from here, and no sooner. Asked by a call
    /// that lands, and by one that lends a net inside, which could find
    /// nothing out of this net.
    pub(crate) fn let_go_loaned(&mut self) {
        if self.loaned.iter().all(|each| each.watch.loans_out() > 0) {
            return;
        }
        let (back, out): (Vec<_>, Vec<_>) = std::mem::take(&mut self.loaned)
            .into_iter()
            .partition(|each| each.watch.loans_out() == 0);
        self.loaned = out;
        self.observation.freed_untold();
        for crate::transition::Loaned { held, shares, .. } in back {
            drop(shares);
            self.freed(&held);
        }
    }

    /// Adds to what still holds the tokens of `firing`, `held_by` or any
    /// earlier try of `firing` whose function or thread has not yet let go,
    /// the net's share of each token it took, `held`, now put back: it stays
    /// in use, as the function may still read it, or its thread still holds
    /// a share, until the net finds the function returned or the thread done.
    pub(crate) fn keep_put_back(
        &mut self,
        firing: FiringId,
        held_by: HeldBy,
        held: &[(PlaceId, TokenId)],
    ) {
        let own = self.id;
        let keep_abandoned = held_by == HeldBy::Function
            || self
                .abandoned
                .iter()
                .any(|each| each.firing == firing && each.net == own);
        let keep_unreleased =
            held_by == HeldBy::Thread || self.unreleased.iter().any(|each| each.firing == firing);
        if !keep_abandoned && !keep_unreleased {
            return;
        }
        let shares: Vec<((PlaceId, TokenId), ErasedToken)> = held
            .iter()
            .filter_map(|&(place, token)| {
                let slot = slot_of(&self.places, place)?;
                let at = slot.position(token)?;
                Some(((place, token), Arc::clone(&slot.tokens[at].1)))
            })
            .collect();
        if keep_abandoned {
            for each in self
                .abandoned
                .iter_mut()
                .filter(|each| each.firing == firing && each.net == own)
            {
                for &(token, ref share) in &shares {
                    each.held.push(token);
                    each.shares.push(Arc::clone(share));
                }
            }
        }
        if keep_unreleased {
            for each in self
                .unreleased
                .iter_mut()
                .filter(|each| each.firing == firing)
            {
                for &(token, ref share) in &shares {
                    each.held.push(token);
                    each.shares.push(Arc::clone(share));
                }
            }
        }
    }

    /// Marks what each token of `held`, free again now that its shares are let go of,
    /// reaches; and where one was a subnet read whole, puts back what waited at its ports
    /// for that, once nothing else reads it.
    pub(crate) fn freed(&mut self, held: &[(PlaceId, TokenId)]) {
        for &(place, _) in held {
            self.touch(place);
        }
        if held
            .iter()
            .any(|&(_, token)| crate::place::is_whole_subnet(token))
        {
            self.put_back_what_waits();
        }
    }

    /// The functions the engine abandoned in this net's own firings, which
    /// had not returned when the net last looked, in the order they were
    /// abandoned. While any function abandoned in this net, in a net
    /// inside it, or in a net around it that lent it by a scope still
    /// runs, the net launches nothing
    /// ([`FunctionStillRunning`](crate::FunctionStillRunning)). Each is
    /// dropped from the list, and [`Event::FunctionReturned`] logged, at
    /// the first call that launches, lands, waits or cancels after the
    /// function returned, of this net or of a net around it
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
    /// `before`, that have not returned, so that the net still launches
    /// nothing until they return: for a program that replaces its net by
    /// one rebuilt from the same recipe, as a runner does at a reset, which
    /// does not lift the refusal. Call it beside
    /// [`continue_firing_ids`](Net::continue_firing_ids), after
    /// [`cancel_in_flight`](Net::cancel_in_flight) of `before`.
    ///
    /// The function of a firing still in flight in `before`, at any depth,
    /// whose transition function has not returned is taken on as abandoned
    /// too, so that a program that replaces its net without cancelling
    /// first still launches nothing until it returns.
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
                // A reserved firing has no function to take on, nor one
                // between tries, whose last try's is listed as abandoned.
                slot.flights.iter().filter_map(move |flight| {
                    if flight.is_between_tries() {
                        return None;
                    }
                    Some(AbandonedFunction {
                        firing: flight.id,
                        transition: TransitionId::of(before.family(), index),
                        net: before.id,
                        waited_for: slot.switches_off_when_failed(),
                        counted: None,
                        name: slot.name.clone(),
                        kind: FailureKind::Cancelled,
                        launched_at: flight.launched_at()?,
                        watch: Arc::clone(&flight.watch),
                        held: Vec::new(),
                        shares: Vec::new(),
                    })
                    .map(|each| (each, slot.needs_thread().then(|| slot.share())))
                })
            });
        let own = before
            .abandoned
            .iter()
            .map(|each| {
                let carried = AbandonedFunction {
                    firing: each.firing,
                    transition: each.transition,
                    net: each.net,
                    waited_for: each.waited_for,
                    counted: None,
                    name: each.name.clone(),
                    kind: each.kind,
                    launched_at: each.launched_at,
                    watch: Arc::clone(&each.watch),
                    // Its tokens were the old marking's.
                    held: Vec::new(),
                    shares: Vec::new(),
                };
                (carried, each.counted.as_ref().map(Counted::per_thread))
            })
            .chain(in_flight)
            .filter(|(each, _)| !each.watch.released());
        // Each counts in this net's tree from now, as its own.
        let tree = self.clock.shared();
        self.abandoned
            .extend(own.map(|(each, per_thread)| AbandonedFunction {
                counted: per_thread.map(|per_thread| {
                    let call = crate::thread_limit::Call {
                        per_thread,
                        firing: each.firing,
                        transition: each.transition,
                        name: each.name.clone(),
                        net: before.display_name(),
                        stands: self.clock.stands(),
                        abandoned: true,
                        cancel_asked: false,
                    };
                    Counted::new(&tree, call)
                }),
                ..each
            }));
        let mut deeper = Vec::new();
        before.abandoned_within(&mut deeper);
        before.in_flight_within(&mut deeper);
        self.elsewhere
            .extend(before.elsewhere.iter().cloned().chain(deeper));
        self.elsewhere.retain(|other| !other.watch.released());
        self.kept.forget_summary();
        self.observation.quiescence_untold();
        self.each_own_watch(&mut |watch, taken_on| {
            if taken_on {
                watch.enter(&tree);
            }
        });
        if self.wake.is_some() {
            self.spread_wake();
        }
    }

    /// Every firing in flight in a net inside this one, at any depth, whose
    /// transition function has not returned, appended to `out` as a
    /// function that would be abandoned with it, each named in its own net.
    fn in_flight_within(&self, out: &mut Vec<Elsewhere>) {
        self.each_net_within(&mut |_, inner| {
            for (index, slot) in inner.transitions.iter().enumerate() {
                for flight in slot
                    .flights
                    .iter()
                    .filter(|flight| !flight.is_between_tries() && !flight.watch.returned())
                {
                    out.push(Elsewhere {
                        firing: flight.id,
                        transition: TransitionId::of(inner.family(), index),
                        name: slot.name.clone(),
                        watch: Arc::clone(&flight.watch),
                        waited_for: slot.switches_off_when_failed(),
                        // As the net it is replaced by lists its own.
                        kind: FailureKind::Cancelled,
                        stands: None,
                    });
                }
            }
            inner.in_flight_within(out);
        });
    }

    /// The first function the engine abandoned that keeps this net from
    /// launching, if one has not returned: one of this net's own, of a net
    /// inside it at any depth, of a net around it that lent it by a
    /// scope, or of a net it replaced
    /// ([`continue_abandoned`](Net::continue_abandoned)). Until each
    /// returns, every launch here and in every net inside this one is
    /// refused with it. A read: it changes nothing, so a function that has
    /// returned is not listed here, though the net logs its return only at
    /// its next call that launches, lands, waits or cancels.
    pub fn function_still_running(&self) -> Option<FunctionStillRunning> {
        self.refuse_while_abandoned().err()
    }

    /// The first function the engine abandoned that keeps this net from
    /// launching ([`function_still_running`](Net::function_still_running))
    /// and whose transition is not
    /// [switched off when its firing fails](crate::TransitionBuilder::switched_off_when_failed):
    /// what a run that needs to launch here ends with. `None` where none
    /// is: a function whose transition is so declared, a run waits for.
    pub fn function_ending_runs(&self) -> Option<FunctionStillRunning> {
        match self.run_blocked() {
            Some(Err(refused)) => Some(refused),
            _ => None,
        }
    }

    /// What a run does where a function the engine abandoned keeps this
    /// net from launching: `None` where none does; the watch of each that
    /// does, whose returns it waits for, where each belongs to a
    /// transition that resolves to `switched_off_when_failed`; otherwise the
    /// refusal naming every one that does not, with which the run ends: this
    /// net's own first, then those of nets around it or it replaced, then
    /// those of the nets inside it in walk order, as the Python library
    /// lists them.
    pub(crate) fn run_blocked(
        &self,
    ) -> Option<Result<Vec<Arc<FunctionWatch>>, FunctionStillRunning>> {
        let summary = self.summary();
        let others = self.abandoned_elsewhere(&summary);
        let within: Vec<&crate::summary::StillRunning> = summary
            .abandoned
            .iter()
            .filter(|each| each.path.is_empty() || !each.watch.released())
            .collect();
        if others.is_empty() && within.is_empty() {
            return None;
        }
        let inside = |each: &&&crate::summary::StillRunning| !each.path.is_empty();
        let of_within = |each: &crate::summary::StillRunning| FunctionStillRunning {
            firing: each.firing,
            transition: each.transition,
            name: each.name.clone(),
            names: self.way_names(&each.path),
            path: each.path.clone(),
            around: false,
            also: Vec::new(),
            kind: each.kind,
        };
        let mut ending: Vec<FunctionStillRunning> = within
            .iter()
            .filter(|each| !inside(each) && !each.waited_for)
            .map(|each| of_within(each))
            .chain(
                others
                    .iter()
                    .filter(|other| !other.waited_for)
                    .map(|other| FunctionStillRunning {
                        firing: other.firing,
                        transition: other.transition,
                        name: other.name.clone(),
                        path: Vec::new(),
                        around: true,
                        names: None,
                        also: Vec::new(),
                        kind: other.kind,
                    }),
            )
            .chain(
                within
                    .iter()
                    .filter(|each| inside(each) && !each.waited_for)
                    .map(|each| of_within(each)),
            )
            .collect();
        if !ending.is_empty() {
            let mut first = ending.remove(0);
            first.also = ending;
            return Some(Err(first));
        }
        Some(Ok(others
            .iter()
            .map(|other| Arc::clone(&other.watch))
            .chain(within.iter().map(|each| Arc::clone(&each.watch)))
            .collect()))
    }

    /// Refuses a launch, here or in any net inside this one, while a
    /// function the engine abandoned has not returned: one of a net around
    /// this one that lent it or of a net it replaced, or one of this net's
    /// own or of a net inside it. The first one found is named.
    pub(crate) fn refuse_while_abandoned(&self) -> Result<(), FunctionStillRunning> {
        let summary = self.summary();
        if let Some(other) = self.abandoned_elsewhere(&summary).first() {
            return Err(FunctionStillRunning {
                firing: other.firing,
                transition: other.transition,
                name: other.name.clone(),
                path: Vec::new(),
                around: true,
                names: None,
                also: Vec::new(),
                kind: other.kind,
            });
        }
        match self.still_running_within() {
            Some(mut refusal) => {
                refusal.names = self.way_names(&refusal.path);
                Err(refusal)
            }
            None => Ok(()),
        }
    }

    /// Every function abandoned in a net this one replaced
    /// ([`continue_abandoned`](Net::continue_abandoned)), or in a net around
    /// it that lent it by a scope, that has not let go of its thread: those
    /// of the scope's list that are not of this net or a net inside it,
    /// which `within`, this net's summary, holds and names from here.
    pub(crate) fn abandoned_elsewhere(&self, within: &crate::summary::Summary) -> Vec<Elsewhere> {
        let around = self.around.as_ref().and_then(std::sync::Weak::upgrade);
        self.elsewhere
            .iter()
            .chain(around.iter().flat_map(|around| around.iter()))
            .filter(|other| !other.watch.released())
            .filter(|other| {
                !within
                    .abandoned
                    .iter()
                    .any(|each| Arc::ptr_eq(&each.watch, &other.watch))
            })
            .cloned()
            .collect()
    }

    /// The first function abandoned in this net's own firings, or in a net
    /// inside it at any depth, that has not returned, named from here.
    fn still_running_within(&self) -> Option<FunctionStillRunning> {
        self.summary().still_running()
    }

    /// Every function abandoned in a net inside this one, at any depth,
    /// that has not returned, appended to `out`, each named in its own net.
    fn abandoned_within(&self, out: &mut Vec<Elsewhere>) {
        self.each_net_within(&mut |_, inner| {
            out.extend(
                inner
                    .abandoned
                    .iter()
                    .filter(|each| !each.watch.released())
                    .map(|each| Elsewhere {
                        firing: each.firing,
                        transition: each.transition,
                        name: each.name.clone(),
                        watch: Arc::clone(&each.watch),
                        waited_for: each.waited_for,
                        kind: each.kind,
                        stands: None,
                    }),
            );
            inner.abandoned_within(out);
        });
    }

    /// Every function abandoned that keeps this net from launching and still
    /// runs: its own, those of the nets inside it, of a net around it that
    /// lent it and of a net it replaced. What a scope lends the nets inside
    /// it with.
    ///
    /// Those here and inside are read from the net's summary, which every
    /// change of one forgets, so nets that have not changed since are not
    /// walked into.
    pub(crate) fn abandoned_everywhere(&self) -> Vec<Elsewhere> {
        let summary = self.summary();
        let mut out: Vec<Elsewhere> = summary
            .abandoned
            .iter()
            .filter(|each| !each.watch.released())
            .map(|each| Elsewhere {
                firing: each.firing,
                transition: each.transition,
                name: each.name.clone(),
                watch: Arc::clone(&each.watch),
                waited_for: each.waited_for,
                kind: each.kind,
                stands: Some(self.stands_along(&each.path)),
            })
            .collect();
        out.extend(self.abandoned_elsewhere(&summary));
        out
    }

    /// Calls `visit` with every net one level inside this one, each with
    /// the step that leads to it: the nets of every token of every place
    /// that holds nets, driven places and tokens firings in flight took
    /// included, and the subnet of every subnet place.
    pub(crate) fn each_net_within(&self, visit: &mut dyn FnMut(PathStep, &Net)) {
        if !self.holds_nets {
            return;
        }
        for (index, slot) in self.places.iter().enumerate() {
            let place = PlaceId(index as u32);
            if let Some(subnet) = &slot.subnet {
                visit(PathStep::Subnet { place }, subnet.net());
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
/// `Cancelled`. The net notices at its next call that launches, lands,
/// waits or cancels: the tokens the firing took go back where they were,
/// with their ids, a `Failed` is logged, the firing counts as failed, and
/// its transition is free. Until then every read, write, load and setting
/// still has it in flight. (A `Firing` that `fire` hands back is a handle:
/// dropping it leaves the firing to land.)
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
        Outcome, PlaceId, PlaceRef, PlacedToken, ReadArc, SubnetRef, TakeArc, TokenId,
        TransitionId,
    };

    /// The calls that land look for a firing a cancel left only while one
    /// waits in the tree: its clock says so from the cancel until the last of
    /// them has ended, and again once a later cancel leaves one. `Hold` takes
    /// a desk, in which `Sign` is reserved, and its function waits: two at
    /// once, of which either may be let go first.
    #[test]
    fn the_tree_looks_for_what_a_cancel_left_only_while_one_waits() {
        let desk = || {
            let mut b = NetBuilder::new();
            b.exposed();
            let forms = b.place::<u32>("Forms");
            b.seed(forms, [1]);
            let take = (TakeArc::new(forms).named("form"),);
            b.transition("Sign", take, (), |_: Lent<u32>| {})
                .waits_for_launch()
                .inline();
            b.build().expect("a desk")
        };
        let mut b = NetBuilder::new();
        b.exposed();
        let desks = b.place_nested::<Net>("Desks");
        b.autonomous(desks, false);
        b.seed(desks, [desk(), desk()]);
        let (starts, started) = mpsc::channel();
        let (go, goes) = mpsc::channel::<()>();
        let goes = std::sync::Mutex::new(goes);
        let hold = b
            .transition(
                "Hold",
                (TakeArc::new(desks).named("desk"),),
                (desks.named("back").passing_on("desk"),),
                move |desk: Lent<Net>| {
                    starts.send(()).expect("the test listens");
                    goes.lock().expect("one at a time").recv().expect("let go");
                    (desk.pass_on(),)
                },
            )
            .auto_concurrency(2)
            .id();
        let mut net = b.build().expect("an office");
        let (returns, returned) = mpsc::channel();
        net.wake_on_return(move || {
            let _ = returns.send(());
        });
        let looks = |net: &Net| net.clock.shared().cancel_asked();
        for round in 0..2 {
            assert!(!looks(&net), "round {round}: none has been left");
            let tokens: Vec<TokenId> = net.tokens(desks.id()).map(|(token, _)| token).collect();
            for token in tokens {
                net.nested_scope(desks.id(), token, |nets| {
                    let sign = nets[0].1.transition_named("Sign").expect("Sign");
                    nets[0].1.fire(sign).expect("reserved");
                })
                .expect("nothing holds it");
            }
            for _ in 0..2 {
                net.fire(hold).expect("it launches");
                started.recv().expect("it starts");
            }
            assert_eq!(net.cancel_in_flight().len(), 4, "each Hold and each Sign");
            assert!(looks(&net), "round {round}: two wait");
            assert_eq!(net.cancel_in_flight().len(), 2, "asked again");
            for left in [1, 0] {
                go.send(()).expect("it listens");
                returned.recv().expect("it returns");
                assert!(looks(&net), "round {round}: no call has looked");
                net.catch_up_deep().expect("nothing is refused");
                assert_eq!(net.in_flight_summary().reserved, left);
                assert_eq!(looks(&net), left > 0, "round {round}: {left} wait");
            }
        }
    }

    /// `Inbox` holding `1, 2, 3`, a port, and `Copy`, which passes each one
    /// on to `Out`; `Spare` holding one token, and `Other`, which passes it
    /// on to `Out` too; a nested place `Desks` holding one net and a subnet
    /// place `Room`, for the scopes; a control `add` that puts a token in
    /// `Inbox`; and a parameter `rate`.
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
        b.autonomous(desks, false);
        let room = b.subnet_place("Room", NetBuilder::new().build().expect("an empty net"));
        let copy = b
            .transition(
                "Copy",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let other = b
            .transition(
                "Other",
                (TakeArc::new(spare).named("spare"),),
                (out.named("out").passing_on("spare"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        b.control(Control::inject("add", "Add", inbox, |_, _| 4));
        b.param("rate", 1_u32);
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
    fn a_dropped_firing_is_in_flight_until_the_next_call_that_lands() {
        let Fixture {
            mut net,
            inbox,
            copy,
            ..
        } = fixture();
        net.record_events(true);
        let before = ids(&net, inbox.id());
        drop(net.launch_by_hand(copy).expect("enabled"));
        net.drain_events().for_each(drop);

        // Every read still has it in flight, its token taken.
        assert_eq!(net.in_flight(), [copy]);
        assert!(net.is_in_flight(copy));
        assert!(!net.transition_status(copy).unwrap().enabled);
        assert_eq!(values(&net, inbox.id()), [2, 3]);
        assert_eq!(
            net.counts(),
            Counts {
                reserved: 1,
                launched: 1,
                landed: 0,
                failed: 0
            }
        );
        assert_eq!(net.counts().unended(), 1);
        assert!(
            net.transitions()
                .any(|(id, info)| id == copy && info.in_flight)
        );

        // A write notices nothing: the firing is still in flight, its token
        // taken.
        let added = net.put(inbox, 4);
        assert_eq!(net.in_flight(), [copy], "a write notices nothing");
        assert_eq!(values(&net, inbox.id()), [2, 3, 4]);
        assert_eq!(net.counts().failed, 0);
        let events: Vec<Event> = net.drain_events().collect();
        assert!(
            matches!(&events[..], [Event::Added { token, .. }] if *token == added),
            "only what the write did: {events:?}"
        );

        // The next call that lands ends it: the token is back where it was,
        // with its id, ahead of the new.
        assert_eq!(net.catch_up().unwrap().len(), 1);
        assert!(net.in_flight().is_empty());
        assert!(
            net.transition_status(copy).unwrap().enabled,
            "its transition is free"
        );
        assert_eq!(values(&net, inbox.id()), [1, 2, 3, 4]);
        let mut expected = before.clone();
        expected.push(added);
        assert_eq!(ids(&net, inbox.id()), expected);
        let counts = Counts {
            reserved: 1,
            launched: 1,
            landed: 0,
            failed: 1,
        };
        assert_eq!(net.counts(), counts);
        assert_eq!(net.transition_counts(copy), counts);
        assert_eq!(net.counts().unended(), 0);

        let events: Vec<Event> = net.drain_events().collect();
        assert!(
            matches!(
                &events[..],
                [
                    Event::Failed { firing, transition, kind: FailureKind::Cancelled, error, .. },
                ] if *firing == FiringId::new(1)
                    && *transition == copy
                    && error == "the firing was dropped before it landed"
            ),
            "{events:?}"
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
                reserved: 2,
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
        let completed = net.launch_by_hand(copy).expect("enabled").run();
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
                reserved: 2,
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
        net.launch_by_hand(copy)
            .expect("enabled")
            .start(move |completed| done.send(completed).expect("the test listens"));
        drop(came.recv().expect("the function returns"));
        net.catch_up().unwrap();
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

    /// Each call that launches, lands, waits or cancels, made after a
    /// firing was dropped, ends it first: its `Failed` is the first event
    /// the call logs. `land` is handed `Other`'s firing, launched by hand
    /// before the drop, and `wait` `Other`'s firing, ended before the drop.
    /// A cancel that is refused, nothing being reserved, ends it all the
    /// same.
    #[test]
    fn every_call_that_launches_lands_waits_or_cancels_ends_a_dropped_firing_first() {
        type Call = fn(&mut Fixture, Option<Launched>, Option<Firing>);
        let calls: Vec<(&str, Call)> = vec![
            ("launch", |f, _, _| {
                let firing = f
                    .net
                    .launch_by_hand(f.copy)
                    .expect("free again, so enabled");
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
                let two = Launch {
                    threads: std::num::NonZeroUsize::new(2),
                    wait: false,
                };
                let firings = f.net.step_with(two).expect("steps");
                assert_eq!(firings.len(), 2, "Copy and Other");
                f.net.wait(&firings).expect("its own");
            }),
            ("wait", |f, _, ended| {
                let ended = ended.expect("Other ended");
                f.net.wait(&[ended]).expect("its own");
            }),
            ("catch_up", |f, _, _| {
                f.net.catch_up().unwrap();
            }),
            ("cancel", |f, _, _| {
                assert!(matches!(
                    f.net.cancel(f.other),
                    Err(NetError::NotReserved(_))
                ));
            }),
            ("cancel_in_flight", |f, _, _| {
                f.net.cancel_in_flight();
            }),
            ("apply a fire", |f, _, _| {
                let firing = f
                    .net
                    .apply(Command::fire(f.copy))
                    .expect("free again")
                    .expect("a firing");
                f.net.wait(&[firing]).expect("its own");
            }),
        ];
        for (name, call) in calls {
            let mut f = fixture();
            f.net.record_events(true);
            let other = (name == "land").then(|| f.net.launch_by_hand(f.other).expect("enabled"));
            let ended = (name == "wait").then(|| {
                f.net
                    .fire_with(f.other, Launch::WAIT)
                    .expect("enabled")
                    .expect("named")
            });
            drop(f.net.launch_by_hand(f.copy).expect("enabled"));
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

    /// Every other call notices nothing of a dropped firing: a write, a
    /// command or a press that writes or sets, a setting, and a lend of a
    /// net inside. Each leaves it in flight, its token taken, and logs no
    /// `Failed`; the next call that lands ends it.
    #[test]
    fn no_write_setting_or_lend_ends_a_dropped_firing() {
        type Call = fn(&mut Fixture);
        let calls: Vec<(&str, Call)> = vec![
            ("put", |f| {
                f.net.put(f.inbox, 4);
            }),
            ("try_put", |f| {
                f.net.try_put(f.inbox, 4).expect("a port");
            }),
            ("extend", |f| {
                f.net.extend(f.inbox, [4]);
            }),
            ("try_extend", |f| {
                f.net.try_extend(f.inbox, [4]).expect("a port");
            }),
            ("set_tokens", |f| f.net.set_tokens(f.inbox, [4])),
            ("try_set_tokens", |f| {
                f.net.try_set_tokens(f.inbox, [4]).expect("a port");
            }),
            ("take", |f| {
                assert_eq!(f.net.take(f.inbox, 1), [2], "the oldest left");
            }),
            ("try_take", |f| {
                assert_eq!(f.net.try_take(f.inbox, 1).expect("a port"), [2]);
            }),
            ("remove", |f| {
                let token = ids(&f.net, f.spare.id())[0];
                f.net.remove(f.spare.id(), token).expect("there");
            }),
            ("replace", |f| {
                let token = ids(&f.net, f.spare.id())[0];
                f.net.replace(f.spare, token, 8).expect("there");
            }),
            ("switch_off", |f| {
                f.net.switch_off(f.other).expect("its own");
            }),
            ("set_param", |f| {
                f.net.set_param("rate", 2_u32).expect("declared");
            }),
            ("apply a put", |f| {
                f.net.apply(Command::put(f.inbox, 4)).expect("a port");
            }),
            ("apply a switch", |f| {
                f.net.apply(Command::switch_off(f.other)).expect("its own");
            }),
            ("apply a parameter", |f| {
                f.net
                    .apply(Command::set_param("rate", 2_u32))
                    .expect("declared");
            }),
            ("press", |f| {
                f.net.press("add", Value::None).expect("puts");
            }),
            ("nested_scope", |f| {
                let token = ids(&f.net, f.desks.id())[0];
                f.net
                    .nested_scope(f.desks.id(), token, |_| ())
                    .expect("lends");
            }),
            ("subnet_scope", |f| {
                f.net.subnet_scope(f.room.id(), |_| ()).expect("lends");
            }),
        ];
        for (name, call) in calls {
            let mut f = fixture();
            f.net.record_events(true);
            drop(f.net.launch_by_hand(f.copy).expect("enabled"));
            f.net.drain_events().for_each(drop);

            call(&mut f);

            let events: Vec<Event> = f.net.drain_events().collect();
            assert!(failures(&events).is_empty(), "{name}: {events:?}");
            assert_eq!(f.net.in_flight(), [f.copy], "{name}: still in flight");
            assert_eq!(f.net.counts().failed, 0, "{name}");

            f.net.catch_up().unwrap();
            let events: Vec<Event> = f.net.drain_events().collect();
            assert_eq!(
                failures(&events)
                    .into_iter()
                    .map(|(_, kind, _)| kind)
                    .collect::<Vec<_>>(),
                [FailureKind::Cancelled],
                "{name}: the next call that lands ends it"
            );
            assert!(f.net.in_flight().is_empty(), "{name}");
        }
    }

    /// A run changes the net: a firing dropped before it is ended as the
    /// run begins, in every way of running, so the run fires its
    /// transition, a spent fuse blows as it is about to launch it, and
    /// nothing is left in flight
    /// when the run returns, one dropped by `each_round` included. A
    /// dropped firing fails as cancelled, which stops no run; ended as the
    /// run begins, its failure is told while the run goes, and the run's
    /// summary counts it, as it counts every failure in its tree.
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
                    (out.named("out").passing_on("inbox"),),
                    |n: Lent<u32>| (n.pass_on(),),
                )
                .id();
            (b.build().expect("builds"), inbox, copy)
        }

        for mode in [Mode::Sequential, Mode::Concurrent] {
            let (mut net, inbox, copy) = copier();
            drop(net.launch_by_hand(copy).expect("enabled"));
            let summary = drivers::run(&mut net, mode, Limits::default()).expect("quiesces");
            assert!(summary.quiesced, "{mode:?}");
            assert_eq!(summary.counts.landed, 2, "{mode:?}: both tokens");
            assert_eq!(
                summary.counts.failed, 1,
                "{mode:?}: told as the run began, so counted by it"
            );
            assert_eq!(net.counts().failed, 1, "{mode:?}: the net's");
            assert!(net.in_flight().is_empty(), "{mode:?}");
            assert_eq!(net.count(inbox.id()), 0, "{mode:?}");

            let (mut net, inbox, copy) = copier();
            drop(net.launch_by_hand(copy).expect("enabled"));
            let fuse = Limits {
                error_after_n_firings: Some(0),
                ..Limits::default()
            };
            assert!(
                matches!(
                    drivers::run(&mut net, mode, fuse),
                    Err(DriverError::TooManyFirings { transition, .. }) if transition == copy
                ),
                "{mode:?}: the fuse blows at Copy once its dropped firing is ended"
            );
            assert_eq!(net.count(inbox.id()), 2, "{mode:?}: nothing consumed");

            let (mut net, _, copy) = copier();
            let signal = RunSignal::new();
            drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
                drop(net.launch_by_hand(copy).expect("enabled"));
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
        let first = net.launch_by_hand(other).expect("enabled");
        let second = net.launch_by_hand(copy).expect("enabled");
        drop(second);
        drop(first);
        net.drain_events().for_each(drop);
        net.catch_up().unwrap();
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
                (plates.named("plate").passing_on("order"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .auto_concurrency(2)
            .id();
        let mut net = b.build().expect("a kitchen");
        let kept = net.launch_by_hand(cook).expect("enabled");
        let dropped = net.launch_by_hand(cook).expect("a second cook");
        let dropped_id = dropped.id();
        drop(dropped);
        let ended = net.catch_up().unwrap();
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
        assert_eq!(
            net.transition_status(cook).unwrap().enabling_degree,
            1,
            "its order is back"
        );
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
                (out.named("out").passing_on("notes"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let mut net = b.build().expect("builds");
        net.record_events(true);
        drop(net.launch_by_hand(look).expect("enabled"));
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
                reserved: 1,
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
                (gone.named("gone").passing_on("desk"),),
                |desk: Lent<Net>| (desk.pass_on(),),
            )
            .id();
        let mut net = b.build().expect("builds");
        let token = ids(&net, desks.id())[0];
        drop(net.launch_by_hand(move_desk).expect("enabled"));
        assert!(
            matches!(
                net.nested_scope(desks.id(), token, |_| ()),
                Err(NetError::NoSuchToken { .. })
            ),
            "a lend notices nothing: the token is still taken"
        );
        net.catch_up().unwrap();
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
        drop(net.launch_by_hand(copy).expect("enabled"));
        net.drain_events().for_each(drop);

        let foreign = elsewhere
            .launch_by_hand(elsewhere_copy)
            .expect("enabled")
            .run();
        let refused: LandError = net.land(foreign).expect_err("another net's");
        assert!(
            matches!(refused.error(), NetError::ForeignFiring(_)),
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
                (out.named("out").passing_on("inbox"),),
                move |n: Lent<u32>| {
                    held.pass();
                    (n.pass_on(),)
                },
            )
            .real_time_limit(limit)
            .id();
        let mut net = b.build().expect("one transition");
        net.record_events(true);

        // `run` waits for the transition function until its limit and no
        // longer: the function is held at its gate meanwhile.
        let completed = net.launch_by_hand(work).expect("enabled").run();
        assert!(!completed.succeeded());
        drop(completed);
        let failed = net.catch_up().unwrap();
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

    /// How a function of [`late_shop`] ends.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Ends {
        Errs,
        Panics,
        /// It returns, and its placement function panics.
        Places,
        Returns,
        /// It puts a note where it may not, which is refused, goes on and
        /// returns `Err`; on a thread only.
        WritesThenErrs,
        /// As `WritesThenErrs`, and returns.
        WritesThenReturns,
    }

    /// The real-time limit of [`late_shop`], and the deadline, after the
    /// launch on a clock that moves with real time.
    const LIMIT: Duration = Duration::from_secs(5);
    const DEADLINE: Duration = Duration::from_secs(300);

    /// A net whose `Work` is launched by hand, its result handed to the test
    /// unlanded on `results`, with the firing, and the hand real time is
    /// read from: on a thread, `Work` takes the unit from `Field`, reaching
    /// its port `Orders In`, a function that writes putting a note into its
    /// `Notes`, no port; async, it takes a teapot from `Rack`. Its function
    /// ends as `ends` says: on a thread once `gate` opens, async as its task
    /// is polled, once it has moved the hand by `past` itself, past its
    /// real-time limit or, with `deadline`, its deadline, the net's clock
    /// moving with the hand.
    struct LateShop {
        net: Net,
        firing: Firing,
        results: mpsc::Receiver<super::super::Completed>,
        hand: crate::ManualTime,
        past: Duration,
        gate: Gate,
        /// Told as a function on a thread has begun, and written where it
        /// writes, in time, before it waits at `gate`: the hand moved before
        /// then would find it unbegun, or refuse its write as past its
        /// limit.
        began: mpsc::Receiver<()>,
        task: Option<crate::FiringTask>,
    }

    impl LateShop {
        /// Lets the function end once the hand has passed its limit: its
        /// result, unlanded.
        fn ended_past(&mut self) -> super::super::Completed {
            use std::future::Future;
            use std::pin::Pin;
            use std::task::{Context, Waker};

            if let Some(mut task) = self.task.take() {
                let polled = Pin::new(&mut task).poll(&mut Context::from_waker(Waker::noop()));
                assert!(polled.is_ready(), "the function ends in one step");
            } else {
                self.began
                    .recv_timeout(Duration::from_secs(20))
                    .expect("the function begins");
                self.hand.move_on(self.past);
                self.gate.open();
            }
            self.results
                .recv_timeout(Duration::from_secs(20))
                .expect("the function returns")
        }
    }

    fn late_shop(async_: bool, deadline: bool, ends: Ends) -> LateShop {
        use crate::{Clock, Loan, PassOn, Placement, PlacementFunction, Timing};

        let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let hand = crate::ManualTime::new(start);
        let past = if deadline {
            DEADLINE + Duration::from_secs(60)
        } else {
            LIMIT + Duration::from_secs(1)
        };
        let mut b = NetBuilder::new();
        b.clock(if deadline {
            Clock::simulated(start).rate(1.0).source(hand.clone())
        } else {
            Clock::real().source(hand.clone())
        });
        let gate = Gate::default();
        let held = gate.clone();
        let (begins, began) = mpsc::channel();
        let fails = |ends: Ends| matches!(ends, Ends::Errs | Ends::WritesThenErrs);
        let mut work = if async_ {
            let rack = b.place::<u32>("Rack");
            let shelf = b.place::<u32>("Shelf");
            b.seed(rack, [7]);
            let (moves, moved) = (hand.clone(), hand.clone());
            let ended = move |pot: Loan<u32>| {
                let moves = moves.clone();
                async move {
                    moves.move_on(past);
                    match ends {
                        Ends::Panics => panic!("the pen broke"),
                        _ if fails(ends) => Err(PenBroke),
                        _ => Ok((*pot,)),
                    }
                }
            };
            let inputs = (TakeArc::new(rack).named("pot"),);
            let outputs = (shelf.named("pot"),);
            if ends == Ends::Places {
                b.transition_async(
                    "Work",
                    inputs,
                    outputs,
                    (move |pot: Loan<u32>| {
                        let moves = moved.clone();
                        async move {
                            moves.move_on(past);
                            *pot
                        }
                    })
                    .placement_function("nowhere", |_: u32| -> Placement {
                        panic!("no room for it")
                    }),
                )
            } else {
                b.transition_async("Work", inputs, outputs, ended)
            }
        } else {
            let mut u = NetBuilder::new();
            let orders = u.place::<String>("Orders In");
            u.place::<String>("Notes");
            u.port(orders);
            let field = b.place_nested::<Net>("Field");
            b.seed(field, [u.build().unwrap()]);
            let inputs = (TakeArc::new(field).reaching(["Orders In"]).named("unit"),);
            let outputs = (field.named("back").passing_on("unit"),);
            let (places, placing) = (held.clone(), begins.clone());
            let ended = move |unit: Lent<Net>| -> Result<(PassOn<Net>,), PenBroke> {
                if matches!(ends, Ends::WritesThenErrs | Ends::WritesThenReturns) {
                    let carried = unit.net();
                    let notes = carried.place_ref::<String>("Notes").unwrap();
                    assert!(carried.put(notes, "Forged".to_owned()).is_err());
                }
                begins.send(()).unwrap();
                held.pass();
                match ends {
                    Ends::Panics => panic!("the pen broke"),
                    _ if fails(ends) => Err(PenBroke),
                    _ => Ok((unit.pass_on(),)),
                }
            };
            if ends == Ends::Places {
                b.transition(
                    "Work",
                    inputs,
                    outputs,
                    (move |unit: Lent<Net>| {
                        placing.send(()).unwrap();
                        places.pass();
                        unit.pass_on()
                    })
                    .placement_function("nowhere", |_: PassOn<Net>| -> Placement {
                        panic!("no room for it")
                    }),
                )
            } else {
                b.transition("Work", inputs, outputs, ended)
            }
        };
        if deadline {
            work.real_time_limit(Duration::from_secs(600))
                .net_time_deadline(Timing::after(DEADLINE));
        } else {
            work.real_time_limit(LIMIT);
        }
        let work = work.id();
        let mut net = b.build().unwrap();
        let tasks: TaskList = TaskList::default();
        let keeps = std::sync::Arc::clone(&tasks);
        net.set_spawner(crate::Spawner::on_own_threads(move |task| {
            keeps.lock().unwrap().push(task);
            Ok(())
        }))
        .unwrap();
        net.record_events(true);
        let launched = net.launch_by_hand(work).expect("enabled");
        let firing = Firing::own(
            (net.id(), net.family()),
            launched.id(),
            work,
            std::sync::Arc::clone(&launched.end),
        );
        let (done, results) = mpsc::channel();
        launched.start(move |completed| done.send(completed).expect("the test listens"));
        let task = tasks.lock().unwrap().pop();
        assert_eq!(task.is_some(), async_);
        LateShop {
            net,
            firing,
            results,
            hand,
            past,
            gate,
            began,
            task,
        }
    }

    /// What a firing of [`late_shop`] was told as, landed or let go of: its
    /// `Failed` and `TryFailed` events, as (kind, error); its failure's kind,
    /// text and source; what failed after it; and whether anything runs on.
    type Told = (
        Vec<(FailureKind, String)>,
        (FailureKind, String, Option<String>),
        Option<(FailureKind, String)>,
        usize,
    );

    /// `text` with every net's id masked, the two nets compared being
    /// built apart.
    fn ids_masked(text: &str) -> String {
        let mut masked = String::new();
        let mut rest = text;
        while let Some(at) = rest.find("NetId(") {
            masked.push_str(&rest[..at]);
            masked.push_str("NetId(_)");
            let after = &rest[at + "NetId(".len()..];
            rest = &after[after.find(')').map_or(after.len(), |close| close + 1)..];
        }
        masked.push_str(rest);
        masked
    }

    fn late_told(mut shop: LateShop, lands: bool) -> Told {
        let completed = shop.ended_past();
        let LateShop {
            mut net, firing, ..
        } = shop;
        if lands {
            let _ = net.land(completed);
        } else {
            drop(completed);
            net.catch_up().unwrap();
        }
        let events: Vec<(FailureKind, String)> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed { kind, error, .. } | Event::TryFailed { kind, error, .. } => {
                    Some((kind, ids_masked(&error)))
                }
                _ => None,
            })
            .collect();
        let Some(Outcome::Failed(failed)) = firing.outcome() else {
            panic!("failed, not {:?}", firing.outcome());
        };
        (
            events,
            (
                failed.kind,
                ids_masked(&failed.error_text()),
                std::error::Error::source(&*failed.error).map(ToString::to_string),
            ),
            failed
                .later
                .as_ref()
                .map(|later| (later.kind, ids_masked(&later.error.to_string()))),
            net.abandoned().len(),
        )
    }

    /// A firing whose function ended past its real-time limit or its
    /// deadline, and whose result is then dropped unlanded, is told as a
    /// landing tells it: by the limit, the function's own failure or a
    /// write refused to it after the limit, and the function's own failure
    /// the limit's source; where it was told as cancelled. So on a thread
    /// and async.
    #[test]
    fn a_firing_dropped_after_its_function_ended_past_its_limit_is_told_by_the_limit() {
        for async_ in [false, true] {
            for deadline in [false, true] {
                for ends in [
                    Ends::Errs,
                    Ends::Panics,
                    Ends::Places,
                    Ends::Returns,
                    Ends::WritesThenErrs,
                    Ends::WritesThenReturns,
                ] {
                    if async_ && matches!(ends, Ends::WritesThenErrs | Ends::WritesThenReturns) {
                        continue;
                    }
                    let case = format!("async {async_}, deadline {deadline}, {ends:?}");
                    let landed = late_told(late_shop(async_, deadline, ends), true);
                    let dropped = late_told(late_shop(async_, deadline, ends), false);
                    let limit = if deadline {
                        FailureKind::DeadlinePassed
                    } else {
                        FailureKind::TimedOut
                    };
                    assert_eq!(dropped.1.0, limit, "{case}: the limit sets the kind");
                    let late = if matches!(ends, Ends::Returns | Ends::WritesThenReturns) {
                        ": it ended late, and its result is refused"
                    } else {
                        ": it failed late"
                    };
                    assert!(dropped.1.1.contains(late), "{case}: {}", dropped.1.1);
                    assert_eq!(dropped, landed, "{case}: told as a landing tells it");
                    assert_eq!(dropped.3, 0, "{case}: nothing runs on");
                }
            }
        }
    }

    /// A firing whose function returned in time, its result dropped once
    /// the limit has passed, is cancelled, what its function failed with
    /// following the drop.
    #[test]
    fn a_firing_dropped_after_its_function_returned_in_time_is_cancelled() {
        for ends in [Ends::Errs, Ends::Returns] {
            let LateShop {
                mut net,
                firing,
                results,
                hand,
                past,
                gate,
                began,
                ..
            } = late_shop(false, false, ends);
            began
                .recv_timeout(Duration::from_secs(20))
                .expect("the function begins");
            gate.open();
            let completed = results
                .recv_timeout(Duration::from_secs(20))
                .expect("the function returns");
            hand.move_on(past);
            drop(completed);
            net.catch_up().unwrap();
            let Some(Outcome::Failed(failed)) = firing.outcome() else {
                panic!("{ends:?}: failed, not {:?}", firing.outcome());
            };
            assert_eq!(failed.kind, FailureKind::Cancelled, "{ends:?}");
            let then = if ends == Ends::Errs {
                "; then its transition function failed: the pen broke"
            } else {
                ""
            };
            assert_eq!(
                failed.error_text(),
                format!("{}{then}", super::DROPPED),
                "{ends:?}"
            );
        }
    }

    /// A cancel that finds a function returned in time, its result waiting
    /// to land, as one that comes between a cancel's landing of what had
    /// returned and its cancel of the rest does: the firing is cancelled
    /// whatever its function came to, and the function's failure follows
    /// the cancel. A result that would have landed is told by the cancel
    /// alone.
    #[test]
    fn a_cancel_that_finds_a_function_returned_in_time_tells_its_failure_after_it() {
        #[derive(Debug)]
        struct Broke;
        impl std::fmt::Display for Broke {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("the pen broke")
            }
        }
        impl std::error::Error for Broke {}

        for fails in [true, false] {
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            let out = b.place::<u32>("Out");
            b.seed(inbox, [7]);
            let work = b
                .transition(
                    "Work",
                    (TakeArc::new(inbox).named("inbox"),),
                    (out.named("out").passing_on("inbox"),),
                    move |n: Lent<u32>| {
                        if fails {
                            Err(Broke)
                        } else {
                            Ok((n.pass_on(),))
                        }
                    },
                )
                .id();
            let mut net = b.build().expect("one transition");
            net.record_events(true);
            let (tell, returned) = mpsc::channel();
            net.wake_on_return(move || {
                let _ = tell.send(());
            });

            let firing = net.fire(work).expect("enabled").expect("named");
            returned
                .recv_timeout(Duration::from_secs(20))
                .expect("the function returns");
            assert_eq!(net.cancel_own(), std::slice::from_ref(&firing));
            let Some(Outcome::Failed(failed)) = firing.outcome() else {
                panic!("cancelled, not {:?}", firing.outcome());
            };
            assert_eq!(failed.kind, FailureKind::Cancelled, "fails {fails}");
            let later = failed
                .later
                .as_ref()
                .map(|later| (later.kind, later.error.to_string()));
            let expected =
                fails.then(|| (FailureKind::TransitionFunction, "the pen broke".to_owned()));
            assert_eq!(later, expected, "fails {fails}");
            let told: Vec<String> = net
                .drain_events()
                .filter_map(|event| match event {
                    Event::Failed { error, .. } => Some(error),
                    _ => None,
                })
                .collect();
            let words = if fails {
                format!(
                    "{}; then its transition function failed: the pen broke",
                    super::CANCELLED
                )
            } else {
                super::CANCELLED.to_owned()
            };
            assert_eq!(told, [words], "fails {fails}");
            assert_eq!(values(&net, inbox.id()), [7], "its token is back");
            assert_eq!(net.count(out.id()), 0, "nothing landed");
        }
    }

    /// As [`a_cancel_that_finds_a_function_returned_in_time_tells_its_failure_after_it`],
    /// for a function that went on from a write the net it holds refused
    /// it: the cancel, then the refused write, whatever the function came
    /// to after it.
    #[test]
    fn a_cancel_that_finds_a_function_returned_in_time_tells_its_refused_write_after_it() {
        for fails in [true, false] {
            let mut b = NetBuilder::new();
            let orders = b.place::<String>("Orders In");
            b.place::<String>("Notes");
            b.port(orders);
            let unit = b.build().expect("a unit");
            let mut b = NetBuilder::new();
            let field = b.place_nested::<Net>("Field");
            b.seed(field, [unit]);
            let file = b
                .transition(
                    "File",
                    (TakeArc::new(field).reaching(["Orders In"]).named("field"),),
                    (field.named("field").passing_on("field"),),
                    move |unit: Lent<Net>| {
                        let carried = unit.net();
                        let notes = carried.place_ref::<String>("Notes").expect("Notes");
                        let _refused = carried.put(notes, "Forged".to_owned());
                        if fails {
                            Err(std::fmt::Error)
                        } else {
                            Ok((unit.pass_on(),))
                        }
                    },
                )
                .id();
            let mut net = b.build().expect("one transition");
            net.record_events(true);
            let (tell, returned) = mpsc::channel();
            net.wake_on_return(move || {
                let _ = tell.send(());
            });

            let firing = net.fire(file).expect("enabled").expect("named");
            returned
                .recv_timeout(Duration::from_secs(20))
                .expect("the function returns");
            assert_eq!(net.cancel_own(), std::slice::from_ref(&firing));
            let Some(Outcome::Failed(failed)) = firing.outcome() else {
                panic!("cancelled, not {:?}", firing.outcome());
            };
            assert_eq!(failed.kind, FailureKind::Cancelled, "fails {fails}");
            let later = failed.later.as_ref().expect("the refused write follows");
            assert_eq!(later.kind, FailureKind::TransitionFunction);
            assert!(
                matches!(later.error.downcast_ref::<NetError>(), Some(NetError::EncapsulatedNet { place, .. }) if place.as_deref() == Some("Notes")),
                "fails {fails}: {later}"
            );
            assert_eq!(
                failed.error_text(),
                format!(
                    "{}; then its transition function failed: {}",
                    super::CANCELLED,
                    later.error
                ),
                "fails {fails}"
            );
            // The function's own failure after the refusal is the cancel's
            // source.
            let own = std::error::Error::source(&*failed.error);
            assert_eq!(
                own.is_some_and(|own| own.is::<std::fmt::Error>()),
                fails,
                "fails {fails}: {own:?}"
            );
            assert_eq!(net.count(field.id()), 1, "the unit is back");
        }
    }

    /// What `Work`'s function fails with.
    #[derive(Debug)]
    struct PenBroke;

    impl std::fmt::Display for PenBroke {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("the pen broke")
        }
    }

    impl std::error::Error for PenBroke {}

    /// `Inbox -(Work)-> Out`, one token, `Work`'s function failing with
    /// [`PenBroke`]: on a thread, or async, its tasks kept in the list
    /// handed back for the test to poll.
    fn pen(async_: bool) -> (Net, TransitionId, PlaceRef<u32>, TaskList) {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [7]);
        let inputs = (TakeArc::new(inbox).named("inbox"),);
        let work = if async_ {
            let outputs = (out.named("out"),);
            b.transition_async("Work", inputs, outputs, |_: crate::Loan<u32>| async {
                Err::<(u32,), PenBroke>(PenBroke)
            })
            .id()
        } else {
            let outputs = (out.named("out").passing_on("inbox"),);
            b.transition("Work", inputs, outputs, |_: Lent<u32>| {
                Err::<(crate::PassOn<u32>,), PenBroke>(PenBroke)
            })
            .id()
        };
        let mut net = b.build().expect("one transition");
        let tasks = TaskList::default();
        let keeps = std::sync::Arc::clone(&tasks);
        net.set_spawner(crate::Spawner::on_own_threads(move |task| {
            keeps.lock().unwrap().push(task);
            Ok(())
        }))
        .unwrap();
        net.record_events(true);
        (net, work, inbox, tasks)
    }

    /// The tasks a spawner kept.
    type TaskList = std::sync::Arc<std::sync::Mutex<Vec<crate::FiringTask>>>;

    /// A cancel that finds a function marked returned in time, its result
    /// on its way to the net and not yet there, tells what it failed with
    /// after the cancel, as for a result that came, its own failure the
    /// cancel's source; the function is not abandoned and no return of it
    /// is told. So for a function on a thread, and for an async one whose
    /// task had ended. The firing is launched as the net launches it, but
    /// that its result waits at a gate on its way.
    #[test]
    fn a_cancel_that_finds_a_function_returned_and_its_result_on_its_way_tells_its_failure() {
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::Arc;
        use std::task::{Context, Waker};

        for async_ in [false, true] {
            let case = if async_ { "async" } else { "on a thread" };
            let (mut net, work, inbox, tasks) = pen(async_);
            let launched = net.launch_by_hand(work).expect("enabled");
            let end = Arc::clone(&launched.end);
            end.mind();
            let firing = Firing::own(
                (net.id(), net.family()),
                launched.id(),
                work,
                Arc::clone(&end),
            );
            let held = Gate::default();
            let on_its_way = held.clone();
            let (tell, way) = mpsc::channel();
            let (came, landed) = mpsc::channel();
            launched.start(move |completed| {
                tell.send(()).unwrap();
                on_its_way.pass();
                end.home(completed);
                came.send(()).unwrap();
            });
            let poller = async_.then(|| {
                let mut task = tasks.lock().unwrap().pop().expect("spawned");
                std::thread::spawn(move || {
                    let polled = Pin::new(&mut task).poll(&mut Context::from_waker(Waker::noop()));
                    assert!(polled.is_ready(), "the task ends");
                })
            });
            way.recv_timeout(Duration::from_secs(20))
                .expect("the function returns");

            assert_eq!(
                net.cancel_in_flight(),
                std::slice::from_ref(&firing),
                "{case}"
            );
            let Some(Outcome::Failed(failed)) = firing.outcome() else {
                panic!("{case}: cancelled, not {:?}", firing.outcome());
            };
            assert_eq!(failed.kind, FailureKind::Cancelled, "{case}");
            assert_eq!(
                failed.error_text(),
                format!(
                    "{}; then its transition function failed: the pen broke",
                    super::CANCELLED
                ),
                "{case}"
            );
            assert!(
                std::error::Error::source(&*failed.error).is_some_and(|own| own.is::<PenBroke>()),
                "{case}: the function's own failure is the cancel's source"
            );
            assert!(net.abandoned().is_empty(), "{case}: nothing runs on");
            held.open();
            landed
                .recv_timeout(Duration::from_secs(20))
                .expect("the result comes");
            if let Some(poller) = poller {
                poller.join().unwrap();
            }
            net.catch_up().unwrap();
            let told: Vec<bool> = net
                .drain_events()
                .filter_map(|event| match event {
                    Event::Failed { abandoned, .. } => Some(abandoned),
                    Event::FunctionReturned { .. } => panic!("{case}: nothing ran on"),
                    _ => None,
                })
                .collect();
            assert_eq!(told, [false], "{case}: told once, as returned");
            assert_eq!(values(&net, inbox.id()), [7], "{case}: its token is back");
        }
    }

    /// `Inbox -(Work)-> Out`, one token, on a clock whose real time is
    /// `hand`, `Work` of a real-time limit of 5 s failing with [`PenBroke`],
    /// once it has moved `hand` 6 s on where `late`: on a thread, or async,
    /// its tasks kept in the list handed back.
    fn late_pen(
        hand: &crate::ManualTime,
        late: bool,
        async_: bool,
    ) -> (Net, TransitionId, PlaceRef<u32>, TaskList) {
        let mut b = NetBuilder::new();
        b.clock(crate::Clock::real().source(hand.clone()));
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [7]);
        let inputs = (TakeArc::new(inbox).named("inbox"),);
        let moves = hand.clone();
        let fail = move || {
            if late {
                moves.move_on(Duration::from_secs(6));
            }
            PenBroke
        };
        let work = if async_ {
            let outputs = (out.named("out"),);
            b.transition_async("Work", inputs, outputs, move |_: crate::Loan<u32>| {
                let fail = fail.clone();
                async move { Err::<(u32,), PenBroke>(fail()) }
            })
            .real_time_limit(Duration::from_secs(5))
            .id()
        } else {
            let outputs = (out.named("out").passing_on("inbox"),);
            b.transition("Work", inputs, outputs, move |_: Lent<u32>| {
                Err::<(crate::PassOn<u32>,), PenBroke>(fail())
            })
            .real_time_limit(Duration::from_secs(5))
            .id()
        };
        let mut net = b.build().expect("one transition");
        let tasks = TaskList::default();
        let keeps = std::sync::Arc::clone(&tasks);
        net.set_spawner(crate::Spawner::on_own_threads(move |task| {
            keeps.lock().unwrap().push(task);
            Ok(())
        }))
        .unwrap();
        net.record_events(true);
        (net, work, inbox, tasks)
    }

    /// A call that finds a firing's real-time limit passed while its
    /// function, marked returned, has its result on its way to the net
    /// abandons nothing: the mark and what the function came to are kept
    /// in one step. Returned past the limit, the call fails the firing by
    /// it, `it failed late`, the function's failure after it; returned in
    /// time, the call ends nothing, and the result lands as the function's
    /// own failure. Either way no function is listed, none is told
    /// returned, and the `Failed` says nothing is abandoned. So on a thread
    /// and for an async function whose task has ended.
    #[test]
    fn a_call_past_the_limit_abandons_no_function_whose_result_is_on_its_way() {
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::Arc;
        use std::task::{Context, Waker};

        for async_ in [false, true] {
            for late in [true, false] {
                let case = format!("async {async_}, late {late}");
                let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
                let (mut net, work, inbox, tasks) = late_pen(&hand, late, async_);
                let launched = net.launch_by_hand(work).expect("enabled");
                let end = Arc::clone(&launched.end);
                end.mind();
                let firing = Firing::own(
                    (net.id(), net.family()),
                    launched.id(),
                    work,
                    Arc::clone(&end),
                );
                let held = Gate::default();
                let on_its_way = held.clone();
                let (tell, way) = mpsc::channel();
                let (came, landed) = mpsc::channel();
                launched.start(move |completed| {
                    tell.send(()).unwrap();
                    on_its_way.pass();
                    end.home(completed);
                    came.send(()).unwrap();
                });
                let poller = async_.then(|| {
                    let mut task = tasks.lock().unwrap().pop().expect("spawned");
                    std::thread::spawn(move || {
                        let polled =
                            Pin::new(&mut task).poll(&mut Context::from_waker(Waker::noop()));
                        assert!(polled.is_ready(), "the task ends");
                    })
                });
                way.recv_timeout(Duration::from_secs(20))
                    .expect("the function returns");
                if !late {
                    hand.move_on(Duration::from_secs(6));
                }

                let ended = net.catch_up().unwrap();
                assert!(net.abandoned().is_empty(), "{case}: nothing runs on");
                if late {
                    assert_eq!(ended, std::slice::from_ref(&firing), "{case}");
                    let Some(Outcome::Failed(failed)) = firing.outcome() else {
                        panic!("{case}: failed, not {:?}", firing.outcome());
                    };
                    assert_eq!(failed.kind, FailureKind::TimedOut, "{case}");
                    assert_eq!(
                        failed.error_text(),
                        "firing 1 of transition \"Work\" ran out of its real_time_limit of 5 s: it \
                         failed late; then its transition function failed: the pen broke",
                        "{case}"
                    );
                } else {
                    assert!(ended.is_empty(), "{case}: returned in time");
                    assert!(firing.outcome().is_none(), "{case}");
                }
                held.open();
                landed
                    .recv_timeout(Duration::from_secs(20))
                    .expect("the result comes");
                if let Some(poller) = poller {
                    poller.join().unwrap();
                }
                net.catch_up().unwrap();
                if !late {
                    let Some(Outcome::Failed(failed)) = firing.outcome() else {
                        panic!("{case}: failed, not {:?}", firing.outcome());
                    };
                    assert_eq!(failed.kind, FailureKind::TransitionFunction, "{case}");
                    assert_eq!(failed.error_text(), "the pen broke", "{case}");
                }
                let told: Vec<bool> = net
                    .drain_events()
                    .filter_map(|event| match event {
                        Event::Failed { abandoned, .. } => Some(abandoned),
                        Event::FunctionReturned { .. } => panic!("{case}: nothing ran on"),
                        _ => None,
                    })
                    .collect();
                assert_eq!(told, [false], "{case}: told once, not abandoned");
                assert_eq!(values(&net, inbox.id()), [7], "{case}: its token is back");
            }
        }
    }

    /// A thread not done with a firing that failed keeps the token the firing
    /// took in use, in a subnet too, until a call that lands, of the net
    /// around, finds the thread done; then what takes the token is enabled.
    #[test]
    fn a_thread_done_with_a_failed_firing_of_a_subnet_frees_its_token_at_a_call_outside() {
        let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
        let (yard, work, inbox, _tasks) = late_pen(&hand, true, false);
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(crate::Clock::real().source(hand.clone()));
        let yard = b.subnet_place("Yard", yard).id();
        let mut net = b.build().unwrap();
        let (tell, way) = mpsc::channel();
        let (came, landed) = mpsc::channel();
        let held = Gate::default();
        let on_its_way = held.clone();
        net.subnet_scope(yard, |yard| {
            let launched = yard.launch_by_hand(work).expect("enabled");
            let end = std::sync::Arc::clone(&launched.end);
            end.mind();
            launched.start(move |completed| {
                tell.send(()).unwrap();
                on_its_way.pass();
                end.home(completed);
                came.send(()).unwrap();
            });
        })
        .unwrap();
        way.recv_timeout(Duration::from_secs(20))
            .expect("the function returns");
        assert_eq!(net.catch_up_deep().unwrap().len(), 1, "it failed late");
        let in_use = |net: &Net| {
            let status = net.subnet(yard).unwrap().transition_status(work).unwrap();
            status.waiting_for_free_token
        };
        assert!(in_use(&net), "its thread holds a share");
        net.catch_up().unwrap();
        assert!(in_use(&net), "still");

        let done = net.subnet(yard).unwrap().unreleased[0].watch.clone();
        held.open();
        landed
            .recv_timeout(Duration::from_secs(20))
            .expect("the result comes");
        let (tell, heard) = mpsc::channel();
        if !done.arm_return(&tell) {
            heard
                .recv_timeout(Duration::from_secs(20))
                .expect("the thread is done");
        }
        assert!(in_use(&net), "nothing has looked");
        net.catch_up().unwrap();
        assert!(!in_use(&net));
        assert_eq!(values(net.subnet(yard).unwrap(), inbox.id()), [7]);
    }

    /// A thread not done with a firing that read a whole subnet and has failed keeps the
    /// subnet held, and what the firing took from a port of it goes back there, once a call
    /// finds the thread done and no other firing reads the subnet. `Inspect` does, reserved
    /// meanwhile, and is then cancelled or lands.
    #[test]
    fn a_thread_not_done_with_a_firing_that_read_a_whole_subnet_keeps_it_held() {
        for inspects in [None, Some("cancelled"), Some("lands")] {
            a_thread_not_done_beside(inspects);
        }
    }

    fn a_thread_not_done_beside(inspects: Option<&str>) {
        let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
        let mut b = NetBuilder::new();
        let quay = b.place::<u32>("Quay");
        b.port(quay);
        b.seed(quay, [7, 8]);
        let hold = b.build().unwrap();
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(crate::Clock::real().source(hand.clone()));
        let hold = b.subnet_place("Hold", hold);
        let quay = b.port_of::<u32>(hold, "Quay");
        let moves_on = hand.clone();
        let sail = b
            .transition(
                "Sail",
                (
                    ReadArc::new(hold).named("hold"),
                    TakeArc::new(quay).named("crate"),
                ),
                (),
                move |_: &Net, _: Lent<u32>| moves_on.move_on(Duration::from_secs(61)),
            )
            .real_time_limit(Duration::from_secs(60))
            .id();
        let inspect = b
            .transition(
                "Inspect",
                (ReadArc::new(hold).named("hold"),),
                (),
                |_: &Net| {},
            )
            .inline()
            .waits_for_launch()
            .id();
        let mut net = b.build().unwrap();
        let (tell, way) = mpsc::channel();
        let (came, landed) = mpsc::channel();
        let held = Gate::default();
        let on_its_way = held.clone();
        let launched = net.launch_by_hand(sail).expect("enabled");
        let end = std::sync::Arc::clone(&launched.end);
        end.mind();
        launched.start(move |completed| {
            tell.send(()).unwrap();
            on_its_way.pass();
            end.home(completed);
            came.send(()).unwrap();
        });
        way.recv_timeout(Duration::from_secs(20))
            .expect("the function returns");
        assert_eq!(net.catch_up().unwrap().len(), 1, "it failed late");
        assert!(net.abandoned().is_empty());
        let refused = net.subnet_scope(hold.id(), |_| {}).unwrap_err();
        assert!(
            matches!(
                refused,
                crate::NetError::SubnetHeld {
                    kept: Some(crate::KeptBy::Thread),
                    ..
                }
            ),
            "{refused}"
        );
        assert!(
            refused.to_string().contains(
                "firing 1 of transition \"Sail\" has ended, and its thread keeps the whole subnet \
                 of \"Hold\", until it lets go of it"
            ),
            "{refused}"
        );
        assert!(net.transition_status(sail).unwrap().waiting_for_free_token);
        assert_eq!(values(&net, quay.id()), [8], "its thread reads the hold");
        let beside = inspects.map(|_| net.fire(inspect).unwrap().expect("it only reads"));

        let done = net.unreleased[0].watch.clone();
        held.open();
        landed
            .recv_timeout(Duration::from_secs(20))
            .expect("the result comes");
        let (tell, heard) = mpsc::channel();
        if !done.arm_return(&tell) {
            heard
                .recv_timeout(Duration::from_secs(20))
                .expect("the thread is done");
        }
        net.catch_up().unwrap();
        if let Some(beside) = beside {
            assert_eq!(values(&net, quay.id()), [8], "Inspect reads the hold");
            match inspects {
                Some("lands") => {
                    net.launch(beside.id(), Value::None).unwrap();
                }
                _ => {
                    net.cancel(beside.id()).unwrap();
                }
            }
        }
        assert_eq!(values(&net, quay.id()), [7, 8], "{inspects:?}");
        net.subnet_scope(hold.id(), |_| {}).unwrap();
        assert!(net.transition_status(sail).unwrap().enabling_degree > 0);
    }

    /// What ends a firing of [`placing_pen`] from outside it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum EndedBy {
        /// A cancel of the net's own firings.
        Cancel,
        /// Its real-time limit, found passed by a call.
        TimedOut,
        /// Its net-time deadline, found passed by a call.
        DeadlinePassed,
    }

    /// The instant [`placing_pen`]'s clock starts at.
    fn placing_start() -> std::time::SystemTime {
        std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    /// `Inbox -(Work)-> Out`, one token, `Work`'s transition function
    /// returning it and its placement function panicking `no room for it`:
    /// on a thread, or async, its tasks kept in the list handed back. Ended
    /// by a limit, the function first moves `hand`, real time, past a
    /// real-time limit of 5 s, or past a net-time deadline of 300 s on a
    /// clock that moves with the hand.
    fn placing_pen(
        hand: &crate::ManualTime,
        ended_by: EndedBy,
        async_: bool,
    ) -> (Net, TransitionId, PlaceRef<u32>, TaskList) {
        use crate::{Clock, Loan, PassOn, Placement, PlacementFunction, Timing};

        let mut b = NetBuilder::new();
        b.clock(match ended_by {
            EndedBy::DeadlinePassed => Clock::simulated(placing_start())
                .rate(1.0)
                .source(hand.clone()),
            _ => Clock::real().source(hand.clone()),
        });
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [7]);
        let inputs = (TakeArc::new(inbox).named("inbox"),);
        let moves = hand.clone();
        let past = move || match ended_by {
            EndedBy::Cancel => {}
            EndedBy::TimedOut => moves.move_on(Duration::from_secs(6)),
            EndedBy::DeadlinePassed => moves.move_on(Duration::from_secs(360)),
        };
        let mut work = if async_ {
            b.transition_async(
                "Work",
                inputs,
                (out.named("out"),),
                (move |n: Loan<u32>| {
                    let past = past.clone();
                    async move {
                        past();
                        *n
                    }
                })
                .placement_function("nowhere", |_: u32| -> Placement {
                    panic!("no room for it")
                }),
            )
        } else {
            b.transition(
                "Work",
                inputs,
                (out.named("out").passing_on("inbox"),),
                (move |n: Lent<u32>| {
                    past();
                    n.pass_on()
                })
                .placement_function("nowhere", |_: PassOn<u32>| -> Placement {
                    panic!("no room for it")
                }),
            )
        };
        match ended_by {
            EndedBy::Cancel => {}
            EndedBy::TimedOut => {
                work.real_time_limit(Duration::from_secs(5));
            }
            EndedBy::DeadlinePassed => {
                work.real_time_limit(Duration::from_secs(600))
                    .net_time_deadline(Timing::after(Duration::from_secs(300)));
            }
        }
        let work = work.id();
        let mut net = b.build().expect("one transition");
        let tasks = TaskList::default();
        let keeps = std::sync::Arc::clone(&tasks);
        net.set_spawner(crate::Spawner::on_own_threads(move |task| {
            keeps.lock().unwrap().push(task);
            Ok(())
        }))
        .unwrap();
        net.record_events(true);
        (net, work, inbox, tasks)
    }

    /// A placement function's panic after a cancel, a real-time limit or a
    /// deadline has ended its firing is told after it as the placement
    /// function's failure, of its kind: `...; then its placement function
    /// failed: panicked: no room for it`. So whether its result had reached
    /// the net or was on its way when the call ended the firing, on a
    /// thread and for an async function whose task has ended; nothing is
    /// abandoned, and no return is told.
    #[test]
    fn a_placement_function_s_panic_after_a_cancel_or_a_limit_is_told_as_its_own() {
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::Arc;
        use std::task::{Context, Waker};

        const PLACEMENT: &str = "then its placement function failed: panicked: no room for it";
        for ended_by in [EndedBy::Cancel, EndedBy::TimedOut, EndedBy::DeadlinePassed] {
            for async_ in [false, true] {
                for home in [false, true] {
                    let case = format!("{ended_by:?}, async {async_}, result home {home}");
                    let hand = crate::ManualTime::new(placing_start());
                    let (mut net, work, inbox, tasks) = placing_pen(&hand, ended_by, async_);
                    let launched = net.launch_by_hand(work).expect("enabled");
                    let end = Arc::clone(&launched.end);
                    end.mind();
                    let firing = Firing::own(
                        (net.id(), net.family()),
                        launched.id(),
                        work,
                        Arc::clone(&end),
                    );
                    let held = Gate::default();
                    let on_its_way = held.clone();
                    let (tell, way) = mpsc::channel();
                    let (came, landed) = mpsc::channel();
                    launched.start(move |completed| {
                        tell.send(()).unwrap();
                        on_its_way.pass();
                        end.home(completed);
                        came.send(()).unwrap();
                    });
                    let poller = async_.then(|| {
                        let mut task = tasks.lock().unwrap().pop().expect("spawned");
                        std::thread::spawn(move || {
                            let polled =
                                Pin::new(&mut task).poll(&mut Context::from_waker(Waker::noop()));
                            assert!(polled.is_ready(), "the task ends");
                        })
                    });
                    way.recv_timeout(Duration::from_secs(20))
                        .expect("the function returns");
                    if home {
                        held.open();
                        landed
                            .recv_timeout(Duration::from_secs(20))
                            .expect("the result comes");
                    }

                    // A cancel ends the firing whatever its function came
                    // to, as one that comes between a cancel's landing of
                    // what had returned and its cancel of the rest does.
                    let ended = match ended_by {
                        EndedBy::Cancel => net.cancel_own(),
                        _ => net.catch_up().unwrap(),
                    };
                    assert_eq!(ended, std::slice::from_ref(&firing), "{case}");
                    assert!(net.abandoned().is_empty(), "{case}: nothing runs on");
                    let Some(Outcome::Failed(failed)) = firing.outcome() else {
                        panic!("{case}: failed, not {:?}", firing.outcome());
                    };
                    let (kind, first) = match ended_by {
                        EndedBy::Cancel => (FailureKind::Cancelled, super::CANCELLED.to_owned()),
                        EndedBy::TimedOut => (
                            FailureKind::TimedOut,
                            "firing 1 of transition \"Work\" ran out of its real_time_limit of \
                             5 s: it failed late"
                                .to_owned(),
                        ),
                        EndedBy::DeadlinePassed => (
                            FailureKind::DeadlinePassed,
                            format!(
                                "firing 1 of transition \"Work\" had not landed by its \
                                 net-time deadline, {}: it failed late",
                                crate::clock::written(placing_start() + Duration::from_secs(300))
                            ),
                        ),
                    };
                    assert_eq!(failed.kind, kind, "{case}: what ended it sets the kind");
                    assert_eq!(
                        failed
                            .later
                            .as_ref()
                            .map(|later| (later.kind, later.error.to_string())),
                        Some((
                            FailureKind::PlacementFunction,
                            "panicked: no room for it".to_owned()
                        )),
                        "{case}"
                    );
                    let words = format!("{first}; {PLACEMENT}");
                    assert_eq!(failed.error_text(), words, "{case}");
                    if !home {
                        held.open();
                        landed
                            .recv_timeout(Duration::from_secs(20))
                            .expect("the result comes");
                    }
                    if let Some(poller) = poller {
                        poller.join().unwrap();
                    }
                    net.catch_up().unwrap();
                    let told: Vec<(FailureKind, String, bool)> = net
                        .drain_events()
                        .filter_map(|event| match event {
                            Event::Failed {
                                kind,
                                error,
                                abandoned,
                                ..
                            } => Some((kind, error, abandoned)),
                            Event::FunctionReturned { .. } => panic!("{case}: nothing ran on"),
                            _ => None,
                        })
                        .collect();
                    assert_eq!(told, [(kind, words, false)], "{case}: told once");
                    assert_eq!(values(&net, inbox.id()), [7], "{case}: its token is back");
                }
            }
        }
    }

    /// An async function whose task ended, its function having failed,
    /// before a call finds its firing's real-time limit passed is not
    /// abandoned: it returned in time, and its firing fails with its own
    /// failure, told once, nothing listed and no return told.
    #[test]
    fn an_async_function_whose_task_ended_before_a_call_finds_its_limit_is_not_abandoned() {
        use std::future::Future;
        use std::pin::Pin;
        use std::task::{Context, Waker};

        let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
        let (mut net, work, inbox, tasks) = late_pen(&hand, false, true);
        let firing = net.fire(work).unwrap().expect("named");
        let mut task = tasks.lock().unwrap().pop().expect("spawned");
        let polled = Pin::new(&mut task).poll(&mut Context::from_waker(Waker::noop()));
        assert!(polled.is_ready(), "the task ends");
        hand.move_on(Duration::from_secs(6));

        assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
        let Some(Outcome::Failed(failed)) = firing.outcome() else {
            panic!("failed, not {:?}", firing.outcome());
        };
        assert_eq!(failed.kind, FailureKind::TransitionFunction);
        assert_eq!(failed.error_text(), "the pen broke");
        assert!(net.abandoned().is_empty(), "nothing runs on");
        let told: Vec<bool> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed { abandoned, .. } => Some(abandoned),
                Event::FunctionReturned { .. } => panic!("nothing ran on"),
                _ => None,
            })
            .collect();
        assert_eq!(told, [false], "told once, not abandoned");
        assert_eq!(values(&net, inbox.id()), [7], "its token is back");
    }

    /// A refusal a transition function meets is judged as it is kept on its
    /// firing's hold, under the lock the engine takes as it abandons the
    /// function. Kept before, the abandonment takes it off the hold, to tell
    /// after what ended the firing. Met after, the function is answered it
    /// all the same, but nothing of it is kept on the hold for a later
    /// reader, a write refused for the abandonment itself included.
    #[test]
    fn a_refusal_met_once_its_function_is_abandoned_leaves_nothing_on_the_hold() {
        use std::sync::Arc;

        use crate::encapsulated::{Mark, Reaching};
        use crate::firing::FunctionWatch;
        use crate::{FiringId, NetError, PlaceId};

        let net = NetBuilder::new().build().expect("a net");
        let refused = || NetError::NoSuchPlace {
            place: PlaceId::new(3),
        };
        for before in [true, false] {
            let watch = Arc::new(FunctionWatch::new(
                FiringId::new(1),
                std::time::Duration::from_secs(5),
                net.clock.shared(),
            ));
            let mut hold = None;
            let reach = || {
                let reaching = Reaching {
                    reaches: Arc::from(Vec::new()),
                    rules: Arc::from(Vec::new()),
                    transition: "File".to_owned(),
                    transition_id: TransitionId::new(0),
                    arcs: Vec::new(),
                    took: Vec::new(),
                };
                (reaching, Vec::new())
            };
            let _mark = Mark::by_arc(&mut hold, reach, 0, &watch);
            let hold = hold.expect("made at the first lending");
            assert!(watch.begin(), "before {before}: the function starts");
            if before {
                hold.refuse_write(net.id(), refused());
            }
            assert!(watch.abandon(true), "before {before}: abandoned as it runs");
            if !before {
                let answered = hold.refuse_write(net.id(), refused());
                assert_eq!(answered.to_string(), refused().to_string(), "its own");
                assert!(matches!(
                    hold.refuse_if_abandoned("put a token into", PlaceId::new(0), || {
                        ("Notes".to_owned(), net.id(), "Pen".to_owned())
                    }),
                    Err(NetError::FiringAbandoned { .. })
                ));
            }
            let told = watch
                .take_came_to()
                .map(|came_to| came_to.later.error.to_string());
            assert_eq!(
                told,
                before.then(|| refused().to_string()),
                "before {before}: told after what ended the firing"
            );
            assert!(hold.take_refusal().is_none(), "before {before}");
            assert_eq!(
                hold.refused_nets().is_some(),
                before,
                "before {before}: the nets the told refusal names, and no others"
            );
        }
    }

    /// A function's result dropped instead of landed, the function having
    /// failed in time: the drop, then what the function failed with, its
    /// own failure the drop's source.
    #[test]
    fn a_dropped_result_tells_its_function_s_failure_after_the_drop() {
        let (mut net, work, inbox, _) = pen(false);
        let (done, came) = mpsc::channel();
        net.launch_by_hand(work)
            .expect("enabled")
            .start(move |completed| done.send(completed).expect("the test listens"));
        drop(
            came.recv_timeout(Duration::from_secs(20))
                .expect("the function returns"),
        );
        let ended = net.catch_up().unwrap();
        let Some(Outcome::Failed(failed)) = ended[0].outcome() else {
            panic!("dropped, not {:?}", ended[0].outcome());
        };
        assert_eq!(failed.kind, FailureKind::Cancelled);
        assert_eq!(
            failed.error_text(),
            format!(
                "{}; then its transition function failed: the pen broke",
                super::DROPPED
            )
        );
        assert!(std::error::Error::source(&*failed.error).is_some_and(|own| own.is::<PenBroke>()));
        assert_eq!(values(&net, inbox.id()), [7], "its token is back");
    }

    /// Wakes the thread that polls a task.
    struct Unpark(std::thread::Thread);

    impl std::task::Wake for Unpark {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.unpark();
        }
    }

    /// An async function whose executor lets go of its task while
    /// [`Launched::run`] waits for it: landed, its firing fails as at any
    /// other call, by its limit, which had passed by then, the letting go
    /// after it, or, let go of in time, as cancelled; a try is left and none
    /// follows.
    #[test]
    fn a_task_let_go_of_while_its_firing_is_waited_for_is_judged_as_it_was_let_go_of() {
        use std::future::Future;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::task::{Context, Waker};

        for late in [true, false] {
            let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
            let mut b = NetBuilder::new();
            b.clock(crate::Clock::real().source(hand.clone()));
            let inbox = b.place::<u32>("Inbox");
            b.seed(inbox, [7]);
            let begun = Arc::new(AtomicBool::new(false));
            let begins = Arc::clone(&begun);
            let work = b
                .transition_async(
                    "Work",
                    (TakeArc::new(inbox).named("inbox"),),
                    (),
                    move |n: crate::Loan<u32>| {
                        let begins = Arc::clone(&begins);
                        async move {
                            let _n = n;
                            begins.store(true, Ordering::SeqCst);
                            std::future::pending::<()>().await;
                        }
                    },
                )
                .real_time_limit(Duration::from_secs(5))
                .tries(2)
                .id();
            let mut net = b.build().expect("one transition");
            let (hands, tasks) = mpsc::channel::<crate::FiringTask>();
            net.set_spawner(crate::Spawner::on_own_threads(move |task| {
                hands.send(task).expect("the executor listens");
                Ok(())
            }))
            .unwrap();
            let moves = hand.clone();
            let executor = std::thread::spawn(move || {
                let mut task = Box::pin(tasks.recv().expect("a task"));
                let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
                loop {
                    let polled = task.as_mut().poll(&mut Context::from_waker(&waker));
                    assert!(polled.is_pending());
                    if begun.load(Ordering::SeqCst) {
                        break;
                    }
                    // Woken as its job comes.
                    std::thread::park();
                }
                if late {
                    moves.move_on(Duration::from_secs(6));
                }
                drop(task);
            });
            let completed = net.launch_by_hand(work).expect("enabled").run();
            executor.join().unwrap();
            hand.move_on(Duration::from_secs(6));
            let Err((NetError::FiringFailed(failure), None)) =
                net.land(completed).map_err(LandError::into_parts)
            else {
                panic!("late {late}: it fails for good");
            };
            let let_go = super::LetGo::default().to_string();
            if late {
                assert_eq!(failure.kind, FailureKind::TimedOut);
                assert_eq!(
                    failure.later.as_ref().map(|later| later.error.to_string()),
                    Some(let_go)
                );
            } else {
                assert_eq!(failure.kind, FailureKind::Cancelled);
                assert_eq!(failure.error_text(), let_go);
            }
            assert!(net.firings_between_tries().is_empty(), "late {late}");
            assert_eq!(net.count(inbox.id()), 1, "late {late}: its token is back");
        }
    }

    /// Which came first, the engine giving a firing up at its limit or its
    /// executor letting go of its task, decides whose doing it is: the
    /// engine's, which leaves the firing its tries, or the executor's. One
    /// let go of in time runs out of nothing after that, and no wait for it
    /// ends by the time.
    #[test]
    fn an_executor_lets_go_only_of_a_task_the_engine_had_not_given_up() {
        use crate::firing::FunctionWatch;
        use crate::firing::hand_over::Overdue;

        for (moved, given_up, late) in [
            (true, true, false),
            (true, false, true),
            (false, false, false),
        ] {
            let case = format!("time passed {moved}, given up {given_up}");
            let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
            let mut b = NetBuilder::new();
            b.clock(crate::Clock::real().source(hand.clone()));
            let net = b.build().expect("a net");
            let watch =
                FunctionWatch::new(FiringId::new(1), Duration::from_secs(5), net.clock.shared());
            watch.launch(Value::None, net.now(), None);
            assert!(watch.begin(), "{case}");
            if moved {
                hand.move_on(Duration::from_secs(6));
            }
            if given_up {
                assert_eq!(watch.overdue(), Overdue::Yes { running: true }, "{case}");
            }
            watch.let_go_by_executor();
            assert!(watch.let_go(), "{case}");
            assert_eq!(watch.let_go_late(), late, "{case}");
            assert_eq!(watch.returned(), late, "{case}");
            hand.move_on(Duration::from_secs(6));
            if moved {
                assert_eq!(
                    watch.overdue(),
                    Overdue::Yes { running: given_up },
                    "{case}"
                );
            } else {
                assert!(watch.let_go_in_time(), "{case}");
                assert_eq!(watch.overdue(), Overdue::No, "{case}");
                assert_eq!(watch.ends_in(), Duration::MAX, "{case}");
            }
        }
    }

    /// A try that `run` gave up on at its real-time limit, a try left and
    /// its wait failing as it lands, fails its firing as a net function's
    /// failure; its function, abandoned, is listed as out of time, which is
    /// why it was let go.
    #[test]
    fn a_try_given_up_at_its_limit_whose_wait_fails_is_abandoned_as_timed_out() {
        let gate = Gate::default();
        let held = gate.clone();
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [7]);
        let never = crate::Timing::wait_function("never", (), |_: crate::SystemTime, _: u32| None);
        let work = b
            .transition(
                "Work",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                move |n: Lent<u32>| {
                    held.pass();
                    (n.pass_on(),)
                },
            )
            .real_time_limit(Duration::from_millis(20))
            .tries(2)
            .wait_between_tries(never)
            .id();
        let mut net = b.build().expect("one transition");

        let completed = net.launch_by_hand(work).expect("enabled").run();
        match net.land(completed).map_err(LandError::into_parts) {
            Err((NetError::FiringFailed(failure), None)) => {
                assert_eq!(failure.kind, FailureKind::NetFunction);
                assert!(failure.error.is::<crate::WaitFailed>(), "{failure}");
            }
            other => panic!("expected the wait's failure, got {other:?}"),
        }
        let abandoned = net.abandoned();
        assert_eq!(abandoned.len(), 1, "its function runs on");
        assert_eq!(abandoned[0].kind, FailureKind::TimedOut);
        gate.open();
    }

    /// An import notices nothing, so it is refused while a dropped firing
    /// is in flight, and changes nothing; once a call that lands has ended
    /// it, the import goes ahead.
    #[cfg(feature = "serde")]
    #[test]
    fn an_import_is_refused_while_a_dropped_firing_is_in_flight() {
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
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let mut net = b.build().expect("builds");
        net.record_events(true);
        drop(net.launch_by_hand(copy).expect("enabled"));
        net.drain_events().for_each(drop);
        assert!(matches!(
            net.import_marking(&crate::Marking::new()),
            Err(crate::CommandError::Net(NetError::InFlight { transition, .. })) if transition == copy
        ));
        assert_eq!(net.drain_events().count(), 0, "refused, nothing changed");
        assert_eq!(net.in_flight(), [copy]);
        net.catch_up().unwrap();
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

    thread_local! {
        /// What [`park`] was handed on this thread, for [`run_parked`].
        static PARKED: std::cell::RefCell<Vec<Box<dyn FnOnce() + Send>>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    /// A thread starter that starts nothing yet: it keeps the work for
    /// [`run_parked`], so that the test chooses when a transition
    /// function's thread runs.
    fn park(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
        PARKED.with_borrow_mut(|parked| parked.push(work));
        Ok(())
    }

    /// Runs here what [`park`] kept, as the threads it stood for would.
    fn run_parked() {
        for work in PARKED.with_borrow_mut(std::mem::take) {
            work();
        }
    }

    /// A firing that fails before the thread it was handed to has called
    /// its function abandons the function, which never runs: the thread
    /// holds the firing's shares of its tokens until it gets to run and
    /// lets go. The tokens stay in use, and the net launches nothing, until
    /// the net finds the thread done with the firing, at a call on the net:
    /// a reading never finds them free as the thread lets go, so what the
    /// net keeps never goes stale, and the next call frees them and tells
    /// the return. Cancelled, and out of time, with the net checking what
    /// it keeps.
    #[test]
    fn tokens_a_failed_firing_held_come_free_at_a_call_once_its_thread_is_done() {
        for timed_out in [false, true] {
            let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
            let hand = crate::ManualTime::new(start);
            let mut b = NetBuilder::new();
            b.clock(crate::Clock::real().source(hand.clone()));
            let job = b.place::<u32>("Job");
            let tools = b.place::<u32>("Tools");
            let done = b.place::<u32>("Done");
            b.seed(job, [1]);
            b.seed(tools, [7]);
            let work = b
                .transition(
                    "Work",
                    (
                        TakeArc::new(job).named("job"),
                        ReadArc::new(tools).named("tools"),
                    ),
                    (done.named("done").passing_on("job"),),
                    |n: Lent<u32>, _: &u32| (n.pass_on(),),
                )
                .real_time_limit(Duration::from_secs(60))
                .id();
            let take_tools = b
                .transition(
                    "TakeTools",
                    (TakeArc::new(tools).named("tools"),),
                    (done.named("done").passing_on("tools"),),
                    |n: Lent<u32>| (n.pass_on(),),
                )
                .id();
            let mut net = b.build().unwrap();
            net.check_kept_answers(true);
            net.record_events(true);
            net.set_thread_starter(park);
            net.fire(work).unwrap().expect("launched");

            let ended = if timed_out {
                hand.move_on(Duration::from_secs(61));
                net.catch_up().unwrap()
            } else {
                net.cancel_in_flight()
            };
            let failed = ended[0].outcome().and_then(Outcome::failure).unwrap();
            let kind = if timed_out {
                FailureKind::TimedOut
            } else {
                FailureKind::Cancelled
            };
            assert_eq!(failed.kind, kind, "timed out: {timed_out}");
            if timed_out {
                assert_eq!(
                    failed.error.to_string(),
                    "firing 1 of transition \"Work\" ran out of its real_time_limit of 60 s: \
                     its function, abandoned, has not returned, and no net launches beside it \
                     until it returns"
                );
            }
            assert_eq!(net.count(job.id()), 1, "its token is back");
            assert_eq!(
                net.abandoned().len(),
                1,
                "handed to its thread, it had begun"
            );
            assert!(net.function_still_running().is_some());
            for _ in 0..2 {
                let status = net.transition_status(work).unwrap();
                assert_eq!(status.enabling_degree, 0, "timed out: {timed_out}");
                assert!(status.waiting_for_free_token);
                assert_eq!(
                    net.transition_status(take_tools).unwrap().enabling_degree,
                    0,
                    "read still"
                );
                // The thread gets to run: it lets go of the function uncalled.
                run_parked();
            }
            net.drain_events().for_each(drop);
            net.catch_up().unwrap();
            assert!(
                matches!(
                    net.drain_events().collect::<Vec<_>>()[..],
                    [Event::FunctionReturned { firing, .. }] if firing == FiringId::new(1)
                ),
                "its return is told at the call"
            );
            assert!(net.abandoned().is_empty());
            let status = net.transition_status(work).unwrap();
            assert_eq!(status.enabling_degree, 1, "timed out: {timed_out}");
            assert!(!status.waiting_for_free_token);
            assert_eq!(
                net.transition_status(take_tools).unwrap().enabling_degree,
                1
            );
        }
    }
}
