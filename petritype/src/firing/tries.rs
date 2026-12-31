//! A firing that tries again ([`TransitionBuilder::tries`]): a try whose
//! function fails, or runs out of its real-time limit, is followed by the
//! next while tries remain. Between tries the firing is kept as a
//! reservation is, its tokens and its room held, no thread taken; its next
//! try launches in a call that lands and fails firings once it is due.
//!
//! [`TransitionBuilder::tries`]: crate::TransitionBuilder::tries

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Weak};

use crate::clock::{DueKind, LandingBegan, SystemTime};
use crate::encapsulated::{Hold, RefusedNets};
use crate::error::{
    FiringFailed, HeldLate, LaterFailure, NetError, Panicked, Stays, WaitFailed, failure_text,
};
use crate::event::{Event, FailureKind, InputToken};
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::limits::{LeftBehind, RoomReserved};
use crate::net::Net;
use crate::observe::resume;
use crate::transition::{BetweenTries, Flight, FlightMark, Stage};

use super::fire::one_ends_a_run;
use super::hand_over::SharedError;
use super::{Arg, Firing, FunctionWatch, Holding, Launched, Seat, Seats, Unseated};

/// When a firing's next try is due: the instant its last try was found
/// failed, the start its wait counts from, and the instant its wait
/// answers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NextTry {
    pub(crate) failed_at: SystemTime,
    pub(crate) at: SystemTime,
}

/// A try that failed and is followed by another: how it failed and what
/// failed after that in the try, each with the nets a refusal it is names,
/// whether its function is abandoned, not yet returned, its watch, the
/// firing's hold on the nets it took, and when the next try is due.
pub(crate) struct Tried {
    pub(crate) kind: FailureKind,
    pub(crate) error: SharedError,
    pub(crate) nets: Option<RefusedNets>,
    pub(crate) later: Option<Box<LaterFailure>>,
    pub(crate) later_nets: Option<RefusedNets>,
    pub(crate) abandoned: bool,
    pub(crate) watch: Arc<FunctionWatch>,
    pub(crate) hold: Option<Arc<Hold>>,
    pub(crate) next_try: NextTry,
}

/// A firing between tries, as a reader is told it: shaped as a firing in
/// flight ([`FiringInFlight`](crate::FiringInFlight)), with the tries made
/// so far and when the next is due
/// ([`Net::firings_between_tries`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FiringBetweenTries {
    /// The firing's id.
    pub firing: FiringId,
    /// Its transition.
    pub transition: TransitionId,
    /// When its first try was launched, on the net's clock.
    pub launched_at: SystemTime,
    /// For a timed transition, the due instant it was chosen for.
    pub due_at: Option<SystemTime>,
    /// Its net-time deadline, worked out at its first launch, where its
    /// transition declares one: it covers its tries and its waits.
    pub deadline_at: Option<SystemTime>,
    /// Every token it took or reads, as a firing in flight's.
    pub tokens: Vec<InputToken>,
    /// The room it holds, as a firing in flight's.
    pub room_reserved: Vec<RoomReserved>,
    /// What its limits left behind, as a firing in flight's.
    pub left_behind: Vec<LeftBehind>,
    /// For a batch firing, its times, as a firing in flight's; `None` for
    /// any other.
    pub times: Option<u64>,
    /// How many tries have been launched: 1 after the first failed.
    pub try_number: u32,
    /// When its next try is due, on the net's clock, or would have been, where
    /// its cancel was asked: it then launches none.
    pub next_try_at: SystemTime,
    /// Whether its cancel was asked
    /// ([`cancel_in_flight`](Net::cancel_in_flight)), its net held by a
    /// firing or an abandoned function: it ends as cancelled at the first call
    /// that lands once the net is let go.
    pub cancel_asked: bool,
}

/// A try due in a net of a tree, as [`Net::each_try_due`] found it: when
/// it came due, where the walk came to its net, whether its firing's
/// deadline has passed since the call landed, its firing and its transition
/// there, and the way down to that net.
pub(crate) struct DueTry {
    at: SystemTime,
    order: usize,
    late: bool,
    pub(crate) firing: FiringId,
    pub(crate) transition: TransitionId,
    pub(crate) way: crate::deep::Way,
}

/// How the launching of the tries due goes on after one of them
/// ([`Net::each_try_due`]).
pub(crate) enum Went {
    /// With the next: it waits still.
    On,
    /// With the next: it launched, its function running on.
    Launched,
    /// It ran here and landed, or its firing failed: what it gave back may
    /// let a try before the next launch, so they are looked for afresh.
    Moved,
    /// Nothing more launches.
    Stop,
}

/// How a call looks for the tries due before anything of its own
/// (`firing.md` 27), and for whom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Looks {
    /// Once, for a call of the program's.
    Once,
    /// Once, for a run, in which none launches after a failure that ends it
    /// (`firing.md` 4).
    OnceInARun,
    /// As [`OnceInARun`](Looks::OnceInARun), for a run that fires one firing
    /// at a time and is about to choose: again until none is due.
    UntilNoneDue,
}

/// What a call runs an inline firing's next tries with, where one is due at
/// the instant the last failed ([`Net::try_again`]): no seat but the
/// calling thread's, each try launched, and the firing where it failed as
/// one was to launch, added to what the call launched, with `way`, the way
/// down to its net.
pub(super) struct Again<'c> {
    pub(super) launched: &'c mut Vec<Firing>,
    pub(super) way: &'c [crate::deep::Level],
}

impl Seats for Again<'_> {
    fn can_start(&self, _net: &Net, _transition: TransitionId) -> bool {
        true
    }

    fn seat(&mut self, _net: &Net, _transition: TransitionId) -> Result<Option<Seat>, Unseated> {
        Ok(Some(Seat::Inline))
    }

    fn launched(&mut self, _net: &Net, firing: Firing) {
        self.launched.push(along(self.way, firing));
    }

    fn reserved(&mut self, _net: &Net, firing: Firing) {
        self.launched.push(along(self.way, firing));
    }

    fn tried(&mut self, _net: &Net, firing: Firing) {
        self.launched.push(along(self.way, firing));
    }

    fn ended(&mut self, _net: &Net, firing: Firing) {
        self.launched.push(along(self.way, firing));
    }
}

impl Net {
    /// When the next try of firing `firing` of `transition` is due, its try
    /// `try_number` found failed now: what its wait answers, worked out
    /// from the parameters as they are, or why the wait failed.
    pub(crate) fn next_try_due(
        &self,
        transition: TransitionId,
        firing: FiringId,
        try_number: u32,
    ) -> Result<NextTry, WaitFailed> {
        let failed_at = self.now();
        let at = self.wait_from(transition, firing, try_number, failed_at)?;
        Ok(NextTry { failed_at, at })
    }

    /// What the wait of `transition` answers for try `try_number` of
    /// `firing`, found failed at `failed_at`.
    fn wait_from(
        &self,
        transition: TransitionId,
        firing: FiringId,
        try_number: u32,
        failed_at: SystemTime,
    ) -> Result<SystemTime, WaitFailed> {
        let slot = &self.transitions[transition.0 as usize];
        let failed = |panic| WaitFailed {
            firing,
            transition,
            name: slot.name.clone(),
            panic,
        };
        let Some(wait) = slot.wait_between_tries.as_ref() else {
            return Err(failed(None));
        };
        let answer = catch_unwind(AssertUnwindSafe(|| {
            wait.next_try_due(failed_at, try_number, &self.params)
        }));
        match answer {
            Ok(Some(at)) => Ok(at),
            Ok(None) => Err(failed(None)),
            Err(payload) => Err(failed(Some(Panicked::from_payload(payload).message))),
        }
    }

    /// Keeps `flight`, of `transition`, whose try failed as `tried` says,
    /// between tries: back among its transition's firings, its room held
    /// again, its function listed as abandoned if it has not returned, and the
    /// firing as its next try takes it up kept, with its tokens as their
    /// places keep them, a mark of its own and a watch for the next try.
    /// Its [`TryFailed`](Event::TryFailed) is told, with what its error
    /// said beside it, for a caller that names nets its own way, and the try
    /// is kept as that tells it, for a deadline, a cancel or a copy that
    /// ends the firing between tries to tell after itself.
    pub(crate) fn go_between_tries(
        &mut self,
        transition: TransitionId,
        mut flight: Flight,
        tried: Tried,
    ) {
        let Tried {
            kind,
            error,
            nets,
            later,
            later_nets,
            abandoned,
            watch,
            hold,
            next_try,
        } = tried;
        let index = transition.0 as usize;
        let id = flight.id;
        let try_number = flight.try_number;
        // Its room, given back as the try ended, is held again.
        self.reserve_room(&flight.room);
        if let Some(hold) = &hold {
            hold.resumed();
        }
        let launched_at = flight
            .launched_at()
            .expect("a firing whose try failed was launched");
        // An abandoned function keeps what the firing read in use until it
        // returns, beside the firing's own hold on it.
        if abandoned {
            let shares = flight.shares.iter().map(Arc::clone).collect();
            self.abandon(
                (
                    id,
                    transition,
                    kind,
                    watch.launched_at().unwrap_or(launched_at),
                ),
                Arc::clone(&watch),
                (flight.reading.clone(), shares),
            );
        }
        // The firing as its next try takes it up: each token it took as its
        // place keeps it, each it reads by the net's own share.
        let taken: Vec<Holding> = flight
            .consumed
            .iter()
            .map(|&(place, token)| {
                let carried = crate::net::slot_of(&self.places, place)
                    .is_some_and(|slot| slot.meta.nested.is_some());
                Holding {
                    value: Arc::clone(&self.kept(place, token).value),
                    carried,
                }
            })
            .collect();
        let reads = flight.shares.iter().map(Arc::clone).collect();
        // The try as its `TryFailed` tells it, kept for what ends the firing
        // between tries to tell after itself.
        let last = LaterFailure::tried((kind, Arc::clone(&error), nets), later.clone(), later_nets);
        let next = Arc::new(FunctionWatch::for_try(&watch, try_number + 1));
        let mark = Arc::new(FlightMark);
        flight.mark = Arc::downgrade(&mark);
        flight.watch = Arc::clone(&next);
        flight.hold = hold.as_ref().map_or_else(Weak::new, Arc::downgrade);
        let launched = Launched {
            net: self.id,
            transition,
            id,
            hold,
            taken,
            reads,
            function: self.transitions[index].function.clone(),
            args: Arg::shape_of(&flight.shape),
            seat: None,
            watch: next,
            end: Arc::clone(&flight.end),
            mark,
        };
        flight.stage = Stage::BetweenTries(Box::new(BetweenTries {
            launched,
            launched_at,
            failed_at: next_try.failed_at,
            next_try_at: next_try.at,
            wait_failed: None,
            launch_value: watch.launch_value().clone(),
            tried: last,
        }));
        flight.end.between_tries(try_number + 1);
        // Back among its transition's firings, which are kept in the order
        // of their ids.
        let slot = &mut self.transitions[index];
        let at = slot.flights.partition_point(|each| each.id.0 < id.0);
        slot.flights.insert(at, flight);
        self.tell_subnets(transition, id);
        self.mark_transition(transition);
        let told = TransitionId::of(self.family(), index);
        self.emit_said(|| {
            let said = crate::said::Said::of_failure(
                (&*error, nets),
                later.as_deref().map(|later| (later, later_nets)),
                &watch.refused(),
            );
            (
                Event::TryFailed {
                    firing: id,
                    transition: told,
                    try_number,
                    kind,
                    error: failure_text(&*error, later.as_deref()),
                    next_try_at: next_try.at,
                    abandoned,
                },
                said.map(Box::new),
            )
        });
    }

    /// Whether a firing of this net's own is between tries.
    pub(crate) fn has_between_tries(&self) -> bool {
        self.transitions.iter().any(|slot| slot.has_between_tries())
    }

    /// The next try of each firing of this net's own between tries that is
    /// due by the clock's reading and would launch in a round, a thread for
    /// it apart, in the order they launch: its transition switched on, its
    /// cancel not asked, its wait not failed, and its net-time deadline, where it has one, still
    /// ahead, a firing past it being failed rather than tried.
    pub(crate) fn tries_that_would_launch(&self) -> Vec<(SystemTime, FiringId, TransitionId)> {
        if !self.has_between_tries() {
            return Vec::new();
        }
        let now = self.now();
        let mut due = self.due_tries(now);
        due.retain(|&(_, id, transition)| {
            self.transitions[transition.0 as usize]
                .flight(id)
                .and_then(|flight| flight.watch.deadline_at())
                .is_none_or(|deadline| now < deadline)
        });
        due
    }

    /// Each firing of this net's own between tries whose next try is due
    /// and may launch, by the order they launch in: the earliest due
    /// first, then the lower firing id. One whose transition is switched
    /// off waits, as one whose wait failed does, for the sweep to fail it;
    /// one whose cancel was asked launches none.
    ///
    /// Due by `now`, a reading of the clock, and by the instant a run that
    /// goes was given; none once that has passed, but in the run's last
    /// round (`time.md` 21).
    fn due_tries(&self, now: SystemTime) -> Vec<(SystemTime, FiringId, TransitionId)> {
        let clock = self.clock.shared();
        let by = clock.due_by(now);
        let launches = clock.run_launches();
        let mut due: Vec<(SystemTime, FiringId, TransitionId)> = self
            .transitions
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.switched_on)
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .filter(|flight| !flight.is_left())
                    .filter_map(move |flight| match &flight.stage {
                        Stage::BetweenTries(between)
                            if between.wait_failed.is_none() && between.next_try_at <= now =>
                        {
                            Some((
                                between.next_try_at,
                                flight.id,
                                TransitionId::new(index as u32),
                            ))
                        }
                        _ => None,
                    })
            })
            .collect();
        due.retain(|&(at, ..)| {
            let launches = launches && at <= by;
            if !launches {
                clock.held_a_try_back();
            }
            launches
        });
        due.sort_unstable_by_key(|&(at, id, _)| (at, id.0));
        due
    }

    /// Each firing of this net's own between tries whose net-time deadline
    /// is at or before `by`, whatever its transition's switch says, by firing
    /// id, with that instant and its transition; none whose cancel was asked,
    /// which ends as cancelled.
    pub(crate) fn deadlines_passed_by(
        &self,
        by: SystemTime,
    ) -> Vec<(SystemTime, FiringId, TransitionId)> {
        if !self.has_between_tries() {
            return Vec::new();
        }
        let mut passed: Vec<(SystemTime, FiringId, TransitionId)> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| slot.flights.iter().map(move |flight| (index, flight)))
            .filter(|(_, flight)| flight.is_between_tries())
            .filter_map(|(index, flight)| {
                let at = flight.deadline_due().filter(|at| *at <= by)?;
                Some((at, flight.id, TransitionId::new(index as u32)))
            })
            .collect();
        passed.sort_unstable_by_key(|&(_, id, _)| id.0);
        passed
    }

    /// Each firing of this net's own that waits and that a call that lands
    /// ends once its net is let go, though no function of it runs, by firing
    /// id: one a cancel left ([`Flight::is_left`]), and one between tries whose
    /// net-time deadline is at or before `by`, whatever its transition's
    /// switch says.
    fn waits_over_by(&self, by: SystemTime) -> Vec<(FiringId, TransitionId)> {
        let mut over: Vec<(FiringId, TransitionId)> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| slot.flights.iter().map(move |flight| (index, flight)))
            .filter(|(_, flight)| {
                flight.is_left()
                    || flight.is_between_tries()
                        && flight.watch.deadline_at().is_some_and(|at| at <= by)
            })
            .map(|(index, flight)| (flight.id, TransitionId::new(index as u32)))
            .collect();
        over.sort_unstable_by_key(|(id, _)| id.0);
        over
    }

    /// Whether a cancel left a firing under way ([`Flight::is_left`]) in this
    /// net or in a net inside it, at any depth. Read afresh, since a cancel
    /// leaves one under a function that still reads its net, which marks
    /// nothing there but the tree's clock
    /// ([`cancel_asked`](crate::clock::SharedClock::cancel_asked)), asked
    /// first; a net where nothing is under way is not walked into.
    pub(crate) fn has_left(&self) -> bool {
        if !self.summary().is_under_way() {
            return false;
        }
        let own = self
            .transitions
            .iter()
            .flat_map(|slot| slot.flights.iter())
            .any(Flight::is_left);
        let mut left = own;
        self.each_at_work(&mut |inside, _| left = left || inside.net.has_left());
        left
    }

    /// Whether a firing of this net's own, its transition switched on or
    /// off, is between tries with a wait that has failed, a parameter having
    /// changed, which the next call that lands fails.
    pub(crate) fn has_a_failed_wait(&self) -> bool {
        self.transitions
            .iter()
            .flat_map(|slot| slot.flights.iter())
            .any(|flight| {
                matches!(&flight.stage, Stage::BetweenTries(between) if between.wait_failed.is_some())
            })
    }

    /// The firing `firing` of `transition`, of this net, lets go of `tokens`,
    /// which it took or read, or its function does, `abandoned` for that
    /// reason: each firing in the nets they carry, at any depth, between tries
    /// with its net-time deadline read by the clock or passed, or in flight
    /// past that or its real-time limit, its function returned late or
    /// running still, notes that it held its net, the last to let go kept, for its failure to say
    /// (`nets-inside-nets.md` 20).
    pub(crate) fn lets_go(
        &self,
        tokens: impl Iterator<Item = (PlaceId, TokenId)>,
        (firing, transition): (FiringId, TransitionId),
        abandoned: Option<FailureKind>,
    ) {
        if !self.holds_nets {
            return;
        }
        let held = || HeldLate {
            firing,
            name: self.transition_name(transition),
            net: self.id,
            net_name: self.display_name(),
            abandoned,
        };
        for (place, token) in tokens {
            // A subnet that it read whole is let go too.
            if crate::place::is_whole_subnet(token) {
                self.subnet(place)
                    .into_iter()
                    .for_each(|net| net.note_held_late(&held));
            }
            for net in self.nets_of(place, token) {
                net.note_held_late(&held);
            }
        }
    }

    /// [`lets_go`](Net::lets_go) for the firings of this net and of each net
    /// inside it.
    fn note_held_late(&self, held: &dyn Fn() -> HeldLate) {
        let summary = self.summary();
        if summary.between_tries + summary.flights == 0 {
            return;
        }
        for (_, id, transition) in self.deadlines_passed_by(self.now()) {
            if let Some(flight) = self.transitions[transition.0 as usize].flight(id) {
                flight.watch.note_held_late(held());
            }
        }
        let flights = self.transitions.iter().flat_map(|slot| &slot.flights);
        for flight in flights.filter(|flight| !flight.is_waiting()) {
            if flight.watch.is_late() {
                flight.watch.note_held_late(held());
            }
        }
        self.each_at_work(&mut |inside, _| inside.net.note_held_late(held));
    }

    /// Launches the next try of firing `id` of `transition`, of this net,
    /// between tries and due: what every call that lands and fails firings
    /// does once it has, before anything new is chosen. It needs a seat
    /// within the thread limit `seats` keeps, and waits, due, while none is
    /// free. An inline try runs here; the caller lands it. The try launched
    /// is handed to `seats` ([`Seats::tried`]); true when it launched. A try
    /// whose copy of a net parameter panics fails its firing here, whatever
    /// tries remain, of kind [`ParameterCopy`](FailureKind::ParameterCopy),
    /// its tokens back, no seat taken and nothing launched; the firing,
    /// ended, is handed to `seats` ([`Seats::ended`]).
    ///
    /// # Errors
    ///
    /// [`Unseated`] when the system refuses it a thread with no call on a
    /// thread counted in the tree, so that no landing could give one back
    /// (`firing.md` 27), or no executor takes an async function's task
    /// (`firing.md` 14): the firing stays between tries, its try due.
    pub(crate) fn launch_due_try(
        &mut self,
        id: FiringId,
        transition: TransitionId,
        seats: &mut dyn Seats,
    ) -> Result<bool, Unseated> {
        let between = self.transitions[transition.0 as usize]
            .flight(id)
            .is_some_and(|flight| flight.is_between_tries());
        if !between || !seats.can_start(self, transition) {
            return Ok(false);
        }
        // An inline try before it may have taken a run past its instant, and
        // one due at once after a try that did is due past it.
        let clock = self.clock.shared();
        let by = clock.due_by(clock.now());
        let due_by_then = self.transitions[transition.0 as usize]
            .flight(id)
            .and_then(crate::transition::Flight::next_try_at)
            .is_some_and(|at| at <= by);
        if !due_by_then || !clock.run_launches() {
            clock.held_a_try_back();
            return Ok(false);
        }
        // The parameters the try is handed, copied before a seat is
        // taken: a copy that panics fails the firing, and an observer
        // that panics as it is told does so once the firing has ended.
        let params = match self.try_params(transition) {
            Ok(params) => params,
            Err(panicked) => {
                let (firing, told) =
                    self.keeping_panics(|net| net.fail_try_unlaunched(id, transition, panicked));
                seats.ended(self, firing);
                resume(told);
                return Ok(false);
            }
        };
        let seat = match seats.seat(self, transition) {
            Ok(Some(seat)) => seat,
            Err(refused) => return Err(refused.staying(Stays::BetweenTries(id))),
            Ok(None) => return Ok(false),
        };
        // An observer that panics at the launch does so once the try is
        // handed on.
        let (firing, told) = self.keeping_panics(|net| {
            let launched = net.launch_try(transition, id, (seat, params));
            net.start(launched)
        });
        seats.tried(self, firing);
        resume(told);
        Ok(true)
    }

    /// Whether the next try of firing `id` of `transition`, of this net,
    /// runs straight away in the call that ran the last one (`firing.md`
    /// 27): the transition is inline, and the try is due at the instant the
    /// last was found failed, no wait between them. Not where nothing may
    /// launch in this net, nor where its transition is switched off.
    pub(crate) fn tries_again_at_once(&self, id: FiringId, transition: TransitionId) -> bool {
        let slot = &self.transitions[transition.0 as usize];
        slot.inline
            && slot.switched_on
            && slot.flight(id).is_some_and(|flight| {
                matches!(&flight.stage, Stage::BetweenTries(between)
                    if between.wait_failed.is_none()
                        && between.next_try_at == between.failed_at)
            })
            && self.refuse_while_abandoned().is_ok()
            && self.refuse_while_held().is_ok()
    }

    /// Runs the next try of firing `id` of `transition`, of this net, whose
    /// try has just failed here, where it is due at once
    /// ([`tries_again_at_once`](Net::tries_again_at_once)), and lands it,
    /// and so on until the firing ends or a wait follows a try. It looks
    /// for no other try due, and fails no other firing.
    ///
    /// # Errors
    ///
    /// As [`launch_due_try`](Net::launch_due_try)'s, which an inline try
    /// meets none of.
    pub(super) fn try_again(
        &mut self,
        id: FiringId,
        transition: TransitionId,
        seats: &mut dyn Seats,
    ) -> Result<(), Unseated> {
        while self.tries_again_at_once(id, transition)
            && self.launch_due_try(id, transition, seats)?
        {
            self.land_try(id);
        }
        Ok(())
    }

    /// Lands the try of firing `id` of this net that just ran here, and
    /// nothing else. An observer that panics as it is told does so once the
    /// landing is whole.
    pub(crate) fn land_try(&mut self, id: FiringId) {
        let ((), told) = self.keeping_panics(|net| net.land_alone(id));
        resume(told);
    }

    /// [`launch_due_try`](Net::launch_due_try), an inline try landed, and
    /// tried again at once where it says so ([`try_again`](Net::try_again)):
    /// whether the firing's try landed or failed here, `None` where none
    /// launched.
    pub(super) fn launch_and_land_due_try(
        &mut self,
        id: FiringId,
        transition: TransitionId,
        seats: &mut dyn Seats,
    ) -> Result<Option<bool>, Unseated> {
        if !self.launch_due_try(id, transition, seats)? {
            return Ok(None);
        }
        let lands = self.lands_at_launch(transition, id);
        if lands {
            self.land_try(id);
            self.try_again(id, transition, seats)?;
        }
        Ok(Some(lands))
    }

    /// One look for the tries due in this net and in every net inside it, at
    /// any depth (`firing.md` 27), each handed to `launch`, with this net,
    /// in the order they launch: the earliest due first, the tree sharing
    /// one clock; then the net a walk down the tree comes to first, a net
    /// before the nets inside it; then the lower firing id. None of a net
    /// held still, nor of the nets inside it ([`Net::holds_still`]), nor of
    /// a net where a function the engine abandoned runs; `above` holds the
    /// nets held from around this one. Each net the look comes to is handed
    /// to `sweep` first, which may fail what is out of time there, a firing
    /// past its deadline among them.
    ///
    /// Due by the clock's reading as the look begins. Once a try has landed
    /// or its firing has failed here, the walk is made afresh, since what
    /// that gave back may let a try before it launch; but what came due
    /// meanwhile, the clock going on, is not looked for: the next call that
    /// lands finds it. A run about to choose, `until_none_due`, looks again
    /// instead, by the clock's reading then, until a look launches and ends
    /// nothing. Nor does a deadline that passed meanwhile fail a
    /// firing here, but one whose try was due as the look began, whose try
    /// then does not launch. In a net a firing held with its token as the
    /// look began, a firing whose deadline had passed then, or that a cancel
    /// left, ends once a try has let that net go
    /// (`nets-inside-nets.md` 20). Hands back those firings,
    /// ended, each with the way down to its net; `launch` is handed those
    /// ended so far.
    pub(crate) fn each_try_due(
        &mut self,
        until_none_due: bool,
        above: &mut Vec<NetId>,
        sweep: &mut dyn FnMut(&mut Net),
        launch: &mut dyn FnMut(&mut Net, &DueTry, &[Firing]) -> Went,
    ) -> Vec<Firing> {
        let held = self.refuse_while_held().is_err();
        let mut looked = self.now();
        let mut went = false;
        let mut ended = Vec::new();
        let mut first = true;
        'look: loop {
            let mut sweeps = |net: &mut Net| {
                if first {
                    sweep(net);
                }
            };
            let (due, past) = self.tries_due_down(held, above, &mut sweeps, looked);
            first = false;
            let mut late = false;
            for each in past.iter().chain(due.iter().filter(|each| each.late)) {
                let failed = self.within_way(&each.way, |inner: &mut Net, _: &[_]| {
                    inner.end_if_wait_over(each.firing, each.transition)
                });
                if let Ok(Some(firing)) = failed {
                    late = true;
                    ended.push(along(&each.way, firing));
                }
            }
            went |= late;
            if late {
                continue;
            }
            for each in due {
                match launch(self, &each, &ended) {
                    Went::On => {}
                    Went::Launched => went = true,
                    Went::Moved => {
                        went = true;
                        continue 'look;
                    }
                    Went::Stop => break 'look,
                }
            }
            if !(until_none_due && std::mem::take(&mut went)) {
                break;
            }
            looked = self.now();
        }
        ended
    }

    /// Every try due by `looked` that [`each_try_due`](Net::each_try_due)
    /// comes to, in the order it hands them over: `held` says whether this
    /// net is held still. Then every firing it comes to whose wait is over by
    /// `looked` ([`waits_over_by`](Net::waits_over_by)), whatever holds its
    /// net still, but for a firing that has its token, whose net the walk
    /// passes over.
    fn tries_due_down(
        &mut self,
        held: bool,
        above: &mut Vec<NetId>,
        sweep: &mut dyn FnMut(&mut Net),
        looked: SystemTime,
    ) -> (Vec<DueTry>, Vec<DueTry>) {
        let mut due = Vec::new();
        let mut past = Vec::new();
        let mut order = 0;
        self.due_down_from(
            &mut crate::deep::Way::new(),
            held,
            above,
            (sweep, looked),
            (&mut order, &mut due, &mut past),
        );
        due.sort_by_key(|each| (each.at, each.order, each.firing.0));
        (due, past)
    }

    /// [`tries_due_down`](Net::tries_due_down) from this net, `way` the way
    /// down to it, into `due` and `past`, `order` counting the nets the walk
    /// came to.
    fn due_down_from(
        &mut self,
        way: &mut crate::deep::Way,
        held: bool,
        above: &mut Vec<NetId>,
        (sweep, looked): (&mut dyn FnMut(&mut Net), SystemTime),
        (order, due, past): (&mut usize, &mut Vec<DueTry>, &mut Vec<DueTry>),
    ) {
        let here = *order;
        *order += 1;
        sweep(self);
        past.extend(
            self.waits_over_by(looked)
                .into_iter()
                .map(|(firing, transition)| DueTry {
                    at: looked,
                    order: here,
                    late: true,
                    firing,
                    transition,
                    way: way.clone(),
                }),
        );
        if !held
            && self.has_between_tries()
            && self.refuse_while_abandoned().is_ok()
            && self.refuse_while_held().is_ok()
        {
            due.extend(
                self.due_tries(looked)
                    .into_iter()
                    .map(|(at, firing, transition)| DueTry {
                        at,
                        order: here,
                        late: self.past_deadline(firing, transition),
                        firing,
                        transition,
                        way: way.clone(),
                    }),
            );
        }
        let mut inside = Vec::new();
        let left = self.clock.shared().cancel_asked();
        self.each_at_work(&mut |each, summary| {
            if summary.between_tries > 0 || (left && each.net.has_left()) {
                let still = held || self.holds_still(&each.step, each.net.id, above);
                let level = crate::deep::Level {
                    step: each.step,
                    id: each.net.id,
                };
                inside.push((level, still));
            }
        });
        let around = above.len();
        above.extend(self.holds.iter().map(|&(_, held)| held));
        for (level, still) in inside {
            way.push(level.clone());
            // A net no longer where it was listed, or one a firing reads, is
            // passed over.
            let _ = self.within_way(std::slice::from_ref(&level), |inner: &mut Net, _: &[_]| {
                inner.due_down_from(
                    way,
                    still,
                    above,
                    (&mut *sweep, looked),
                    (&mut *order, &mut *due, &mut *past),
                );
            });
            way.pop();
        }
        above.truncate(around);
    }

    /// The firings of this net's own between tries, in the order they were
    /// first launched: each with what a firing in flight is told with, the
    /// tries made so far and when its next try is due.
    pub fn firings_between_tries(&self) -> Vec<FiringBetweenTries> {
        let mut between: Vec<FiringBetweenTries> = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights.iter().filter_map(move |flight| {
                    let Stage::BetweenTries(between) = &flight.stage else {
                        return None;
                    };
                    Some(FiringBetweenTries {
                        firing: flight.id,
                        transition: TransitionId::of(self.family(), index),
                        launched_at: between.launched_at,
                        due_at: flight.due_at,
                        deadline_at: flight.watch.deadline_at(),
                        tokens: super::in_flight::tokens_of(flight),
                        room_reserved: flight.room_reserved.clone(),
                        left_behind: flight.left_behind.clone(),
                        times: flight.times,
                        try_number: flight.try_number,
                        next_try_at: between.next_try_at,
                        cancel_asked: flight.cancel_asked(),
                    })
                })
            })
            .collect();
        between.sort_by_key(|each| (each.launched_at, each.firing.0));
        between
    }

    /// Works the due instant of each firing's next try out again from the
    /// same start, a parameter having changed: one whose wait fails now is
    /// due at once, and failed at the next call that lands (a setting fails
    /// nothing).
    pub(crate) fn rework_waits(&mut self) {
        if !self.has_between_tries() {
            return;
        }
        let now = self.now();
        let mut answers = Vec::new();
        for (index, slot) in self.transitions.iter().enumerate() {
            for flight in &slot.flights {
                if let Stage::BetweenTries(between) = &flight.stage {
                    let transition = TransitionId::new(index as u32);
                    let answer =
                        self.wait_from(transition, flight.id, flight.try_number, between.failed_at);
                    answers.push((index, flight.id, answer));
                }
            }
        }
        for (index, id, answer) in answers {
            let slot = &mut self.transitions[index];
            let Some(flight) = slot.flights.iter_mut().find(|flight| flight.id == id) else {
                continue;
            };
            if let Stage::BetweenTries(between) = &mut flight.stage {
                match answer {
                    Ok(at) => {
                        between.next_try_at = at;
                        between.wait_failed = None;
                    }
                    Err(failed) => {
                        between.next_try_at = now;
                        between.wait_failed = Some(failed);
                    }
                }
            }
        }
    }

    /// The failure `failed` of a firing of `transition` as it ends: marked
    /// as switching its transition off where its transition says so and
    /// the failure is not a cancel. Asked before the failure is kept and
    /// told.
    pub(crate) fn marks_switch(&self, transition: TransitionId, failed: &mut FiringFailed) {
        failed.switched_off = failed.kind != FailureKind::Cancelled
            && self.transitions[transition.0 as usize].switches_off_when_failed();
    }

    /// Switches `transition` off for a failure that says so, once that
    /// failure is told, telling the switch as any switch is told.
    pub(crate) fn switch_off_for(&mut self, transition: TransitionId, failed: &FiringFailed) {
        if failed.switched_off && self.transitions[transition.0 as usize].switched_on {
            let _ = self.switch_off(transition);
        }
    }

    /// The firing between tries `firing`, of this net, as its handle.
    pub(crate) fn firing_between_tries(&self, firing: FiringId) -> Option<Firing> {
        self.transitions
            .iter()
            .enumerate()
            .find_map(|(index, slot)| {
                slot.flight(firing)
                    .filter(|flight| flight.is_between_tries())
                    .map(|flight| {
                        Firing::own(
                            (self.id, self.family()),
                            firing,
                            TransitionId::of(self.family(), index),
                            Arc::clone(&flight.end),
                        )
                    })
            })
    }
}

impl Net {
    /// The first firing of this net's own between tries, in the order of
    /// ids, whose transition is switched off, which no clock launches, with
    /// its transition's index: `None` where none is. One whose cancel was
    /// asked waits for no switch.
    pub(crate) fn switched_off_between_tries(&self) -> Option<(FiringId, usize)> {
        if !self.has_between_tries() {
            return None;
        }
        self.transitions
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.switched_on)
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .filter(|flight| flight.is_between_tries() && !flight.is_left())
                    .map(move |flight| (flight.id, index))
            })
            .min_by_key(|(id, _)| id.0)
    }

    /// What a run's round does first at `at` of this net's own firings
    /// between tries, by its transition's index: it fails each whose
    /// net-time deadline is then before it launches any try, so the first
    /// of those by id, whatever its switch says; else, of those whose
    /// transition is switched on and whose next try is then, the first by
    /// id. `None` where none is.
    pub(crate) fn between_first_at(&self, at: SystemTime) -> Option<(usize, DueKind)> {
        if !self.has_between_tries() {
            return None;
        }
        let deadline = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .filter(|flight| flight.is_between_tries() && flight.deadline_due() == Some(at))
                    .map(move |flight| (flight.id, index))
            })
            .min_by_key(|(id, _)| id.0);
        if let Some((id, index)) = deadline {
            return Some((index, DueKind::Deadline(id)));
        }
        self.next_tries()
            .into_iter()
            .filter(|&(due, _, _)| due == at)
            .min_by_key(|&(_, _, id)| id.0)
            .map(|(_, index, id)| (index, DueKind::Try(id)))
    }

    /// What is due at `at` of this net's own transition at `index`, in the
    /// words of a [`DueFirst`](crate::DueFirst), where it is left unsaid:
    /// the deadline of a firing between tries whose transition is switched
    /// off says that first, `firing 1 of transition "Charge" waits between
    /// tries for its transition to be switched on, and reaches its
    /// net_time_deadline at ...`. What has been due since an instant at or
    /// before the clock's reading, which a run given an instant could not
    /// bring about, is said so: `has been due to fire since ...`, `reached
    /// its net_time_deadline at ...`.
    pub(crate) fn own_due_words(&self, index: usize, at: SystemTime, kind: DueKind) -> String {
        let slot = &self.transitions[index];
        let past = at <= self.now();
        if let DueKind::Deadline(id) = kind
            && !slot.switched_on
            && slot
                .flight(id)
                .is_some_and(|flight| flight.is_between_tries())
        {
            return format!(
                "{}, and {} its net_time_deadline at {}",
                held_by_switch(id, &slot.name),
                if past { "reached" } else { "reaches" },
                crate::clock::written(at)
            );
        }
        crate::error::due_what(&slot.name, at, kind, past)
    }
}

/// That firing `id` of transition `name` waits between tries for its
/// transition to be switched on, in [`waiting`](Net::waiting)'s words.
pub(crate) fn held_by_switch(id: FiringId, name: &str) -> String {
    format!(
        "{} waits between tries for its transition to be switched on",
        crate::error::firing_of(id, name)
    )
}

/// `firing`, of the net `way` leads down to, with that way.
pub(super) fn along(way: &[crate::deep::Level], mut firing: Firing) -> Firing {
    firing.path = way.iter().map(|level| level.step.clone()).collect();
    firing.nested_ids = way.iter().map(|level| level.id).collect();
    firing
}

/// What a walk down a tree ended, net by net in the order it came to them,
/// each net by the ids of the way down to it.
pub(crate) type EndedByNet = Vec<(Vec<NetId>, Vec<Firing>)>;

impl Net {
    /// [`catch_up`](Net::catch_up), handing back what it ended in every net
    /// of the tree. It lands what has returned, tells the return of each
    /// abandoned function that has returned and fails what is out of time,
    /// in this net and in every net inside it, at any depth, that has a
    /// firing in flight or between tries or lists a function the engine
    /// abandoned, a net before the nets inside it; only then does it launch
    /// the tries due, so that a try launches on a thread a landing anywhere
    /// in the tree gave back: across the tree the earliest due first, then
    /// the net a walk down the tree comes to first, then the lower firing
    /// id. No try launches in a net held still or the nets inside it, which
    /// launch nothing new, nor anywhere while a function the engine
    /// abandoned runs in the tree, or in a net around it that lent it
    /// ([`function_still_running`](Net::function_still_running)), one the
    /// landing found out of time included. A try anywhere launches only
    /// where its call fits the tree's thread limit,
    /// [`threads`](Net::threads), beside what is [in
    /// use](Net::threads_in_use) in the tree, as the landing left it.
    /// What a program that drives a tree from outside does at its wake, a
    /// protocol runner among them, so that a try of a net inside launches
    /// without a call on that net. Hands back every firing it ended, each
    /// net's in the order of their ids and a net's before those inside it,
    /// those of a net inside with the way down to it ([`Firing::path`]).
    ///
    /// # Errors
    ///
    /// As [`catch_up`](Net::catch_up)'s.
    pub fn catch_up_deep(&mut self) -> Result<Vec<Firing>, NetError> {
        self.one_call(Result::is_err, |net| {
            net.landing_where_it_fails(|net, launched| {
                net.land_and_launch_due_deep(launched, Looks::Once)
            })
        })
    }

    /// [`catch_up_deep`](Net::catch_up_deep) of the run that the protocol
    /// runner drives, its started net: no try launches where a firing fails
    /// here so that the run ends, as what has returned lands, by a limit, or
    /// at a try this launched before, nor where a key fails as a net its
    /// token carries changes (`firing.md` 4). Such a try stays due.
    ///
    /// # Errors
    ///
    /// As [`catch_up`](Net::catch_up)'s.
    ///
    /// Hidden: for the runner crate.
    #[doc(hidden)]
    pub fn catch_up_of_a_run(&mut self) -> Result<Vec<Firing>, NetError> {
        self.one_call(Result::is_err, |net| {
            net.landing_where_it_fails(|net, launched| {
                net.land_and_launch_due_deep(launched, Looks::OnceInARun)
            })
        })
    }

    /// Whether firing `firing` of the net `id`, this one or one inside it at
    /// any depth, runs an async function whose executor let go of its task
    /// before a limit of the firing passed, the task still being dropped:
    /// no call ends the firing until that is over, whatever limit passes
    /// meanwhile, and then the task tells whoever hears of functions'
    /// returns.
    ///
    /// Hidden: for the runner crate, whose timer waits for no limit of it.
    #[doc(hidden)]
    pub fn waits_for_a_drop(&self, id: NetId, firing: FiringId) -> bool {
        if self.id == id {
            return self
                .transitions
                .iter()
                .filter_map(|slot| slot.flight(firing))
                .any(|flight| {
                    !flight.is_waiting() && flight.watch.let_go_in_time() && !flight.let_go()
                });
        }
        let mut waits = false;
        self.each_at_work(&mut |inside, summary| {
            if !waits && summary.flights > 0 {
                waits = inside.net.waits_for_a_drop(id, firing);
            }
        });
        waits
    }

    /// [`catch_up_deep`](Net::catch_up_deep), within its call, each firing
    /// whose later try it launches added to `launched`; `looks` as in
    /// [`catch_up_of_a_run`](Net::catch_up_of_a_run).
    fn land_and_launch_due_deep(
        &mut self,
        launched: &mut Vec<Firing>,
        looks: Looks,
    ) -> Result<Vec<Firing>, NetError> {
        let mut ended = self.land_down();
        let tried = if looks != Looks::Once && ended.iter().any(|(_, own)| one_ends_a_run(own)) {
            Vec::new()
        } else {
            self.launch_tries_due(launched, looks)?
        };
        for firing in tried
            .into_iter()
            .filter(|firing| firing.outcome().is_some())
        {
            match ended.iter_mut().find(|(at, _)| *at == firing.nested_ids) {
                Some((_, own)) => own.push(firing),
                None => ended.push((firing.nested_ids.clone(), vec![firing])),
            }
        }
        Ok(ended
            .into_iter()
            .flat_map(|(_, mut own)| {
                own.sort_by_key(|firing| firing.id.0);
                own.dedup();
                own
            })
            .collect())
    }

    /// What every call that can launch does first (`firing.md` 2), before
    /// it judges the thread limit: in this net and in every net inside it,
    /// at any depth, that has a firing in flight or between tries or lists
    /// a function the engine abandoned, a net before the nets inside it,
    /// lands what has returned, tells the return of each abandoned function
    /// that has returned and fails what is out of time
    /// ([`land_and_fail`](Net::land_and_fail)), what each net logged lifted
    /// into the net around it. So no call on a thread that has come back
    /// anywhere in the tree holds a thread when the call judges. Of a net a
    /// scope lends, that net is the top of what it reaches: the nets around
    /// it are the scope's. Which functions have returned is judged once, as
    /// this begins: what returns while it goes on is the next landing's, so
    /// that a net lands before the nets inside it whenever their functions
    /// return. Hands back what it ended, net by net in the order
    /// it came to them, this net's first, each by the ids of the way down to
    /// it.
    pub(crate) fn land_down(&mut self) -> EndedByNet {
        let began = self.clock.shared().landing_begins();
        self.land_down_as(&began)
    }

    /// [`land_down`](Net::land_down), of the landing that `began`.
    pub(crate) fn land_down_as(&mut self, began: &LandingBegan) -> EndedByNet {
        let mut ended = EndedByNet::new();
        self.land_down_from(&[], began, &mut ended);
        ended
    }

    /// [`land_down_as`](Net::land_down_as) from this net, `way` the way
    /// down to it from the net asked, into `ended`.
    fn land_down_from(
        &mut self,
        way: &[crate::deep::Level],
        began: &LandingBegan,
        ended: &mut EndedByNet,
    ) {
        let own = self.land_and_fail(began);
        ended.push((
            way.iter().map(|level| level.id).collect(),
            own.into_iter().map(|firing| along(way, firing)).collect(),
        ));
        let mut inside = Vec::new();
        let left = began.clock().cancel_asked();
        self.each_at_work(&mut |each, summary| {
            if summary.flights > 0
                || summary.between_tries > 0
                || !summary.abandoned.is_empty()
                || summary.has_let_go()
                || (left && each.net.has_left())
            {
                inside.push(crate::deep::Level {
                    step: each.step,
                    id: each.net.id,
                });
            }
        });
        for level in inside {
            let deeper: crate::deep::Way = way.iter().cloned().chain([level.clone()]).collect();
            // A net no longer where it was listed, or one a firing reads, is
            // passed over.
            let _ = self.within_way(std::slice::from_ref(&level), |inner: &mut Net, _: &[_]| {
                inner.land_down_from(&deeper, began, ended);
            });
        }
    }

    /// `act`, a call of a run of this net given an instant to go `until`,
    /// a turn of it or a catch-up between them: on a clock that moves it
    /// launches nothing once that instant has passed, but where `last`, the
    /// run's last round, launches what was due by it, and nothing that came
    /// due after it either way (`time.md` 21). With what it came to, or its
    /// panic, whether the instant passed while a firing held the run, an
    /// inline one or one inside, so that the run is over; and whether a try
    /// due by the clock's reading was held back for the instant.
    ///
    /// Hidden: for the runner crate, whose started net a run is.
    #[doc(hidden)]
    pub fn in_a_run_until<R>(
        &mut self,
        until: SystemTime,
        last: bool,
        act: impl FnOnce(&mut Net) -> R,
    ) -> (std::thread::Result<R>, (bool, bool)) {
        let clock = self.clock.shared();
        let kept = clock.run_until(until);
        clock.last_launches(last);
        let made = catch_unwind(AssertUnwindSafe(|| act(self)));
        (made, kept.past())
    }

    /// The earliest instant after the clock's reading at which a firing
    /// between tries, in this net or in a net inside it at any depth, has
    /// its next try due, or reaches its net-time deadline: when a program
    /// that drives the tree from outside wakes to launch the try or fail
    /// the firing ([`catch_up_deep`](Net::catch_up_deep)). A try whose
    /// transition is switched off, or that is due already, wakes nothing, nor
    /// does the try or the deadline of a firing whose cancel was asked.
    /// `None` when there is none.
    pub fn next_try_wake(&self) -> Option<SystemTime> {
        self.next_try_wake_since(self.now())
    }

    /// [`next_try_wake`](Net::next_try_wake) for a program that last
    /// launched the tries due at the clock's reading `since`: the earliest
    /// such instant after `since`, which may be past, so that a try that
    /// came due meanwhile is not lost.
    ///
    /// Hidden: for the runner crate.
    #[doc(hidden)]
    pub fn next_try_wake_since(&self, since: SystemTime) -> Option<SystemTime> {
        let mut earliest: Option<SystemTime> = None;
        self.try_wakes(since, &mut earliest);
        earliest
    }

    /// [`next_try_wake_since`](Net::next_try_wake_since) `since` of this net
    /// and those inside it, into `earliest`.
    fn try_wakes(&self, since: SystemTime, earliest: &mut Option<SystemTime>) {
        if self.summary().between_tries == 0 {
            return;
        }
        for slot in &self.transitions {
            for flight in &slot.flights {
                let Stage::BetweenTries(between) = &flight.stage else {
                    continue;
                };
                let next = (slot.switched_on && !flight.is_left()).then_some(between.next_try_at);
                for at in next.into_iter().chain(flight.deadline_due()) {
                    if at > since && earliest.is_none_or(|earliest| at < earliest) {
                        *earliest = Some(at);
                    }
                }
            }
        }
        self.each_at_work(&mut |inside, _| inside.net.try_wakes(since, earliest));
    }
}
