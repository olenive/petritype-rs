//! The calls a program launches with and waits on:
//! [`fire`](Net::fire), [`step`](Net::step), [`wait`](Net::wait) and
//! [`catch_up`](Net::catch_up), and what each launching call is judged
//! against: the thread limit and the hold.

use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroUsize};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use crate::clock::{LandingBegan, SystemTime};
use crate::control::Value;
use crate::deep::{Along, Level, Way};
use crate::error::{
    FiringOutOfReach, NetError, NetHeld, NoSpawner, NotEnabledReason, NotReserved, OutOfReach,
    PathStep, Stays, ThreadUnavailable, WaitWouldBlock, WaitingForThread,
};
use crate::ids::{FiringId, NetId, TransitionId};
use crate::net::{Net, slot_of};
use crate::observe::resume;
use crate::one_call::Part;
use crate::thread_limit::{Call, Counted, Stand, ThreadLimit};

use super::tries::{Again, Looks, Went, along};
use super::{Firing, Launch, Ping, Reservation, Seat, Unseated, Waited, Wake};

/// Why a transition function has no seat for now.
pub(crate) enum NoSeat {
    /// The thread limit is reached, or the system refused a thread while a
    /// transition function was in flight on one: a wait.
    Waiting(WaitingForThread),
    /// The system refused a thread with none in flight: an error.
    Unavailable(ThreadUnavailable),
    /// No executor took an async function's task: an error.
    NoSpawner(NoSpawner),
}

impl NoSeat {
    /// The refusal of a launch named, for want of a seat.
    fn refusal(self) -> NetError {
        match self {
            NoSeat::Waiting(waiting) => NetError::WaitingForThread(waiting),
            NoSeat::Unavailable(refused) => NetError::ThreadUnavailable(refused),
            NoSeat::NoSpawner(refused) => NetError::NoSpawner(refused),
        }
    }
}

/// Where the firings of a maximal step get their seats and go: a `step`'s
/// threads of their own, or a run's crew.
pub(crate) trait Seats {
    /// Whether a transition function of `transition` of `net` can start now
    /// as far as the thread limit goes: an inline one always.
    fn can_start(&self, net: &Net, transition: TransitionId) -> bool;
    /// Where the transition function of a firing of `transition` of `net`
    /// runs, a transition [`can_start`](Seats::can_start) says can:
    /// `Ok(None)` when the system refused a thread while a transition
    /// function was in flight, which is a wait from now on.
    ///
    /// # Errors
    ///
    /// [`ThreadUnavailable`] when the system refused one with none in
    /// flight, and [`NoSpawner`] when no executor took an async function's
    /// task.
    fn seat(&mut self, net: &Net, transition: TransitionId) -> Result<Option<Seat>, Unseated>;
    /// Asked once before the first choice, with the step's `members`, the
    /// transitions it may launch: an error ends the step there, nothing
    /// launched and no hold changed.
    fn before_choices(
        &self,
        _net: &Net,
        _members: &[TransitionId],
    ) -> Result<(), crate::error::StepError> {
        Ok(())
    }
    /// Asked before each choice: whether the step makes it, or ends there.
    fn more(&mut self) -> More {
        More::Goes
    }
    /// Whether the step, a thread refused it with none in flight, ends there
    /// as one a limit ends does, answering what it launched, rather than
    /// fails.
    fn ends_where_refused(&self) -> bool {
        false
    }
    /// Asked of the choice before it launches: false ends the step there in
    /// a failure, the choice not launched and not counted.
    fn may_launch(&mut self, _net: &Net, _chosen: TransitionId) -> bool {
        true
    }
    /// Whether `transition` of `net` is timed and launched or was reserved
    /// earlier in the same round of a run, in an earlier pass of its launch
    /// phase: it is not offered in this step, since a timed transition
    /// launches once a round as it does once a step.
    fn timed_launched_earlier(&self, _net: &Net, _transition: TransitionId) -> bool {
        false
    }
    /// The firing `net` launched, its transition function started.
    fn launched(&mut self, net: &Net, firing: Firing);
    /// The firing `net` reserved, of a transition that waits for its
    /// launch: it took no seat, and its transition function has not
    /// started.
    fn reserved(&mut self, net: &Net, firing: Firing);
    /// The next try of a firing between tries that `net` launched, its
    /// transition function started: no new firing.
    fn tried(&mut self, net: &Net, firing: Firing);
    /// A firing between tries that `net` failed as its next try was to
    /// launch, a parameter's copy having panicked: ended, nothing launched.
    /// Its failure is told as any is, a run's listener hearing it.
    fn ended(&mut self, _net: &Net, _firing: Firing) {}
    /// What a transition function launched in a net inside calls when it
    /// returns: that of the net the run or step was asked of.
    fn wake(&self) -> Option<&Wake> {
        None
    }
}

/// Whether a step goes on to another choice ([`Seats::more`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum More {
    Goes,
    /// It ends there with no failure: a limit on launches is reached, or the
    /// instant a run goes until has passed.
    Ends,
    /// It ends there in a failure told meanwhile.
    Fails,
}

/// What a call that launches or cancels does itself, beside what it finds
/// to land and the tries it finds due ([`Net::take_own_change`]).
#[derive(Default)]
pub(crate) struct OwnChange {
    /// How many firings the call had launched, tries found due, as its own
    /// part began; `None` before that.
    begins: Option<usize>,
    /// The firings of its own part.
    firings: Vec<Firing>,
}

impl OwnChange {
    /// The call has landed what it found and launched the tries due,
    /// `launched`: what it adds from now on is its own.
    fn begins(&mut self, launched: &[Firing]) {
        self.begins = Some(launched.len());
    }

    /// The call has failed, having launched and reserved `launched`.
    fn ends(&mut self, launched: &[Firing]) {
        if let Some(own) = self.begins.and_then(|begins| launched.get(begins..)) {
            self.firings.extend_from_slice(own);
        }
    }

    /// The call is about to cancel `firing`.
    pub(super) fn cancels(&mut self, firing: Firing) {
        self.firings.push(firing);
    }
}

/// Whether one of `ended` failed so that a run it is in ends (`firing.md`
/// 4).
pub(super) fn one_ends_a_run(ended: &[Firing]) -> bool {
    ended.iter().any(|firing| {
        firing
            .outcome()
            .and_then(super::Outcome::failure)
            .is_some_and(crate::FiringFailed::ends_a_run)
    })
}

/// Whether a wait waits for a firing ([`Net::waits_for_try`]).
enum TryWait {
    No,
    Yes,
    /// For a thread its try, due, waits for: the wait watches every call
    /// on a thread in its tree.
    ForThread,
    /// For another firing to let go of its net.
    ForHolder,
    /// For the returns of these functions, which the engine abandoned.
    ForReturns(Vec<Arc<super::FunctionWatch>>),
    /// A function the engine abandoned keeps its try from launching, and
    /// its transition is not switched off when its firing fails.
    Refused(crate::error::FunctionStillRunning),
}

/// A `step`'s seats: each transition function on a thread of its own,
/// within the thread limit, and every firing kept in launch order.
struct OwnSeats {
    thread_limit: ThreadLimit,
    launched: Vec<Firing>,
    /// The tries it launched of firings between tries.
    tried: Vec<Firing>,
    /// The firings between tries it failed as their next try was to launch.
    ended: Vec<Firing>,
    /// What a try it launches calls when its transition function returns,
    /// where its own net gives it nothing: that of the net a deep catch-up
    /// was asked of.
    wake: Option<Wake>,
    /// Whether the step waits for what it launches.
    wait: bool,
}

impl Seats for OwnSeats {
    fn before_choices(
        &self,
        net: &Net,
        members: &[TransitionId],
    ) -> Result<(), crate::error::StepError> {
        if self.wait {
            net.refuse_step_that_would_block(members)
        } else {
            Ok(())
        }
    }

    fn can_start(&self, net: &Net, transition: TransitionId) -> bool {
        let slot = &net.transitions[transition.0 as usize];
        !slot.needs_thread() || self.thread_limit.fits(slot.share())
    }

    fn seat(&mut self, net: &Net, transition: TransitionId) -> Result<Option<Seat>, Unseated> {
        match net.seat_within(transition, &self.thread_limit) {
            Ok(seat) => Ok(Some(seat)),
            Err(NoSeat::Waiting(_)) => Ok(None),
            Err(NoSeat::Unavailable(refused)) => Err(Unseated::Thread(refused)),
            Err(NoSeat::NoSpawner(refused)) => Err(Unseated::Spawner(refused)),
        }
    }

    fn ends_where_refused(&self) -> bool {
        !self.launched.is_empty()
    }

    fn launched(&mut self, _net: &Net, firing: Firing) {
        self.launched.push(firing);
    }

    fn reserved(&mut self, _net: &Net, firing: Firing) {
        self.launched.push(firing);
    }

    fn tried(&mut self, _net: &Net, firing: Firing) {
        self.tried.push(firing);
    }

    fn ended(&mut self, _net: &Net, firing: Firing) {
        self.ended.push(firing);
    }

    fn wake(&self) -> Option<&Wake> {
        self.wake.as_ref()
    }
}

impl Net {
    /// Launches one firing now and returns at once with it: the
    /// transition named, or, given `None`, the net's own
    /// choice.
    ///
    /// **Named**, the transition launches now or the call is refused with
    /// the reason, the first of these that applies, and nothing else
    /// changes (what has returned lands all the same, below):
    /// [`NetError::UnknownTransition`]; [`NetError::FunctionStillRunning`],
    /// while a function the engine abandoned has not returned;
    /// [`NetError::NetHeld`], while a net around holds this one still;
    /// [`NetError::NotEnabled`],
    /// with why; [`NetError::NotDue`], for a [timed](crate::timing) one
    /// before its due instant; [`NetError::Outranked`], by a transition of higher
    /// [priority](crate::priority); [`NetError::TokensBeingRead`],
    /// [`NetError::CarrierBusy`] or [`NetError::AmountBeingRead`], while it
    /// waits for a free token; and
    /// [`NetError::WaitingForThread`], while its transition function would
    /// take its tree past the thread limit ([`Launch`]). The caller
    /// may ask again. Of the other transitions it asks only those whose
    /// priority could be above its own, as
    /// [`transition_status`](Net::transition_status) does, so a guard,
    /// filter, binding function, priority or timing of another that fails
    /// ends it only where that one could outrank it.
    ///
    /// **Unnamed**, it fires one transition chosen as the stepping rules
    /// take turns across this net and the nets inside it
    /// ([`Stepping`](crate::Stepping)): this net's own choice is its
    /// [selector](crate::NetBuilder::selector)'s, or its [`TieBreak`](crate::TieBreak)'s,
    /// among the firable transitions that can launch now and whose
    /// transition function fits the thread limit, and it moves the round
    /// robin's cursor. A transition whose function does not fit is firable
    /// all the same, holds lower ones back and is not offered. Where the
    /// turn falls to a net inside, that firing is launched, run and landed
    /// within the call, and the [`Firing`] says where by its
    /// [`path`](Firing::path). `Ok(None)` when nothing could fire, which is
    /// not an error. It is refused only for what stops the whole net, an
    /// abandoned function not yet returned or a hold, and for a choice that
    /// cannot be made ([`NetError::SelectionFailed`]).
    ///
    /// A transition that [waits for its launch](crate::TransitionBuilder::waits_for_launch)
    /// is reserved rather than launched, needing no thread, and the
    /// [`Firing`] handed back [is reserved](Firing::is_reserved) until
    /// [`launch`](Net::launch); `launch.wait` does not wait for it.
    ///
    /// Either way, before anything else it lands every firing whose
    /// transition function has returned, fails every one whose time is up
    /// and tells the return of every function abandoned that has returned,
    /// in this net and in every net inside it, at any depth, a passive
    /// place's included, so that it judges with the shares those free, and
    /// launches the tries due there. It looks for those once: a try that
    /// comes due, or free to launch, while the call works waits for the next
    /// call that lands. But where a try of an inline firing fails and its
    /// next is due at that instant, no wait between them, the call that ran
    /// it runs the next straight away, before any other, one the fire itself
    /// launched among them. A net
    /// a scope lends reaches no net around it, which the scope holds. The
    /// transition function of the firing it launches runs
    /// on a thread of its own, unless its transition is
    /// [inline](crate::TransitionBuilder::inline), when it runs within the
    /// launch and lands before this returns. Otherwise its result waits
    /// with the net once the transition function has returned, for
    /// [`wait`](Net::wait), [`catch_up`](Net::catch_up), the next `fire`,
    /// [`step`](Net::step) or [`launch`](Net::launch) on a net of its tree
    /// that reaches it, or a run, to land. Where the system refuses a
    /// thread while a transition function of the net is in flight on one,
    /// the thread limit is reached; with none in flight it is
    /// [`NetError::ThreadUnavailable`].
    ///
    /// ```
    /// # use petritype::{Event, Lent, NetBuilder, Outcome, TakeArc, Waited};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # let out = b.place::<u32>("Out");
    /// # b.seed(inbox, [21]);
    /// let double = b
    ///     .transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,))
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let firing = net.fire(double)?.expect("named: launched, or refused");
    /// assert_eq!(net.count(inbox.id()), 0, "its token is taken at launch");
    /// assert_eq!(net.in_flight(), [double]);
    ///
    /// let outcomes = net.wait(&[firing])?;
    /// assert!(matches!(&outcomes[..], [Waited::Ended(Outcome::Landed { .. })]));
    /// assert_eq!(net.count(out.id()), 1);
    /// assert_eq!(net.fire(None)?, None, "nothing left to fire");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As above: the refusals of a named fire, and for an unnamed one
    /// [`NetError::FunctionStillRunning`], [`NetError::NetHeld`],
    /// [`NetError::SelectionFailed`] and [`NetError::ThreadUnavailable`].
    /// Either way [`NetError::ThreadUnavailable`] too for a try due anywhere
    /// in the tree, which it would launch first, that the system refuses a
    /// thread, as [`catch_up`](Net::catch_up) says;
    /// [`NetError::NoSpawner`] for an async function no executor
    /// takes, a try due so launched among them, and [`NetError::WaitWouldBlock`] for a firing inside, run
    /// within the call, or a fire that waits, whose async function's
    /// executor runs on the calling thread. A transition function that
    /// fails is not an error of the call: it is its firing's
    /// [`Outcome`](super::Outcome).
    ///
    /// # Panics
    ///
    /// Not for a panicking transition function, which fails its firing. A
    /// panic of the net's own code, a filter, a guard, a priority or the
    /// selector while the choice is made, one of these as an unnamed fire
    /// works out after its launch what the net holds still
    /// ([`NetHeld`](crate::NetHeld)), or what the launch runs (a
    /// token's or a parameter's `Clone`,
    /// [`Nested::nets_mut`](crate::Nested::nets_mut)), goes on to the
    /// caller, and a panic before the firing takes its tokens moves
    /// nothing. A panic of an observer attached to stop goes on once the
    /// launch is whole, and an inline firing landed.
    ///
    /// A fire that fails, with an error or a panic, lands first what it
    /// launched whose function has returned, a try due among them, waits for
    /// none still running, which stays in flight, and launches nothing more.
    /// Each firing it launched that failed is told by
    /// [`failed_beside_call_error`](Net::failed_beside_call_error). What an
    /// observer or a key fails with at such a landing is logged, the call's
    /// own failure going on.
    pub fn fire(
        &mut self,
        transition: impl Into<Option<TransitionId>>,
    ) -> Result<Option<Firing>, NetError> {
        self.fire_with(transition, Launch::default())
    }

    /// [`fire`](Net::fire), judged against the thread limit `launch`
    /// states, and with `launch.wait`, returning only once the firing has
    /// landed or failed, its [`outcome`](Firing::outcome) set.
    ///
    /// # Errors
    ///
    /// As [`fire`](Net::fire)'s.
    pub fn fire_with(
        &mut self,
        transition: impl Into<Option<TransitionId>>,
        launch: Launch,
    ) -> Result<Option<Firing>, NetError> {
        let transition = transition.into();
        self.one_call(Result::is_err, |net| {
            net.catch_up_and_fire(transition, launch)
        })
    }

    /// [`fire_with`](Net::fire_with), within its call.
    fn catch_up_and_fire(
        &mut self,
        transition: Option<TransitionId>,
        launch: Launch,
    ) -> Result<Option<Firing>, NetError> {
        // One piece of work, the choice and the launch alike.
        let _work = self.begin_need();
        self.landing_where_it_fails(|net, launched| {
            let thread_limit = net.begin_launching(launch.threads, launched)?;
            net.own_part_begins(launched);
            let fired = match transition {
                Some(transition) => {
                    Some(net.fire_named(transition, &thread_limit, launch.wait, launched)?)
                }
                None => net.fire_choice(thread_limit, launch.wait, None, None, launched)?,
            };
            if launch.wait
                && let Some(firing) = &fired
            {
                net.wait_through(std::slice::from_ref(firing), true, launched)?;
            }
            Ok(fired)
        })
    }

    /// The unnamed [`fire_with`](Net::fire_with) of a sequential run, which
    /// waits until its firing has ended, or its try has failed and another
    /// follows: between tries a firing holds the run no more than one
    /// reserved does (`firing.md` 26), and its next try, one due at once
    /// that launches as the wait ends too, is the run's to land. It launches
    /// nothing after a failure that ends the run
    /// ([`turn`](Net::turn)).
    ///
    /// Given `blown`, the run's limit on launches is spent: the first
    /// choice of a firing that would launch blows it, nothing launched, and
    /// `blown` says which ([`fire_choice`](Net::fire_choice)); a firing
    /// reserved is made. Each landing before it, its choice and firing, and
    /// each landing it waits for are then calls of their own
    /// ([`one_call`](Net::one_call)), as a run works out what each of its
    /// changes leaves due.
    pub(crate) fn fire_of_a_run(
        &mut self,
        blown: Option<&mut Option<crate::nested::Blown>>,
    ) -> Result<Option<Firing>, NetError> {
        if blown.is_some() {
            let _work = self.begin_need();
            // The run lands what is in flight, whatever ends it.
            let launched = &mut Vec::new();
            let fired = self.turn(Launch::WAIT, None, blown, launched)?;
            return self.wait_for_the_try(fired, launched);
        }
        self.one_call(Result::is_err, |net| {
            let _work = net.begin_need();
            net.landing_where_it_fails(|net, launched| {
                let fired = net.turn(Launch::WAIT, None, None, launched)?;
                net.wait_for_the_try(fired, launched)
            })
        })
    }

    /// Waits until the try in flight of `fired`, the firing of a sequential
    /// run's turn, has ended. The launch phase of the run's last round is
    /// over with that turn: what comes due or free meanwhile launches only
    /// until the run's instant.
    fn wait_for_the_try(
        &mut self,
        fired: Option<Firing>,
        launched: &mut Vec<Firing>,
    ) -> Result<Option<Firing>, NetError> {
        let clock = self.clock.shared();
        clock.last_launches(false);
        if let Some(firing) = &fired {
            self.wait_through(std::slice::from_ref(firing), false, launched)?;
            if !firing.is_reserved() {
                clock.held_the_run();
            }
        }
        Ok(fired)
    }

    /// What the unnamed fire of a run's turn lands and launches: what has
    /// returned lands and what is out of time fails, then the tries due
    /// launch, and then the net's choice. Where a firing failed so far that
    /// ends the run, or a key did as a net its token carries changed, nothing
    /// launches after it, `Ok(None)` (`firing.md` 4). Nor is there a choice while
    /// a later try of a firing of this net is in flight, which the run waits for.
    fn turn(
        &mut self,
        launch: Launch,
        at_inner_launch: Option<crate::nested::AtInnerLaunch<'_>>,
        blown: Option<&mut Option<crate::nested::Blown>>,
        launched: &mut Vec<Firing>,
    ) -> Result<Option<Firing>, NetError> {
        let ended = self.land_down();
        if ended.iter().any(|(_, ended)| one_ends_a_run(ended)) {
            return Ok(None);
        }
        let (thread_limit, tried) =
            self.launch_due_first(launch.threads, launched, Looks::UntilNoneDue)?;
        if one_ends_a_run(&tried) || self.a_key_failed_so_far() || self.tries_again() {
            return Ok(None);
        }
        self.own_part_begins(launched);
        self.fire_choice(thread_limit, launch.wait, at_inner_launch, blown, launched)
    }

    /// Whether a firing of this net itself is in flight on a try after its first.
    fn tries_again(&self) -> bool {
        let mut flights = self.transitions.iter().flat_map(|slot| &slot.flights);
        flights.any(|flight| flight.try_number > 1 && !flight.is_waiting())
    }

    /// The turn of the run that the protocol runner drives, its started net:
    /// [`fire_choice_with`](Net::fire_choice_with), but that nothing
    /// launches where a firing fails as the call lands what has returned,
    /// or as a try due it launches lands, unless that failure ends no run,
    /// nor where a key fails so (`firing.md` 4): `Ok(None)` then too, the
    /// failure told as any is, and a key's met as the call ends; and that it
    /// chooses nothing, `Ok(None)`, while a firing of this net itself is in flight
    /// on a try after its first, whoever launched it.
    ///
    /// # Errors
    ///
    /// As [`fire`](Net::fire)'s, unnamed.
    ///
    /// Hidden: for the runner crate.
    #[doc(hidden)]
    pub fn fire_turn_with(
        &mut self,
        launch: Launch,
        mut at_inner_launch: impl FnMut(&Firing, &Net),
    ) -> Result<Option<Firing>, NetError> {
        self.one_call(Result::is_err, |net| {
            let _work = net.begin_need();
            net.landing_where_it_fails(|net, launched| {
                net.turn(launch, Some(&mut at_inner_launch), None, launched)
            })
        })
    }

    /// An unnamed [`fire`](Net::fire), judged against `launch` as
    /// [`fire_with`](Net::fire_with) is, that calls `at_inner_launch` when
    /// the turn falls to a net inside: once that firing has launched and
    /// before its transition function runs, with the firing, whose
    /// [`path`](Firing::path) says where it is, and this net as the launch
    /// left it, to read. It is called at most once, and not at all for a
    /// firing of this net's own. Should it panic, the firing still runs and
    /// lands, and the panic then goes on.
    ///
    /// For a program that tells what happens as it happens, as the
    /// protocol runner does: an unnamed `fire` runs a firing inside within
    /// the call, so this is the one moment the net stands as that launch
    /// left it, a token whose net has a firing in flight being busy. It
    /// stands until stage 6, which makes a firing in a net inside a firing
    /// in flight like any other, and then goes.
    ///
    /// ```
    /// # use petritype::{CarriedNet, Launch, Lent, Nested, Net, NetBuilder, TakeArc};
    /// # #[derive(Debug)]
    /// # struct Bus { cabin: Net }
    /// # impl Nested for Bus {
    /// #     fn nets(&self) -> Vec<(&str, &Net)> { vec![("cabin", &self.cabin)] }
    /// #     fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> { vec![("cabin", &mut self.cabin)] }
    /// # }
    /// let mut inner = NetBuilder::new();
    /// let door = inner.place::<u32>("Door");
    /// let seats = inner.place::<u32>("Seats");
    /// inner.seed(door, [1]);
    /// inner.transition("Sit", (TakeArc::new(door).named("p"),), (seats.named("seats").passing_on("p"),), |p: Lent<u32>| (p.pass_on(),));
    /// let cabin = inner.build()?;
    ///
    /// let mut b = NetBuilder::new();
    /// let depot = b.place_nested::<Bus>("Depot");
    /// b.seed(depot, [Bus { cabin }]);
    /// let mut net = b.build()?;
    ///
    /// let mut seen = Vec::new();
    /// let firing = net
    ///     .fire_choice_with(Launch::default(), |firing, net| {
    ///         seen.push((firing.path().len(), firing.outcome().is_none(), net.in_flight().len()));
    ///     })?
    ///     .expect("the bus's cabin had a turn");
    /// assert_eq!(seen, [(1, true, 0)], "called at the inner launch, before its landing");
    /// assert!(firing.outcome().is_some_and(|outcome| outcome.landed()));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As [`fire`](Net::fire)'s, unnamed.
    pub fn fire_choice_with(
        &mut self,
        launch: Launch,
        mut at_inner_launch: impl FnMut(&Firing, &Net),
    ) -> Result<Option<Firing>, NetError> {
        self.one_call(Result::is_err, |net| {
            let _work = net.begin_need();
            net.landing_where_it_fails(|net, launched| {
                let thread_limit = net.begin_launching(launch.threads, launched)?;
                net.own_part_begins(launched);
                let hook = Some(&mut at_inner_launch as &mut dyn FnMut(&Firing, &Net));
                let fired = net.fire_choice(thread_limit, launch.wait, hook, None, launched)?;
                if launch.wait
                    && let Some(firing) = &fired
                {
                    net.wait_through(std::slice::from_ref(firing), true, launched)?;
                }
                Ok(fired)
            })
        })
    }

    /// Launches a maximal step of this net's own transitions and returns at
    /// once with its firings, in the order they launched, possibly none,
    /// which is not an error.
    ///
    /// It is one step of a run's launch phase in this net: the transitions
    /// that may launch in it are those [firable](crate::TransitionStatus::firable) when it
    /// starts, which share one priority, and a launch never lets another
    /// in. Each launch is the net's own choice among those of them that can
    /// launch now, within their auto-concurrency, whose transition function
    /// fits the thread limit: its selector's, or its tie-break's,
    /// the round robin's cursor moving with each, asked afresh after each
    /// launch until none is offered. A timed transition launches once in a
    /// step, and in a run once a round. Nothing in the nets inside this one
    /// launches: they are reached by an unnamed [`fire`](Net::fire), or a
    /// run. A net whose own transitions wait for a net inside answers with
    /// nothing launched.
    ///
    /// Before anything else it lands what has returned and fails what is out
    /// of time, in this net and every net inside it, as
    /// [`fire`](Net::fire) does. Each transition function runs on a thread of
    /// its own unless its
    /// transition is [inline](crate::TransitionBuilder::inline); nothing
    /// lands while the step launches, and the inline ones land in launch
    /// order after its last launch, before this returns, and are then tried
    /// again where a next try is due at once, as in a
    /// [`fire`](Net::fire). The rest land as
    /// for [`fire`](Net::fire). Where the system refuses a thread while a
    /// transition function is in flight on one, the step launches what
    /// needs none, and with none in flight it ends there, keeping what it
    /// launched.
    ///
    /// A transition that waits for its launch is reserved, needing no
    /// thread, and handed back among the rest, reserved.
    ///
    /// The step works out what this net holds still, as it makes its first
    /// offer and again after its last launch, unless it fails first: while a
    /// firable transition waits for a token whose nets have a firing in
    /// flight, the nets of the tokens of its binding and of those a filter
    /// over all of its reset arcs would be handed ([`NetHeld`](crate::NetHeld)).
    /// A function that fails as it does so after its last launch fails the
    /// step, and the holds stay as at the first offer.
    ///
    /// ```
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    /// # let mut b = NetBuilder::new();
    /// # let left = b.place::<u32>("Left");
    /// # let right = b.place::<u32>("Right");
    /// # let out = b.place::<u32>("Out");
    /// # b.seed(left, [1]);
    /// # b.seed(right, [10]);
    /// b.transition("Double", (TakeArc::new(left).named("left"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
    /// b.transition("Halve", (TakeArc::new(right).named("right"),), (out.named("out"),), |n: Lent<u32>| (*n / 2,));
    /// let mut net = b.build()?;
    ///
    /// let firings = net.step()?;
    /// assert_eq!(firings.len(), 2, "both launch in one step");
    /// net.wait(&firings)?;
    /// assert_eq!(net.count(out.id()), 2);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`NetError::FunctionStillRunning`] and [`NetError::NetHeld`], which
    /// stop the whole net; [`NetError::SelectionFailed`] for a choice that
    /// cannot be made, or a priority or a timing that fails as the step works
    /// out after its last launch what the net holds still;
    /// [`NetError::ThreadUnavailable`] when the step launched nothing, and
    /// for a try due as for a [`fire`](Net::fire);
    /// [`NetError::NoSpawner`] for an async function no executor takes;
    /// and, with `launch.wait`, [`NetError::WaitWouldBlock`] before its
    /// first choice, where the tree's executor runs on the calling thread
    /// and any of this net's firable transitions is async, one the step
    /// would not have launched included: which of them it launches is
    /// known only as it launches. A transition function that fails is its
    /// firing's [`Outcome`](super::Outcome). A step that fails, with an
    /// error or a panic, launches nothing more and lands first, in launch
    /// order, what it launched whose function has returned, waiting for
    /// none still running, which stays in flight; each of those that failed
    /// is told by
    /// [`failed_beside_call_error`](Net::failed_beside_call_error).
    ///
    /// # Panics
    ///
    /// As [`fire`](Net::fire)'s: a panic of an observer attached to stop ends
    /// the step at the launch it was told of, and one as an inline firing
    /// lands goes on once each of them has landed.
    pub fn step(&mut self) -> Result<Vec<Firing>, NetError> {
        self.step_with(Launch::default())
    }

    /// [`step`](Net::step), judged against the thread limit
    /// `launch` states, and with `launch.wait`, returning only once every
    /// firing it launched has landed or failed.
    ///
    /// # Errors
    ///
    /// As [`step`](Net::step)'s.
    pub fn step_with(&mut self, launch: Launch) -> Result<Vec<Firing>, NetError> {
        self.one_call(Result::is_err, |net| net.catch_up_and_step(launch))
    }

    /// [`step_with`](Net::step_with), within its call.
    fn catch_up_and_step(&mut self, launch: Launch) -> Result<Vec<Firing>, NetError> {
        // One piece of work, its launches included.
        let _work = self.begin_need();
        self.landing_where_it_fails(|net, launched| {
            let thread_limit = net.begin_launching(launch.threads, launched)?;
            net.own_part_begins(launched);
            let own = net.launch_step(thread_limit, launch.wait, launched)?;
            if launch.wait {
                net.wait_through(&own, true, launched)?;
            }
            Ok(own)
        })
    }

    /// What a [`step`](Net::step) launches, the net caught up, each firing
    /// added to `launched`: a maximal step, its inline firings landed in
    /// launch order after its last launch. An error or a panic that ends
    /// it, an observer's as it is told of a launch among them, ends it
    /// there, nothing more launched, and lands none here.
    fn launch_step(
        &mut self,
        thread_limit: ThreadLimit,
        wait: bool,
        launched: &mut Vec<Firing>,
    ) -> Result<Vec<Firing>, NetError> {
        self.refuse_while_abandoned()?;
        self.refuse_while_held()?;
        let mut seats = OwnSeats {
            thread_limit,
            launched: Vec::new(),
            tried: Vec::new(),
            ended: Vec::new(),
            wake: None,
            wait,
        };
        let stepped = catch_unwind(AssertUnwindSafe(|| self.maximal_step(&mut seats)));
        let own = seats.launched;
        launched.extend(own.iter().cloned());
        stepped.unwrap_or_else(|panic| resume_unwind(panic))?;
        // An observer's panic goes on once each of them has landed.
        let ((), told) = self.keeping_panics(|net| {
            for firing in &own {
                if net.lands_at_launch(firing.transition, firing.id) {
                    net.land_alone(firing.id);
                }
            }
        });
        resume(told);
        for firing in &own {
            self.try_own_again(firing, launched)?;
        }
        Ok(own)
    }

    /// `call`, a fire, a step, a launch, a wait, a catch-up or a cancel,
    /// handed a list to which it adds each firing it launches, a try due among
    /// them. Where it fails, with an error or a panic, those of them whose
    /// functions have returned land first
    /// ([`land_launched`](Net::land_launched)), and then it goes on
    /// (`firing.md` 2), each of them that failed kept for
    /// [`failed_beside_call_error`](Net::failed_beside_call_error).
    pub(super) fn landing_where_it_fails<R>(
        &mut self,
        call: impl FnOnce(&mut Net, &mut Vec<Firing>) -> Result<R, NetError>,
    ) -> Result<R, NetError> {
        self.failed_beside.clear();
        self.own_change = OwnChange::default();
        self.keys_due.is_at(Some(Part::Finds));
        let mut launched = Vec::new();
        let made = catch_unwind(AssertUnwindSafe(|| call(&mut *self, &mut launched)));
        if matches!(made, Ok(Ok(_))) {
            self.own_change = OwnChange::default();
        } else {
            self.own_change.ends(&launched);
            self.land_launched(&launched);
            self.keep_failed_beside(&launched);
        }
        self.keys_due.is_at(None);
        made.unwrap_or_else(|panic| resume_unwind(panic))
    }

    /// The call under way has landed what it found and launched the tries
    /// due, `launched`: what it does from here on is its own.
    fn own_part_begins(&mut self, launched: &[Firing]) {
        self.own_change.begins(launched);
        self.keys_due.is_at(Some(Part::Own));
    }

    /// What the last fire, step, launch or cancel asked of this net did
    /// itself, where that call failed, with an error or a panic: each firing
    /// it launched or reserved, or the one it had begun to cancel, taken.
    /// Not what it found to land, nor the tries it found due. Empty where it
    /// did not fail, or failed before its own part. Of a call that waits, a
    /// try its wait launched is among them.
    ///
    /// Hidden: for the runner crate, which answers a request by it.
    #[doc(hidden)]
    pub fn take_own_change(&mut self) -> Vec<Firing> {
        std::mem::take(&mut self.own_change).firings
    }

    /// Each firing that failed among those the last fire, step, launch,
    /// wait, catch-up or cancel asked of this net launched, or launched a
    /// later try of, in launch order, where that call failed
    /// too, with an error or a panic (`rules/firing.md` 2): one that failed
    /// before the call met its own failure, and one that failed as the call
    /// landed it, a try among them. Empty where the last such call did not
    /// fail, or launched nothing that failed, and for a net no such call was
    /// asked of.
    ///
    /// Of a [run](crate::drivers) that failed: what the call it failed in
    /// tells, then each other firing that failed in the net's tree while the
    /// run went, whoever launched it, in the order told. Not the one that is
    /// the run's own error, and none whose failure ends no run: one
    /// cancelled, or one that switched its transition off.
    ///
    /// The caller of a call that fails gets no [`Firing`] to read an
    /// [`outcome`](Firing::outcome) from, so it reads here what failed
    /// beside the error or the panic it was handed. Each is the
    /// [`FiringFailed`](crate::FiringFailed) its outcome holds, its
    /// [`path`](crate::FiringFailed::path) saying where from this net. Each
    /// is logged at error level too.
    ///
    /// ```
    /// use petritype::{Guard, Lent, NetBuilder, NetError, TakeArc, priority::Selector};
    ///
    /// let mut b = NetBuilder::new();
    /// let parcels = b.place::<u32>("Parcels");
    /// let letters = b.place::<u32>("Letters");
    /// b.seed(parcels, [1]);
    /// b.seed(letters, [1]);
    /// b.transition(
    ///     "Ship",
    ///     (TakeArc::new(parcels).named("parcel"),),
    ///     (),
    ///     |parcel: Lent<u32>| -> Result<(), std::io::Error> {
    ///         Err(std::io::Error::other(format!("parcel {} broke", *parcel)))
    ///     },
    /// )
    /// .inline();
    /// b.transition("Post", (TakeArc::new(letters).named("letter"),), (), |_: Lent<u32>| {});
    /// // The selector chooses among two, and declines the one left.
    /// b.selector(Selector::function("of two", (), |offered: &[petritype::priority::Offered]| {
    ///     offered.first().filter(|_| offered.len() > 1).map(|each| each.transition)
    /// }));
    /// let mut net = b.build()?;
    ///
    /// assert!(matches!(net.step(), Err(NetError::SelectionFailed(_))));
    /// let [failed] = net.failed_beside_call_error() else { panic!("one firing failed") };
    /// assert_eq!(failed.error.to_string(), "parcel 1 broke");
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn failed_beside_call_error(&self) -> &[crate::FiringFailed] {
        &self.failed_beside
    }

    /// Keeps, and logs, each of `launched` that failed, told from this net,
    /// the call that launched them having failed itself: once, though it
    /// launched several tries of one firing.
    fn keep_failed_beside(&mut self, launched: &[Firing]) {
        let failed: Vec<crate::FiringFailed> = launched
            .iter()
            .enumerate()
            .filter(|(at, firing)| {
                !launched[..*at]
                    .iter()
                    .any(|before| (before.net, before.id) == (firing.net, firing.id))
            })
            .filter_map(|(_, firing)| {
                let mut failed = firing.outcome()?.failure()?.clone();
                if !firing.path.is_empty() {
                    failed.path.clone_from(&firing.path);
                    failed.nested_ids.clone_from(&firing.nested_ids);
                    failed.names = self.way_names(&failed.path);
                }
                Some(failed)
            })
            .collect();
        for each in &failed {
            log::error!("a firing launched by a call that failed itself failed too: {each}");
        }
        self.failed_beside = failed;
    }

    /// Keeps, and logs, each of `told`, the failures told in this net's tree
    /// while a run of it went that failed, but `own`, the run's error, and
    /// those the call it failed in has kept already.
    pub(crate) fn keep_failed_beside_a_run(
        &mut self,
        told: Vec<crate::FiringFailed>,
        own: Option<&crate::FiringFailed>,
    ) {
        for mut failed in told {
            let same = |other: &crate::FiringFailed| {
                (other.firing, &other.nested_ids) == (failed.firing, &failed.nested_ids)
            };
            if own.is_some_and(same) || self.failed_beside.iter().any(same) {
                continue;
            }
            failed.names = self.way_names(&failed.path);
            log::error!("a firing failed too in a run that failed itself: {failed}");
            self.failed_beside.push(failed);
        }
    }

    /// Lands each firing of `launched`, which a call that failed launched
    /// here or in a net inside, in launch order, whose transition function
    /// had returned as this began and that no call has landed. It waits for
    /// no function still running, launches nothing and ends no other firing.
    /// The call's own failure goes on: an observer's as one lands is logged
    /// and counted, as every one is, and any other panic as one lands is
    /// logged; a key that a landing's change fails is met as the call ends
    /// ([`one_call`](Net::one_call)).
    fn land_launched(&mut self, launched: &[Firing]) {
        if launched.is_empty() {
            return;
        }
        let began = self.clock.shared().landing_begins();
        // What the observers let go of is logged, and goes no further.
        let ((), _) = self.keeping_panics(|net| {
            for firing in launched {
                let way: Vec<Level> = firing
                    .path
                    .iter()
                    .cloned()
                    .zip(&firing.nested_ids)
                    .map(|(step, &id)| Level { step, id })
                    .collect();
                // A net no longer where it was, or one a firing reads, is
                // passed over.
                let landed = catch_unwind(AssertUnwindSafe(|| {
                    let _ = net.within_way(&way, |inner: &mut Net, _: &[_]| {
                        let slot = &inner.transitions[firing.transition.0 as usize];
                        let lands = slot
                            .flight(firing.id)
                            .is_some_and(|flight| flight.returned_by(&began));
                        if lands {
                            inner.keeping_panics(|inner| inner.land_alone(firing.id));
                        }
                    });
                }));
                if let Err(panic) = landed {
                    log::warn!(
                        "firing {} of a call that failed panicked as it landed, beside the \
                         call's own failure, which goes on: {}",
                        firing.id,
                        crate::error::Panicked::of_payload(&*panic)
                    );
                }
            }
        });
    }

    /// Launches a reserved firing now and returns at once with it, its
    /// transition function handed `value`: the oldest reservation of the
    /// transition named, or the firing named by its id ([`Reservation`]).
    /// Its transition [waits for its
    /// launch](crate::TransitionBuilder::waits_for_launch), and a
    /// [`fire`](Net::fire), a [`step`](Net::step), a run or a control
    /// reserved it.
    ///
    /// At the launch, and only then, a thread is taken for the transition
    /// function, the net's parameters are read for it, its real-time limit
    /// starts and its [`Launched`](crate::Event::Launched) is logged, with
    /// `value` and no tokens, which its
    /// [`Reserved`](crate::Event::Reserved) told. The transition function
    /// reads `value` as
    /// [`FiringInfo::launch_value`](crate::FiringInfo::launch_value). From
    /// here the firing is in flight like any other, and the [`Firing`]
    /// handed back is the one its reservation handed back.
    ///
    /// It is refused with the reason, the first of these that applies, the
    /// reservation left standing: [`NetError::LaunchValueNotFinite`] for a
    /// number that is not finite, and any value for a firing whose transition
    /// has no transition function to hand it to, before anything else;
    /// [`NetError::UnknownTransition`]; [`NetError::FunctionStillRunning`];
    /// [`NetError::NetHeld`]; [`NetError::NotReserved`], when nothing named
    /// is reserved; [`NetError::NotEnabled`], its reason
    /// [`SwitchedOff`](crate::NotEnabledReason::SwitchedOff) naming the
    /// firing, while its transition is switched off; and
    /// [`NetError::WaitingForThread`] or [`NetError::ThreadUnavailable`], as
    /// for a named `fire`. Switched on again, it launches as if nothing had
    /// happened; [`cancel`](Net::cancel) ends it either way. Like any
    /// launching call, it first lands what has returned and fails what is
    /// out of time, in this net and every net inside it, as
    /// [`fire`](Net::fire) does.
    ///
    /// ```
    /// use petritype::control::Value;
    /// use petritype::{Launch, Lent, NetBuilder, NetError, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [1, 2]);
    /// let approve = b
    ///     .transition("Approve", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .auto_concurrency(2)
    ///     .waits_for_launch()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let reserved = net.step()?;
    /// assert_eq!(reserved.len(), 2, "both reserved in one step");
    /// assert!(reserved.iter().all(|firing| firing.is_reserved()));
    ///
    /// let second = net.launch(reserved[1].id(), Value::None)?;
    /// assert_eq!(second, reserved[1], "the firing named");
    /// let first = net.launch_with(approve, Value::Bool(true), Launch::WAIT)?;
    /// assert_eq!(first, reserved[0], "the oldest");
    /// assert!(matches!(net.launch(approve, Value::None), Err(NetError::NotReserved(_))));
    /// net.wait(&[second])?;
    /// assert_eq!(net.count(out.id()), 2);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As above.
    ///
    /// # Panics
    ///
    /// Not for a panicking transition function, which fails its firing. A
    /// panic of a parameter's `Clone` goes on to the caller, the firing
    /// still reserved; one of an observer goes on once the launch is whole.
    /// A launch that fails lands first what it launched whose function has
    /// returned, as [`fire`](Net::fire) does.
    pub fn launch(
        &mut self,
        reserved: impl Into<Reservation>,
        value: Value,
    ) -> Result<Firing, NetError> {
        self.launch_with(reserved, value, Launch::default())
    }

    /// [`launch`](Net::launch), judged against the thread limit
    /// `launch` states, and with `launch.wait`, returning only once the
    /// firing has landed or failed, its [`outcome`](Firing::outcome) set.
    ///
    /// # Errors
    ///
    /// As [`launch`](Net::launch)'s.
    pub fn launch_with(
        &mut self,
        reserved: impl Into<Reservation>,
        value: Value,
        launch: Launch,
    ) -> Result<Firing, NetError> {
        if let Value::Number(number) = value
            && !number.is_finite()
        {
            return Err(NetError::LaunchValueNotFinite { value: number });
        }
        let reserved = reserved.into();
        if value != Value::None {
            self.refuse_value_for_no_function(reserved)?;
        }
        self.one_call(Result::is_err, |net| {
            net.landing_where_it_fails(|net, launched| {
                let thread_limit = net.begin_launching(launch.threads, launched)?;
                net.own_part_begins(launched);
                let firing =
                    net.launch_named(reserved, value, &thread_limit, launch.wait, launched)?;
                if launch.wait {
                    net.wait_through(std::slice::from_ref(&firing), true, launched)?;
                }
                Ok(firing)
            })
        })
    }

    /// Refuses a launch that hands a value to `reserved` where its transition
    /// has no transition function to hand it to. What names nothing under way
    /// is left to the launch.
    fn refuse_value_for_no_function(&self, reserved: Reservation) -> Result<(), NetError> {
        let mut slots = self.transitions.iter().enumerate();
        let found = slots.find(|(index, slot)| match reserved {
            Reservation::Oldest(transition) => {
                TransitionId::of(self.family(), *index) == transition
            }
            Reservation::Firing(firing) => slot.flight(firing).is_some(),
        });
        match found {
            Some((index, slot)) if slot.function.is_none() => {
                Err(NetError::LaunchValueForNoFunction {
                    transition: TransitionId::of(self.family(), index),
                    name: slot.name.clone(),
                    firing: match reserved {
                        Reservation::Oldest(_) => None,
                        Reservation::Firing(firing) => Some(firing),
                    },
                })
            }
            _ => Ok(()),
        }
    }

    /// A launch of `reserved`, the net caught up: launched with its
    /// transition function started, an inline one landed, or refused with
    /// the first reason that applies, the reservation standing. One the
    /// caller would `wait` for, of an async function whose executor runs on
    /// the calling thread, is refused last of all. The firing is added to
    /// `called`, what the call launched, before an observer's panic goes on.
    pub(crate) fn launch_named(
        &mut self,
        reserved: Reservation,
        value: Value,
        thread_limit: &ThreadLimit,
        wait: bool,
        called: &mut Vec<Firing>,
    ) -> Result<Firing, NetError> {
        if let Reservation::Oldest(transition) = reserved
            && !self.knows(transition)
        {
            return Err(NetError::UnknownTransition { transition });
        }
        self.refuse_while_abandoned()?;
        self.refuse_while_held()?;
        let (transition, id) = self.reserved_named(reserved)?;
        let slot = &self.transitions[transition.0 as usize];
        if !slot.switched_on {
            return Err(NetError::NotEnabled {
                transition,
                name: slot.name.clone(),
                reason: Box::new(NotEnabledReason::SwitchedOff { firing: Some(id) }),
            });
        }
        if wait && self.waits_on_calling_thread(transition) {
            return Err(NetError::WaitWouldBlock(
                self.wait_would_block(transition, Some(id)),
            ));
        }
        let seat = self
            .seat_within(transition, thread_limit)
            .map_err(|no_seat| match no_seat {
                NoSeat::Unavailable(refused) => {
                    NoSeat::Unavailable(refused.staying(Stays::Reserved(id)))
                }
                NoSeat::NoSpawner(refused) => {
                    NoSeat::NoSpawner(refused.staying(Stays::Reserved(id)))
                }
                other => other,
            })
            .map_err(NoSeat::refusal)?;
        // An observer that panics at the launch does so once the firing is
        // in flight, and an inline one has landed.
        let (firing, told) = self.keeping_panics(|net| {
            let launched = net.launch_reserved(transition, id, seat, value);
            let firing = net.start(launched);
            if net.lands_at_launch(transition, firing.id) {
                net.land_alone(firing.id);
            }
            firing
        });
        called.push(firing.clone());
        resume(told);
        self.try_own_again(&firing, called)?;
        Ok(firing)
    }

    /// The transition and the id of the reserved firing `reserved` names.
    ///
    /// # Errors
    ///
    /// [`NotReserved`] when it names none.
    pub(super) fn reserved_named(
        &self,
        reserved: Reservation,
    ) -> Result<(TransitionId, FiringId), NotReserved> {
        match reserved {
            Reservation::Oldest(transition) => {
                let slot = &self.transitions[transition.0 as usize];
                slot.oldest_reserved()
                    .map(|id| (transition, id))
                    .ok_or_else(|| NotReserved {
                        net: self.id,
                        net_name: self.display_name(),
                        transition: Some((transition, slot.name.clone())),
                        firing: None,
                        waits_for_launch: slot.waits_for_launch,
                        cancel: false,
                        next_try_at: None,
                    })
            }
            Reservation::Firing(firing) => self
                .transitions
                .iter()
                .enumerate()
                .find_map(|(index, slot)| {
                    slot.flight(firing)
                        .filter(|flight| flight.is_reserved())
                        .map(|_| (TransitionId::of(self.family(), index), firing))
                })
                .ok_or_else(|| NotReserved {
                    net: self.id,
                    net_name: self.display_name(),
                    transition: None,
                    firing: Some(firing),
                    waits_for_launch: false,
                    cancel: false,
                    // A firing between tries launches when its next try is
                    // due, not on request.
                    next_try_at: self
                        .transitions
                        .iter()
                        .find_map(|slot| slot.flight(firing)?.next_try_at()),
                }),
        }
    }

    /// Blocks until each of `firings` has landed or failed, and hands back
    /// one [`Waited`] for each, in the same order: its
    /// [`Outcome`](super::Outcome). A firing that is
    /// [reserved](Firing::is_reserved) is not waited for, since
    /// nothing in the wait could launch it, and is handed back as it is,
    /// still reserved, in its place ([`Waited::Reserved`]): what comes back
    /// lines up, one for one, with what was handed.
    ///
    /// Meanwhile, at each look, it lands every firing whose transition
    /// function has returned, fails every one whose time is up and tells
    /// the return of each function abandoned that has returned, in this net
    /// and in every net inside it, as [`fire`](Net::fire) does, so that a try
    /// due here is not kept waiting for a share no call would free. A firing
    /// that has ended already, here or anywhere, answers at once. It waits
    /// on the functions' return and the firings' limits, never polling: a
    /// firing's limit bounds the wait, unless its transition is inline,
    /// whose function never waits.
    ///
    /// A firing between tries is waited for through its tries on a clock
    /// that moves, which each look reads once, before the tries due launch,
    /// so that a try that comes due as it looks is waited for; on one that
    /// stands still it is handed back between tries
    /// ([`Waited::BetweenTries`]) while its next try is not due. A try due
    /// that waits for a thread is waited for on either clock, until a call
    /// on a thread in this net or a net inside it gives its share back: the
    /// wait is woken by each such call's return, and by its real-time limit.
    /// Where nothing the wait does could launch the try, its transition
    /// switched off, a net around holding this one still, or no call on a
    /// thread here or inside to give a thread back, as where only the nets
    /// around a net a scope lends hold it, the firing is handed back
    /// between tries at once, but for a net-time deadline ahead on a clock
    /// that moves.
    ///
    /// A firing may be of this net or of any net inside it, at any depth,
    /// wherever in the tree that net is now, whichever net's call launched it:
    /// the wait is the same. While another firing has that net, with its
    /// token or at its port, nothing lands or launches there, and the wait
    /// goes on until that firing ends.
    ///
    /// # Errors
    ///
    /// [`NetError::ForeignFiring`] for a firing that has not ended and that
    /// this net cannot reach, nothing waited for
    /// ([`FiringOutOfReach`](crate::FiringOutOfReach) says why); and
    /// [`NetError::FunctionStillRunning`] for a firing between tries whose
    /// try is due and a function the engine abandoned keeps from
    /// launching, where that function's transition is not
    /// [switched off when its firing fails](crate::TransitionBuilder::switched_off_when_failed):
    /// one whose transition is, the wait waits for. [`NetError::WaitWouldBlock`]
    /// when it would block for an async function whose executor runs tasks
    /// only on the calling thread, in flight, abandoned, or due to try
    /// again: nothing would run it meanwhile. [`NetError::ThreadUnavailable`]
    /// for a try due anywhere in the tree that the system refuses a thread,
    /// as [`catch_up`](Net::catch_up) says, what is in flight left so, unless
    /// each of `firings` had ended or was reserved as the wait began. A wait
    /// that fails lands first what it launched whose function has returned,
    /// as a [`fire`](Net::fire) does.
    pub fn wait(&mut self, firings: &[Firing]) -> Result<Vec<Waited>, NetError> {
        self.one_call(Result::is_err, |net| {
            net.landing_where_it_fails(|net, launched| {
                // It was asked for the firings it lands.
                net.keys_due.is_at(None);
                net.wait_through(firings, true, launched)
            })
        })
    }

    /// [`wait`](Net::wait), each landing in it a call of its own where none
    /// is under way, each firing whose later try it launches added to
    /// `launched`; without `tries`, a run's wait, a firing is waited for until
    /// the try in flight as the wait began is over, though its next is due at
    /// once and launches as the wait ends: that try is the run's to land as it
    /// goes on, and holds back no more than any the run launches. Nor does a
    /// try launch in a run's wait once a firing has failed so that the run
    /// ends (`firing.md` 4). A run reads each firing's own handle, not what
    /// this hands back.
    pub(crate) fn wait_through(
        &mut self,
        firings: &[Firing],
        tries: bool,
        launched: &mut Vec<Firing>,
    ) -> Result<Vec<Waited>, NetError> {
        for firing in firings.iter().filter(|firing| firing.outcome().is_none()) {
            self.way_to(firing)?;
        }
        let (tell, heard) = mpsc::channel();
        // A wait for a limit on a source of real time moved by hand is
        // woken by each move, to read it again.
        let source = self.real_time();
        let moved = tell.clone();
        let _listening = source.listen(Arc::new(move || {
            let _ = moved.send(Ping::Time);
        }));
        let clock = self.clock.shared();
        // Where each has ended or is reserved, the wait answers at once,
        // whatever else is due.
        let pending = firings
            .iter()
            .any(|firing| firing.outcome().is_none() && !firing.is_reserved());
        let mut stopped = false;
        loop {
            // What has come back anywhere in the tree, and a return of a
            // function abandoned inside, frees the share a try here may
            // need, which no return of this net's would tell the wait.
            let ended = self.land_down();
            stopped |= !tries && ended.iter().any(|(_, ended)| one_ends_a_run(ended));
            // Asked before the tries due launch, one of these firings' own
            // next try among them.
            let tried = !tries
                && firings.iter().all(|firing| {
                    firing.outcome().is_some() || firing.is_reserved() || firing.is_between_tries()
                });
            // Read once, before the tries due launch: a try that comes due
            // after it is ahead, and waited for.
            let now = clock.now();
            if !stopped {
                let looks = if tries {
                    Looks::Once
                } else {
                    Looks::OnceInARun
                };
                match self.launch_tries_due(launched, looks) {
                    Err(refused) if pending => return Err(refused),
                    Ok(tried) => stopped = !tries && one_ends_a_run(&tried),
                    Err(_) => {}
                }
            }
            if tried {
                break;
            }
            // A reserved firing is not waited for: nothing in the wait could
            // launch it; nor one between tries on a clock that stands still,
            // its try not yet due, or whose transition is switched off. A
            // try due that a function the engine abandoned keeps from
            // launching is waited for where its transition is switched off
            // when its firing fails, and is the wait's error otherwise.
            let mut functions = Vec::new();
            let mut waits = false;
            let mut threads = false;
            let mut awaited = Vec::new();
            let mut inside = false;
            let mut held_by = false;
            for firing in firings {
                if firing.outcome().is_some()
                    || firing.is_reserved()
                    || (!tries && firing.is_between_tries())
                {
                    continue;
                }
                let way = self.way_to(firing)?;
                let wait = self.waits_for_try(firing, &way, now)?;
                inside |= !way.is_empty() && !matches!(wait, TryWait::No);
                match wait {
                    TryWait::No => {}
                    TryWait::Yes => {
                        waits = true;
                        awaited.push((firing, way));
                    }
                    TryWait::ForHolder => {
                        waits = true;
                        held_by = true;
                    }
                    TryWait::ForThread => {
                        waits = true;
                        threads = true;
                        awaited.push((firing, way));
                    }
                    TryWait::ForReturns(watches) => {
                        waits = true;
                        awaited.push((firing, way));
                        functions.extend(watches);
                    }
                    TryWait::Refused(refused) => {
                        return Err(NetError::FunctionStillRunning(refused));
                    }
                }
            }
            if !waits {
                break;
            }
            // Told when any transition function of this net returns, to
            // land it as it comes; woken at the first limit, a real-time
            // limit or a deadline on a clock that moves, and at the first
            // try due. A firing whose task its executor let go of is looked
            // at after arming too: the task tells whoever was armed when it
            // let go, which may have been after the sweep and before this
            // armed.
            let mut returned = false;
            let mut left: Option<Duration> = None;
            let mut sooner = |time_left: Duration| {
                left = Some(left.map_or(time_left, |left: Duration| left.min(time_left)));
            };
            returned |= self.arm_flights(&tell, now, &mut sooner);
            // A run lands every firing in flight in its tree, and launches
            // the tries due there, as they come, also while it waits for a
            // firing of its own (`firing.md` 4, 27). A wait for a firing of a
            // net inside is told of it as of one of this net's own.
            if !tries || inside {
                returned |= self.arm_flights_within(&tell, now, &mut sooner);
            }
            for watch in &functions {
                returned |= watch.arm_return(&tell);
            }
            // A try due that waits for a thread waits for every call on a
            // thread in the tree, here or inside: each tells the wait once
            // its thread is done with it, its result or its return then
            // with its net, and wakes it at its real-time limit. A call in a
            // net a firing has with its token gives its thread back only once
            // that firing, wherever in the tree it is, has let go.
            if threads {
                let mut held = Vec::new();
                self.watches_held(false, &mut held);
                for (_, watch) in &self.summary().on_threads {
                    if held.iter().any(|each| Arc::ptr_eq(each, watch)) {
                        continue;
                    }
                    returned |= watch.arm_return(&tell);
                    if !watch.returned() && watch.is_launched() {
                        sooner(watch.ends_in());
                    }
                }
                if !held.is_empty() {
                    returned |= self.arm_flights_within(&tell, now, &mut sooner);
                    held_by = true;
                }
            }
            // A try not due yet, in a net a firing has with its token, which
            // the walk above passes over: the look once it is due says what
            // the wait waits for then.
            for (firing, way) in awaited.iter().filter(|(_, way)| !way.is_empty()) {
                let next = self.at_the_end_of(way).and_then(|net| {
                    let slot = net.transitions.get(firing.transition.0 as usize)?;
                    slot.flight(firing.id)?.next_try_at()
                });
                if let Some(until) = next
                    .filter(|&next| next > now)
                    .and_then(|next| clock.real_time_until(next))
                {
                    sooner(until);
                }
            }
            // A net a firing has with its token is let go as that firing
            // ends, or as the last function that may keep the token returns.
            if held_by {
                let mut keepers = Vec::new();
                self.may_keep_tokens(&mut keepers);
                for watch in keepers {
                    returned |= watch.arm_return(&tell);
                }
            }
            if returned {
                continue;
            }
            // Nothing runs an async function whose executor runs on this
            // thread while the wait blocks it.
            if let Some(refused) = self.would_block(&awaited, &functions) {
                return Err(NetError::WaitWouldBlock(refused));
            }
            // A transition function that has returned and not yet handed
            // its result over tells the wait when it does; one still out
            // has a limit.
            assert!(
                source.hear(&heard, left).is_ok(),
                "the wait keeps a sender of its own channel"
            );
        }
        Ok(firings
            .iter()
            .map(|firing| match firing.outcome() {
                Some(outcome) => Waited::Ended(outcome.clone()),
                None if firing.is_between_tries() => Waited::BetweenTries(firing.clone()),
                None => Waited::Reserved(firing.clone()),
            })
            .collect())
    }

    /// Has each firing of this net's own in flight tell `tell` as its
    /// function returns, and hands `sooner` the real time until each comes
    /// to the first limit it runs out of, or, between tries, until its next
    /// try is due, or its deadline, the look before this having read the
    /// clock at `now`: true where one has returned already.
    fn arm_flights(
        &self,
        tell: &mpsc::Sender<Ping>,
        now: SystemTime,
        sooner: &mut dyn FnMut(Duration),
    ) -> bool {
        let clock = self.clock.shared();
        let mut returned = false;
        for slot in &self.transitions {
            for flight in slot.flights.iter().filter(|flight| !flight.is_reserved()) {
                if flight.end.arm(tell) || flight.let_go() {
                    returned = true;
                } else if let Some(next_try_at) = flight.next_try_at() {
                    // A try due by the look's reading and not launched
                    // waits for a thread or a function's return, which
                    // tell the wait; one due since wakes it at once.
                    if slot.switched_on
                        && next_try_at > now
                        && let Some(until) = clock.real_time_until(next_try_at)
                    {
                        sooner(until);
                    }
                    if let Some(until) = flight
                        .watch
                        .deadline_at()
                        .and_then(|deadline| clock.real_time_until(deadline))
                    {
                        sooner(until);
                    }
                } else if !flight.watch.returned() && flight.watch.is_launched() {
                    sooner(flight.watch.ends_in());
                }
            }
        }
        returned
    }

    /// [`arm_flights`](Net::arm_flights) of every net inside this one that a
    /// look lands in, at any depth: at rest, a passive place's included, and
    /// carried by no token a firing reads.
    fn arm_flights_within(
        &self,
        tell: &mpsc::Sender<Ping>,
        now: SystemTime,
        sooner: &mut dyn FnMut(Duration),
    ) -> bool {
        let mut returned = false;
        self.each_at_work(&mut |inside, summary| {
            let by_token = matches!(inside.step, PathStep::Token { .. });
            if summary.flights + summary.between_tries == 0
                || !inside.at_rest
                || (by_token && inside.held)
            {
                return;
            }
            returned |= inside.net.arm_flights(tell, now, sooner);
            returned |= inside.net.arm_flights_within(tell, now, sooner);
        });
        returned
    }

    /// The watch of each firing in flight in a net inside this one, at any
    /// depth, that a firing has with its token or an abandoned function
    /// keeps, this one `held` so or not.
    fn watches_held(&self, held: bool, found: &mut Vec<Arc<super::FunctionWatch>>) {
        self.each_at_work(&mut |inside, summary| {
            let by_token = matches!(inside.step, PathStep::Token { .. });
            let held = held || (by_token && (inside.held || !inside.at_rest));
            if summary.flights == 0 {
                return;
            }
            if held {
                let flights = inside.net.transitions.iter().flat_map(|slot| &slot.flights);
                let in_flight = flights.filter(|flight| !flight.is_waiting());
                found.extend(in_flight.map(|flight| Arc::clone(&flight.watch)));
            }
            inside.net.watches_held(held, found);
        });
    }

    /// The way down from this net to the net of `firing`, which has not
    /// ended, wherever in this net's tree that is now; empty for this net.
    ///
    /// # Errors
    ///
    /// [`NetError::ForeignFiring`] where it is not inside this net: in
    /// another tree, or around this net, which a scope lends.
    fn way_to(&self, firing: &Firing) -> Result<Way, NetError> {
        if firing.net == self.id {
            return Ok(Way::new());
        }
        // Where its handle says, unless its token was moved since.
        let told = firing.way();
        if !told.is_empty() && self.lands_along(&told) != Along::Astray {
            return Ok(told);
        }
        self.find_way(firing.net)
            .or_else(|| self.find_way_in_hold(firing.net))
            .ok_or_else(|| {
                let around = self.clock.is_inside() && firing.end.began_in(&self.clock.shared());
                self.out_of_reach(
                    firing,
                    if around {
                        OutOfReach::AroundTheScope
                    } else {
                        OutOfReach::AnotherTree
                    },
                )
            })
    }

    /// The refusal of a wait for `firing` asked of this net.
    fn out_of_reach(&self, firing: &Firing, why: OutOfReach) -> NetError {
        NetError::ForeignFiring(Box::new(FiringOutOfReach {
            net: self.id,
            firing: firing.id,
            transition: firing.transition,
            name: firing.end.name().to_owned(),
            from: firing.net,
            why,
            net_name: self.display_name(),
        }))
    }

    /// The net `way` leads down to from this one.
    fn at_the_end_of(&self, way: &[Level]) -> Option<&Net> {
        way.iter()
            .try_fold(self, |net, level| net.step_into(&level.step))
    }

    /// Whether the net `way` leads down to is held still, or a net on the
    /// way is, for a transition that waits for its token, or by a net around
    /// this one: it then launches nothing until a step or a fire of the net
    /// that holds it lets it go.
    fn is_held_still_along(&self, way: &[Level]) -> bool {
        if self.refuse_while_held().is_err() {
            return true;
        }
        let mut held = self.held_from_around();
        let mut at = Some(self);
        way.iter().any(|level| {
            if let Some(net) = at {
                held.extend(net.holds.iter().map(|&(_, held)| held));
                at = net.step_into(&level.step);
            }
            held.contains(&level.id)
        })
    }

    /// Whether a firing has the net `way` leads down to, with its token or, with
    /// `ports`, at a port of a subnet on the way: `None` where none has. `true`
    /// where a wait comes to the end of that, since each such firing is in
    /// flight or its abandoned function has still to return; `false` where one
    /// waits for its launch or for its next try, or where a
    /// [`Loan`](crate::Loan) that the program has not dropped keeps the token.
    fn is_let_go(&self, way: &[Level], ports: bool) -> Option<bool> {
        let mut waits = Vec::new();
        if let Some(last) = way.last()
            && self.lands_along(way) == Along::Held
        {
            let holders = self.net_held_by(last.id);
            waits.extend(
                holders
                    .iter()
                    .map(|each| !each.reserved && !each.between_tries),
            );
            if waits.is_empty() {
                let mut keepers = Vec::new();
                self.may_keep_tokens(&mut keepers);
                waits.push(!keepers.is_empty());
            }
        }
        let mut at = Some(self);
        for level in way.iter().filter(|_| ports) {
            let Some(net) = at else { break };
            if let PathStep::Subnet { place } = level.step {
                let held = Net::holding_at_ports(&[(net, place)]);
                waits.extend(
                    held.iter()
                        .map(|(_, each)| each.state == crate::transition::UnderWay::InFlight),
                );
            }
            at = net.step_into(&level.step);
        }
        (!waits.is_empty()).then(|| waits.iter().all(|&waits| waits))
    }

    /// The refusal of a step that waits, asked before its first choice,
    /// where any of this net's firable transitions, the only ones a step
    /// launches, is async and the tree's executor runs on the calling
    /// thread ([`waits_on_calling_thread`](Net::waits_on_calling_thread)):
    /// which of them it launches is known only as it launches. Firable as
    /// the step read it when it started: its `members`, or, in a net of one
    /// priority, whose members are those that can launch now, every enabled
    /// transition, those that wait for a free token included.
    fn refuse_step_that_would_block(
        &self,
        members: &[TransitionId],
    ) -> Result<(), crate::error::StepError> {
        if !self
            .spawner()
            .is_some_and(|spawner| spawner.on_the_calling_thread())
        {
            return Ok(());
        }
        let firable = match self.uniform_priority() {
            Some(_) => self.ranking()?.firable(),
            None => members.to_vec(),
        };
        match firable
            .into_iter()
            .find(|&transition| self.waits_on_calling_thread(transition))
        {
            Some(transition) => Err(crate::error::StepError::WaitWouldBlock(
                self.wait_would_block(transition, None),
            )),
            None => Ok(()),
        }
    }

    /// What a wait that would block now for `awaited` and the returns of
    /// `functions` would block on, if anything: an async function whose
    /// executor runs tasks only on this thread, of a firing in flight, a
    /// try not yet launched, or a function the engine abandoned. Not a
    /// firing whose task the executor let go of, which nothing need run:
    /// the wait waits for the task to let go of the firing, which tells it.
    fn would_block(
        &self,
        awaited: &[(&Firing, Way)],
        functions: &[Arc<super::FunctionWatch>],
    ) -> Option<WaitWouldBlock> {
        for (firing, way) in awaited {
            let Some(net) = self.at_the_end_of(way) else {
                continue;
            };
            let Some((slot, flight)) = net
                .transitions
                .get(firing.transition.0 as usize)
                .and_then(|slot| Some((slot, slot.flight(firing.id)?)))
            else {
                continue;
            };
            let blocks = if flight.is_between_tries() {
                net.waits_on_calling_thread(firing.transition)
            } else {
                slot.function.is_async() && !flight.watch.let_go() && flight.watch.would_block()
            };
            if blocks {
                let path: Vec<PathStep> = way.iter().map(|level| level.step.clone()).collect();
                return Some(WaitWouldBlock {
                    names: self.way_names(&path),
                    path,
                    ..net.wait_would_block(firing.transition, Some(firing.id))
                });
            }
        }
        self.abandoned_everywhere()
            .into_iter()
            .find(|each| {
                each.watch.would_block()
                    && functions
                        .iter()
                        .any(|watch| Arc::ptr_eq(watch, &each.watch))
            })
            .map(|each| WaitWouldBlock {
                firing: Some(each.firing),
                transition: each.transition,
                name: each.name,
                path: Vec::new(),
                names: None,
            })
    }

    /// Whether a wait waits for `firing`, not reserved and not ended, of the
    /// net `way` leads down to, by
    /// the clock's reading `now`, taken before the look's tries due
    /// launched: one in flight, yes; one between tries, while its
    /// transition is switched on, on a clock that moves, or once its try is
    /// due: for the returns of the functions the engine abandoned that keep
    /// a try due from launching where each belongs to a transition switched
    /// off when its firing fails, and their refusal where one does not;
    /// else for a thread, while a call on a thread in its tree could give
    /// one back. Where none could, or the net is held still, nothing the
    /// wait does launches the try: it waits only for a net-time deadline
    /// ahead on a clock that moves, which ends the firing.
    ///
    /// A firing whose net another firing has with its token lands, fails and
    /// tries only once that one lets go, and a try waits for a firing at a port
    /// of its subnet too: the wait waits for those that end by themselves.
    ///
    /// # Errors
    ///
    /// [`NetError::ForeignFiring`] for one in flight in a net that a loan
    /// keeps, which nothing in the wait would end.
    fn waits_for_try(
        &self,
        firing: &Firing,
        way: &[Level],
        now: SystemTime,
    ) -> Result<TryWait, NetError> {
        if !firing.is_between_tries() {
            // A token whose net has a function running is taken only by a
            // firing of one try that does not wait for its launch
            // (`enabling.md` 8), so what keeps it for good is a loan.
            return match self.is_let_go(way, false) {
                None => Ok(TryWait::Yes),
                Some(true) => Ok(TryWait::ForHolder),
                Some(false) => Err(self.out_of_reach(firing, OutOfReach::KeptByALoan)),
            };
        }
        let Some((slot, flight)) = self.at_the_end_of(way).and_then(|net| {
            let slot = net.transitions.get(firing.transition.0 as usize)?;
            Some((slot, slot.flight(firing.id)?))
        }) else {
            return Ok(TryWait::No);
        };
        if !slot.switched_on {
            return Ok(TryWait::No);
        }
        let still = self.clock_rate() == Some(0.0);
        if flight.next_try_at().is_none_or(|at| at > now) {
            return Ok(if still { TryWait::No } else { TryWait::Yes });
        }
        Ok(match self.run_blocked() {
            Some(Ok(watches)) => TryWait::ForReturns(watches),
            Some(Err(refused)) => TryWait::Refused(refused),
            None => match self.is_let_go(way, true) {
                Some(true) if !still => TryWait::ForHolder,
                None if !self.is_held_still_along(way) && !self.summary().on_threads.is_empty() => {
                    TryWait::ForThread
                }
                // Its deadline ends it there, unless a firing has its net.
                _ if !still
                    && self.lands_along(way) == Along::Lands
                    && flight.watch.deadline_at().is_some_and(|at| at > now) =>
                {
                    TryWait::Yes
                }
                _ => TryWait::No,
            },
        })
    }

    /// Launches every try due in this net and in every net inside it, in
    /// the order [`each_try_due`](Net::each_try_due) gives, within the
    /// tree's thread limit, each inline one landed: what a call that lands
    /// and fails firings does once it has. Hands back the firings whose
    /// tries it launched, or failed as they were to launch, each with the
    /// way down to its net; each firing whose try launches is added to
    /// `launched` at once; `looks` as in
    /// [`launch_tries_down`](Net::launch_tries_down).
    ///
    /// # Errors
    ///
    /// As [`launch_tries_down`](Net::launch_tries_down)'s.
    pub(crate) fn launch_tries_due(
        &mut self,
        launched: &mut Vec<Firing>,
        looks: Looks,
    ) -> Result<Vec<Firing>, NetError> {
        let thread_limit = self.thread_limit(self.limit_in_force());
        let wake = self.wake_in_force();
        self.launch_tries_down((thread_limit, looks), wake.as_ref(), launched)
            .map(|(_, tried)| tried)
    }

    /// [`launch_tries_due`](Net::launch_tries_due) within `thread_limit`,
    /// handed back, each try whose net gives
    /// it nothing to call when its transition function returns calling
    /// `wake`. It looks ([`each_try_due`](Net::each_try_due)) as `looks`
    /// says: once, what comes due meanwhile the next call's, or until none is
    /// due. An inline try lands as it
    /// launches, and one that fails with its next due at once is tried
    /// again before any other. For a run none launches after a
    /// firing has failed here so that the run ends, or a key has in the call
    /// so far (`firing.md` 4). None launches while a
    /// function the engine abandoned runs in the tree, or in a net around
    /// it that lent it (`firing.md` 19). Each firing whose try launches is
    /// added to `into` at once, so that a caller has it where a panic ends
    /// the launching.
    ///
    /// # Errors
    ///
    /// [`NetError::ThreadUnavailable`] when the system refuses a try a
    /// thread with no call on a thread counted in the tree (`firing.md` 27),
    /// and [`NetError::NoSpawner`] when no executor takes the task of an
    /// async one (`firing.md` 14), with the way down to its net: nothing
    /// more launches, and the inline tries launched before it have landed.
    pub(super) fn launch_tries_down(
        &mut self,
        (thread_limit, looks): (ThreadLimit, Looks),
        wake: Option<&Wake>,
        into: &mut Vec<Firing>,
    ) -> Result<(ThreadLimit, Vec<Firing>), NetError> {
        if self.summary().between_tries == 0 || !self.abandoned_everywhere().is_empty() {
            return Ok((thread_limit, Vec::new()));
        }
        let mut seats = OwnSeats {
            thread_limit,
            launched: Vec::new(),
            tried: Vec::new(),
            ended: Vec::new(),
            wake: wake.cloned(),
            wait: false,
        };
        let mut above = self.held_from_around();
        let mut tried: Vec<Firing> = Vec::new();
        let mut refused = None;
        let late = self.each_try_due(
            looks == Looks::UntilNoneDue,
            &mut above,
            &mut |_| {},
            &mut |net, due, late| {
                if looks != Looks::Once
                    && (one_ends_a_run(late) || one_ends_a_run(&tried) || net.a_key_failed_so_far())
                {
                    return Went::Stop;
                }
                // A net no longer where the walk found it launches nothing.
                let launching = catch_unwind(AssertUnwindSafe(|| {
                    net.within_way(&due.way, |inner: &mut Net, _: &[_]| {
                        inner.launch_and_land_due_try(due.firing, due.transition, &mut seats)
                    })
                    .unwrap_or(Ok(None))
                }));
                let launched = std::mem::take(&mut seats.tried);
                let ended = std::mem::take(&mut seats.ended);
                into.extend(launched.iter().map(|each| along(&due.way, each.clone())));
                // A firing failed as its try was to launch has ended, in this
                // call as much as one whose try launched.
                into.extend(ended.iter().map(|each| along(&due.way, each.clone())));
                let failed = !ended.is_empty();
                // Once, though several of its tries ran.
                tried.extend(
                    launched
                        .into_iter()
                        .chain(ended)
                        .next()
                        .map(|firing| along(&due.way, firing)),
                );
                match launching.unwrap_or_else(|panic| resume_unwind(panic)) {
                    Err(unseated) => {
                        let path = due.way.iter().map(|level| level.step.clone()).collect();
                        refused = Some(unseated.at(path));
                        Went::Stop
                    }
                    Ok(landed) if failed || landed == Some(true) => Went::Moved,
                    Ok(Some(_)) => Went::Launched,
                    Ok(None) => Went::On,
                }
            },
        );
        if let Some(refused) = refused {
            return Err(refused.named_from(self).into());
        }
        tried.extend(late);
        Ok((seats.thread_limit, tried))
    }

    /// [`try_own_again`](Net::try_own_again) of firing `id` of `transition`,
    /// this net the one `way` leads down to from the net asked.
    pub(crate) fn try_again_inside(
        &mut self,
        id: FiringId,
        transition: TransitionId,
        launched: &mut Vec<Firing>,
        way: &[Level],
    ) -> Result<(), Unseated> {
        self.try_again(id, transition, &mut Again { launched, way })
    }

    /// Runs the next tries of `firing`, of this net, which the call launched
    /// and landed, where each is due at once ([`try_again`](Net::try_again)),
    /// each added to `launched`.
    ///
    /// # Errors
    ///
    /// As [`try_again`](Net::try_again)'s.
    pub(crate) fn try_own_again(
        &mut self,
        firing: &Firing,
        launched: &mut Vec<Firing>,
    ) -> Result<(), NetError> {
        let mut again = Again { launched, way: &[] };
        self.try_again(firing.id, firing.transition, &mut again)
            .map_err(|refused| refused.at(Vec::new()).into())
    }

    /// Lands every firing whose transition function has returned, in the
    /// order the firings were launched, and fails every one whose time is
    /// up, without blocking, in this net and in every net inside it, a net
    /// before the nets inside it. Which functions have returned is judged
    /// once, as the landing begins, as by every call that lands: one that
    /// returns while it goes on, in whichever net, is landed by the next.
    /// Then it launches the tries due there, across
    /// the tree the earliest due first, then the net reached first, then
    /// the lower firing id, looking for them once, as a
    /// [`fire`](Net::fire) does. Hands
    /// back what it ended of this net's own, in the order of the firings'
    /// ids, each with its [`Outcome`](super::Outcome); what it ended inside
    /// is told to the nets' observers and logs, and handed back by
    /// [`catch_up_deep`](Net::catch_up_deep).
    ///
    /// For a program that draws frames and must not stop to wait. It also
    /// logs [`Event::FunctionReturned`](crate::Event::FunctionReturned) for
    /// each function the engine abandoned that has returned, here or
    /// inside.
    ///
    /// ```
    /// use std::time::Duration;
    /// # use petritype::{Lent, NetBuilder, Outcome, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [1]);
    /// let copy = b
    ///     .transition("Copy", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let firing = net.fire(copy)?.expect("named");
    /// let mut ended = Vec::new();
    /// while ended.is_empty() {
    ///     // ... the program draws a frame ...
    ///     std::thread::sleep(Duration::from_millis(1));
    ///     ended = net.catch_up()?;
    /// }
    /// assert_eq!(ended, [firing.clone()]);
    /// assert!(matches!(firing.outcome(), Some(Outcome::Landed { .. })));
    /// assert_eq!(net.count(out.id()), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`NetError::ThreadUnavailable`] when the system refuses a thread to
    /// a try due, here or inside, with no call on a thread counted in the
    /// tree, so that no landing could give one back: the firing stays
    /// between tries, its try due, and the next call that lands launches it
    /// where a thread can be had. So too, with [`NetError::NoSpawner`], when
    /// no executor takes the task of an async one. What has returned has
    /// landed, and what is out of time has failed, all the same, each told
    /// to the nets' observers and logs and by its own [`Firing::outcome`],
    /// and a firing whose later try this launched and that failed also by
    /// [`failed_beside_call_error`](Net::failed_beside_call_error).
    pub fn catch_up(&mut self) -> Result<Vec<Firing>, NetError> {
        self.one_call(Result::is_err, |net| {
            net.landing_where_it_fails(Net::land_and_launch_due)
        })
    }

    /// [`catch_up`](Net::catch_up), within its call, each firing whose later
    /// try it launches added to `launched`.
    pub(super) fn land_and_launch_due(
        &mut self,
        launched: &mut Vec<Firing>,
    ) -> Result<Vec<Firing>, NetError> {
        let mut ended: Vec<Firing> = self
            .land_down()
            .into_iter()
            .filter(|(way, _)| way.is_empty())
            .flat_map(|(_, own)| own)
            .collect();
        // The tries due launch then; an inline one here has ended.
        ended.extend(
            self.launch_tries_due(launched, Looks::Once)?
                .into_iter()
                .filter(|firing| firing.path.is_empty() && firing.outcome().is_some()),
        );
        ended.sort_by_key(|firing| firing.id.0);
        ended.dedup();
        Ok(ended)
    }

    /// [`catch_up`](Net::catch_up) but for the tries due, which it leaves:
    /// what had returned as the landing `began` landed, and what is out of
    /// time failed.
    pub(super) fn land_and_fail(&mut self, began: &LandingBegan) -> Vec<Firing> {
        let mut ended = self.land_returned(began);
        // A firing that tries again has not ended.
        ended.retain(|firing| firing.outcome().is_some());
        ended.extend(self.sweep_firings_but(None, Some(began)));
        ended.sort_by_key(|firing| firing.id.0);
        ended.dedup();
        ended
    }

    /// The thread limit in force in this net's tree, the outermost net and
    /// every net inside it: the number the last call on any net of the tree
    /// that stated one stated ([`set_thread_limit`](Net::set_thread_limit),
    /// [`Launch`], a run's [`Mode`](crate::drivers::Mode)), 16 until one
    /// does. What a launch anywhere in the tree that states none is judged
    /// against, and a transition
    /// [waiting for a thread](Net::is_waiting_for_thread) between calls.
    pub fn threads(&self) -> NonZeroUsize {
        self.clock.shared().threads()
    }

    /// States the thread limit of this net's tree, the outermost net and
    /// every net inside it, as a launching call that states one does
    /// ([`Launch::threads`], a run's [`Mode`](crate::drivers::Mode)), and
    /// launches nothing: `limit` is in force in the whole tree until
    /// another is stated, and [`threads`](Net::threads) reads it on every
    /// net of the tree.
    ///
    /// A limit below the [threads in use](Net::threads_in_use) is in force
    /// too and stops nothing: every call on a thread goes on, and no
    /// function that needs a thread starts until what is in use fits the
    /// limit with it. It lands nothing, where a launching call first lands
    /// what has returned. It is never refused: like a launching call it
    /// asks for the net itself, which a transition function is not lent,
    /// and which no scope lends while a firing holds it.
    ///
    /// ```
    /// use std::num::NonZeroUsize;
    ///
    /// use petritype::{Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// b.seed(inbox, [1]);
    /// b.transition("Post", (TakeArc::new(inbox).named("letter"),), (), |_: Lent<u32>| {});
    /// let mut net = b.build()?;
    /// assert_eq!(net.threads().get(), 16, "none stated yet");
    ///
    /// net.set_thread_limit(NonZeroUsize::MIN);
    /// assert_eq!(net.threads().get(), 1);
    /// assert_eq!(net.count(inbox.id()), 1, "nothing launched");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_thread_limit(&mut self, limit: NonZeroUsize) {
        self.state_threads(limit);
    }

    /// Makes `threads` the thread limit in force in this net's tree: what
    /// [`set_thread_limit`](Net::set_thread_limit), a launching call that
    /// states one ([`begin_launching`](Net::begin_launching)) and a run
    /// that does each call.
    pub(crate) fn state_threads(&self, threads: NonZeroUsize) {
        self.clock.shared().set_threads(threads);
    }

    /// Whether the system refused a thread to a launch anywhere in this
    /// net's tree, the outermost net and every net inside it, while a call
    /// on a thread counted there, and no call's share has been given back
    /// in the tree since. Until one is, every transition function that
    /// needs a thread waits for one, as if the [thread limit](Net::threads)
    /// were reached, though the system would start one meanwhile: a launch
    /// of it is refused [`NetError::WaitingForThread`], its `refused` true,
    /// and its transition [waits for a thread](Net::is_waiting_for_thread).
    /// A share is given back as the net records how a call ended, its
    /// firing landed or failed or its try failed, or tells an abandoned
    /// function's return.
    pub fn thread_refused(&self) -> bool {
        self.clock.shared().thread_refused()
    }

    /// A call's share of a thread given back in this net's tree: a thread
    /// the system refused is asked for again.
    pub(crate) fn share_given_back(&self) {
        self.clock.shared().set_thread_refused(false);
    }

    /// Takes the firing `id` of `transition` out of flight: a call on a
    /// thread counted out, its share given back. Each firing between tries
    /// in the nets its tokens carry whose deadline has passed notes that it
    /// held them ([`lets_go`](Net::lets_go)): where it goes between tries, or
    /// its function is abandoned, whatever lets go of them last is noted
    /// after it.
    pub(crate) fn take_flight(
        &mut self,
        transition: TransitionId,
        id: FiringId,
    ) -> Option<crate::transition::Flight> {
        let mut flight = self.transitions[transition.0 as usize].take_flight(id)?;
        if flight.counted.take().is_some() {
            self.share_given_back();
        }
        self.lets_go(flight.held(), (id, transition), None);
        Some(flight)
    }

    /// A call of the transition function of `transition` on a thread, of its
    /// firing `firing`, counted in this net's tree from now, one the engine
    /// has `abandoned` or not; `None` for one that takes no thread.
    pub(crate) fn count_call(
        &self,
        transition: TransitionId,
        firing: FiringId,
        abandoned: bool,
    ) -> Option<Counted> {
        let slot = &self.transitions[transition.0 as usize];
        slot.needs_thread().then(|| {
            let call = Call {
                per_thread: slot.share(),
                firing,
                transition: TransitionId::of(self.family(), transition.0 as usize),
                name: slot.name.clone(),
                net: self.display_name(),
                stands: self.clock.stands(),
                abandoned,
                cancel_asked: false,
            };
            Counted::new(&self.clock.shared(), call)
        })
    }

    /// Notes where each net inside this one, at any depth, that has a call on
    /// a thread stands in the walk down the tree now, this one standing where
    /// it did, on the net and on the calls it counts: a landing here may have
    /// moved it. A token out with a firing stands where it was taken from.
    pub(crate) fn restand(&self) {
        let own = self.clock.stands();
        self.each_at_work(&mut |inside, summary| {
            if summary.on_threads.is_empty() || !inside.at_rest {
                return;
            }
            let step = match inside.step {
                PathStep::Subnet { place } => {
                    let name = &self.places[place.0 as usize].meta.shared_name;
                    Some(Stand::subnet(place, name))
                }
                PathStep::Token { place, token, net } => {
                    slot_of(&self.places, place).and_then(|slot| {
                        let at = slot.position(token)?;
                        let nets = (slot.meta.nested?.nets)(&*slot.tokens[at].1);
                        let which = nets.iter().position(|(_, net)| net.id == inside.net.id)?;
                        let arrival = slot.tokens.arrival_at(at);
                        let place = (place, &slot.meta.shared_name);
                        Some(Stand::token(place, (token, arrival), (which, &net)))
                    })
                }
            };
            let Some(step) = step else {
                return;
            };
            inside.net.clock.stands_in(&own, step);
            let flights = inside.net.transitions.iter().flat_map(|slot| &slot.flights);
            for counted in flights.filter_map(|flight| flight.counted.as_ref()) {
                counted.stand(&inside.net.clock.stands());
            }
            inside.net.restand();
        });
    }

    /// What a launching call here that states the thread limit `limit` is
    /// judged by: the tree's threads in use and refusal, read afresh at
    /// each question.
    pub(crate) fn thread_limit(&self, limit: NonZeroUsize) -> ThreadLimit {
        ThreadLimit::of(limit, self.clock.shared())
    }

    /// The thread limit a call that states none is judged against: the
    /// tree's limit in force ([`threads`](Net::threads)).
    pub(crate) fn limit_in_force(&self) -> NonZeroUsize {
        self.threads()
    }

    /// What of the thread limit is in use: how many calls of transition
    /// functions on threads in this net's tree, the outermost net and every
    /// net inside it, at each `per_thread`, in increasing order of it, none
    /// at 0. Every net of the tree reads the same count, lent by a scope or
    /// reached to read alone ([`nested`](Net::nested),
    /// [`subnet`](Net::subnet)). A call counts from the launch of its try
    /// until the net records how the try ended: its firing landed or
    /// failed, or the try failed and the firing waits for its next. A
    /// function the engine abandoned counts until the net tells its return
    /// ([`Event::FunctionReturned`](crate::Event::FunctionReturned)). So it
    /// changes only at a call on a net, never as a function returns: one
    /// that has returned holds its share until a call that lands reaches
    /// its net, a call of that net or of a net around it, and an abandoned
    /// one until such a call tells its return ([`abandoned`](Net::abandoned)).
    /// A net taken out of the tree with its token takes the calls it and the
    /// nets inside it count into a tree of its own, one put in brings its
    /// own, and one dropped with its token takes its own out. An inline or
    /// async transition function uses none.
    pub fn threads_in_use(&self) -> BTreeMap<NonZeroU32, u64> {
        self.clock.shared().in_use()
    }

    /// Whether `transition` is waiting for a thread: firable, able to
    /// launch as far as its tokens go, and its transition function would
    /// take the tree past its thread limit, [`threads`](Net::threads), with
    /// what is [in use](Net::threads_in_use). A named [`fire`](Net::fire) of
    /// it is refused [`NetError::WaitingForThread`], and a `step` passes
    /// over it. Of the other transitions it asks only those whose priority
    /// could be above its own, as
    /// [`transition_status`](Net::transition_status) does.
    pub fn is_waiting_for_thread(&self, transition: TransitionId) -> bool {
        let _work = self.begin_need();
        let thread_limit = self.thread_limit(self.limit_in_force());
        self.waits_for_thread(transition, &thread_limit)
    }

    /// Has the net call `wake`, on the transition function's thread, each
    /// time the function of a firing it launched returns on a thread of its
    /// own: a firing of this net, or one it launched in a net inside it, a
    /// function the engine abandoned among them. So does a firing that a
    /// call launches on a net inside, lent by
    /// [`nested_scope`](Net::nested_scope) or
    /// [`subnet_scope`](Net::subnet_scope) at any depth, that has no wake of
    /// its own: the wake is the tree's. It is called once the function's
    /// result is with the net, so a [`catch_up`](Net::catch_up) that
    /// follows finds it. An inline function, which lands within the call
    /// that launched it, calls nothing.
    ///
    /// For a program that waits on other things as well, requests from
    /// outside say, and must wake when a function returns, with no poll:
    /// the function only tells, and nothing lands outside the program's own
    /// calls (`catch_up`, `wait`, `fire`, `step`, a run). It must be quick
    /// and must not call the net: it runs on the function's thread, while
    /// the program may be inside a call of the net. Sending on a channel
    /// the program listens to is the usual use.
    ///
    /// One function per net: a later call replaces it, for the transition
    /// functions in flight too, and
    /// [`clear_wake_on_return`](Net::clear_wake_on_return) takes it off. In
    /// memory only: a net rebuilt, restored or duplicated has none, and a
    /// net with none pays one check per function.
    ///
    /// ```
    /// use std::sync::mpsc;
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # let out = b.place::<u32>("Out");
    /// # b.seed(inbox, [21]);
    /// let double = b
    ///     .transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,))
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let (returned, heard) = mpsc::channel();
    /// net.wake_on_return(move || {
    ///     let _ = returned.send(());
    /// });
    /// let firing = net.fire(double)?.expect("named");
    /// heard.recv()?; // woken by the return itself
    /// assert_eq!(net.catch_up()?, [firing]);
    /// assert_eq!(net.count(out.id()), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn wake_on_return(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Some(std::sync::Arc::new(wake));
        self.spread_wake();
    }

    /// Takes off what [`wake_on_return`](Net::wake_on_return) gave: no
    /// transition function's return calls anything from now on, those in
    /// flight included.
    pub fn clear_wake_on_return(&mut self) {
        self.wake = None;
        self.spread_wake();
    }

    /// What a transition function launched here calls when it returns:
    /// this net's own wake ([`wake_on_return`](Net::wake_on_return)), else,
    /// while a scope lends this net, the wake of its tree.
    pub(crate) fn wake_in_force(&self) -> Option<Wake> {
        self.wake
            .clone()
            .or_else(|| self.wake_lent.as_ref().and_then(std::sync::Weak::upgrade))
    }

    /// Gives this net's wake to every transition function it has in flight
    /// or abandoned, and those of the nets inside it, at any depth.
    pub(crate) fn spread_wake(&self) {
        let wake = self.wake.clone();
        self.each_watch(&mut |watch| watch.set_wake(wake.clone()));
    }

    /// Calls `visit` with the watch of every transition function in flight
    /// or abandoned in this net and in the nets inside it, at any depth,
    /// and of every function abandoned elsewhere that keeps it from
    /// launching.
    fn each_watch(&self, visit: &mut dyn FnMut(&super::FunctionWatch)) {
        for slot in &self.transitions {
            for flight in &slot.flights {
                visit(&flight.watch);
            }
        }
        for each in &self.abandoned {
            visit(&each.watch);
        }
        for other in &self.elsewhere {
            visit(&other.watch);
        }
        self.each_net_within(&mut |_, inner| inner.each_watch(visit));
    }

    // ----- what every launching call does first ---------------------------

    /// What every launching call does first: lands what has returned,
    /// fails what is out of time or dropped and tells every return, here
    /// and in every net inside ([`land_down`](Net::land_down)), makes
    /// `threads`, where it states a number, the tree's thread limit in
    /// force, and hands back what it is judged by, the limit in force and
    /// the tree's threads in use ([`thread_limit`](Net::thread_limit)). Then
    /// it launches the tries due, each added to `launched`.
    ///
    /// # Errors
    ///
    /// As [`launch_tries_down`](Net::launch_tries_down)'s.
    pub(crate) fn begin_launching(
        &mut self,
        threads: Option<NonZeroUsize>,
        launched: &mut Vec<Firing>,
    ) -> Result<ThreadLimit, NetError> {
        self.land_down();
        self.launch_due_first(threads, launched, Looks::Once)
            .map(|(thread_limit, _)| thread_limit)
    }

    /// The rest of [`begin_launching`](Net::begin_launching), once it has
    /// landed: the thread limit stated and the tries due in the tree
    /// launched, before anything new is chosen, with those of their firings
    /// that ended; `looks` as in
    /// [`launch_tries_down`](Net::launch_tries_down).
    fn launch_due_first(
        &mut self,
        threads: Option<NonZeroUsize>,
        launched: &mut Vec<Firing>,
        looks: Looks,
    ) -> Result<(ThreadLimit, Vec<Firing>), NetError> {
        if let Some(threads) = threads {
            self.state_threads(threads);
        }
        let thread_limit = self.thread_limit(self.threads());
        let wake = self.wake_in_force();
        self.launch_tries_down((thread_limit, looks), wake.as_ref(), launched)
    }

    /// A named fire, the net caught up: launched with its transition
    /// function started, an inline one landed, or refused with the first
    /// reason that applies. One the caller would `wait` for, of an async
    /// function whose executor runs on the calling thread, is refused last
    /// of all, before it launches. The firing, launched or reserved, is
    /// added to `launched` before an observer's panic goes on.
    pub(crate) fn fire_named(
        &mut self,
        transition: TransitionId,
        thread_limit: &ThreadLimit,
        wait: bool,
        launched: &mut Vec<Firing>,
    ) -> Result<Firing, NetError> {
        let priority = self.may_fire(transition)?;
        if wait
            && !self.transitions[transition.0 as usize].waits_for_launch
            && self.waits_on_calling_thread(transition)
        {
            return Err(NetError::WaitWouldBlock(
                self.wait_would_block(transition, None),
            ));
        }
        if self.transitions[transition.0 as usize].waits_for_launch {
            // Reserved: no thread is taken, and its transition function
            // waits.
            let (firing, told) = self.keeping_panics(|net| net.reserve_now(transition, priority));
            launched.push(firing.clone());
            resume(told);
            return Ok(firing);
        }
        let seat = self
            .seat_within(transition, thread_limit)
            .map_err(NoSeat::refusal)?;
        // An observer that panics at the launch does so once the firing is
        // in flight, and an inline one has landed.
        let (firing, told) = self.keeping_panics(|net| {
            let firing = net.launch_started(transition, seat, priority);
            if net.lands_at_launch(transition, firing.id) {
                net.land_alone(firing.id);
            }
            firing
        });
        launched.push(firing.clone());
        resume(told);
        self.try_own_again(&firing, launched)?;
        Ok(firing)
    }

    /// Whether `transition` may launch now, named, but for a thread: the
    /// priority its firing keeps, or the first refusal that applies. Unknown;
    /// an abandoned function not yet returned; held still; then not
    /// enabled, outranked, or waiting for a free token.
    pub(crate) fn may_fire(&self, transition: TransitionId) -> Result<f64, NetError> {
        if !self.knows(transition) {
            return Err(NetError::UnknownTransition { transition });
        }
        self.refuse_while_abandoned()?;
        self.refuse_while_held()?;
        self.may_launch(transition)
    }

    /// Refuses a launch while a net around holds this one still, lent by a
    /// scope: naming the transition that waits for its token, and its net.
    pub(crate) fn refuse_while_held(&self) -> Result<(), NetHeld> {
        let lent = self.held_still.as_ref().and_then(std::sync::Weak::upgrade);
        match lent.as_deref().and_then(|lent| lent.of(self.id)) {
            Some(held) => Err(held.clone()),
            None => Ok(()),
        }
    }

    /// Whether this net's transitions hold the net `member` still, a net
    /// inside it at any depth.
    pub(crate) fn holds_member(&self, member: NetId) -> bool {
        self.holds.iter().any(|&(_, held)| held == member)
    }

    /// Whether the net `member`, one level inside this one by `step`, is
    /// held still, it and the nets inside it launching nothing new, a try
    /// due included: a subnet a firing of this net holds at one of its
    /// ports ([`subnet_held_by`](Net::subnet_held_by)), or a net held for a
    /// firable transition that waits for its token, of this net or of a net
    /// around it, whose holds are `above`.
    pub(crate) fn holds_still(&self, step: &PathStep, member: NetId, above: &[NetId]) -> bool {
        let at_port = match step {
            PathStep::Subnet { place } => self.subnet_held_by(*place).is_some(),
            _ => false,
        };
        at_port || self.holds_member(member) || above.contains(&member)
    }

    /// The nets inside this one that a net around it holds still, lent by
    /// a scope: what a walk of the nets inside passes over, beside those
    /// this net's own transitions hold.
    pub(crate) fn held_from_around(&self) -> Vec<NetId> {
        let lent = self.held_still.as_ref().and_then(std::sync::Weak::upgrade);
        lent.iter()
            .flat_map(|lent| lent.each.iter().map(|(held, _)| *held))
            .collect()
    }

    /// Where the transition function of a firing of `transition` runs,
    /// judged against `thread_limit`: here for an inline transition; in a task
    /// of the tree's executor for an async function, which takes no thread;
    /// else on a thread of its own, started now, when its share fits. The
    /// call is counted as its firing launches.
    pub(crate) fn seat_within(
        &self,
        transition: TransitionId,
        thread_limit: &ThreadLimit,
    ) -> Result<Seat, NoSeat> {
        let slot = &self.transitions[transition.0 as usize];
        if slot.inline {
            return Ok(Seat::Inline);
        }
        if slot.function.is_async() {
            return self.task_seat(transition).map_err(NoSeat::NoSpawner);
        }
        let waiting = |thread_limit: &ThreadLimit| WaitingForThread {
            transition,
            name: slot.name.clone(),
            limit: thread_limit.limit(),
            in_use: thread_limit.in_use(),
            refused: thread_limit.is_refused(),
        };
        if !thread_limit.fits(slot.share()) {
            return Err(NoSeat::Waiting(waiting(thread_limit)));
        }
        match self.seat_for(transition) {
            Ok(seat) => Ok(seat),
            Err(_) if thread_limit.is_busy() => {
                thread_limit.refuse();
                Err(NoSeat::Waiting(waiting(thread_limit)))
            }
            Err(Unseated::Thread(refused)) => Err(NoSeat::Unavailable(refused)),
            Err(Unseated::Spawner(refused)) => Err(NoSeat::NoSpawner(refused)),
        }
    }

    /// Whether `transition` waits for a thread against `thread_limit`: firable,
    /// able to launch as far as its tokens go, its transition function
    /// needs a thread and its share does not fit, or the system refused a
    /// thread.
    pub(crate) fn waits_for_thread(
        &self,
        transition: TransitionId,
        thread_limit: &ThreadLimit,
    ) -> bool {
        let index = transition.0 as usize;
        let Some(slot) = self.transitions.get(index) else {
            return false;
        };
        if !slot.needs_thread() || slot.waits_for_launch || thread_limit.fits(slot.share()) {
            return false;
        }
        if self.uniform_priority().is_some() {
            return self.kept_can_launch(index);
        }
        self.may_launch_now(index).unwrap_or(false)
    }

    /// The calls on threads found afresh in this net and every net inside
    /// it at any depth, by `per_thread`: each try in flight on a thread and
    /// each function abandoned on a thread not yet told returned. What the
    /// tree's count ([`threads_in_use`](Net::threads_in_use)) is checked
    /// against on the outermost net.
    pub(crate) fn in_use_deep(&self) -> BTreeMap<NonZeroU32, u64> {
        let mut in_use = BTreeMap::new();
        for (share, _) in &self.summary().on_threads {
            *in_use.entry(*share).or_default() += 1;
        }
        in_use
    }

    // ----- one maximal step, written once ---------------------------------

    /// One maximal step of this net's own transitions, each firing seated
    /// and handed on by `seats`: what [`step`](Net::step) launches, and a
    /// run's sweep of this net.
    ///
    /// The transitions that may launch in it are those firable when it
    /// starts, which share one priority, the step's level, and a launch
    /// never lets another in. Each launch is the net's own choice among
    /// those of them that can launch now at the step's level
    /// ([`step_offer`](Net::step_offer)), whose transition function `seats`
    /// can start, that this step has not found unable to launch, in
    /// declaration order, made afresh after each launch, a designer's
    /// function asked again only of what has changed, until none is offered
    /// or `seats` cuts it short. A selector that declines is a choice that cannot be made.
    ///
    /// The step works out what the net holds still
    /// ([`update_holds`](Net::update_holds)) as it makes its first offer, and
    /// again as it ends, after its last launch, a limit on launches or a
    /// run's instant ending it among them. One that ends in a failure, of a
    /// designer's function asked at that end among them, keeps the holds of
    /// its first offer, and one that makes no offer those it found.
    ///
    /// # Errors
    ///
    /// [`StepError::SelectionFailed`](crate::StepError::SelectionFailed)
    /// for a choice that cannot be made, or a priority or a timing that fails
    /// as the step ends, and
    /// [`StepError::ThreadUnavailable`](crate::error::StepError::ThreadUnavailable)
    /// when the system refuses a thread with no transition function in
    /// flight on one, unless it ends there as one a limit ends does
    /// ([`ends_where_refused`](Seats::ends_where_refused)); the firings
    /// launched before either are handed on all the same. A refusal of
    /// `seats` before the first choice
    /// ([`before_choices`](Seats::before_choices)) ends it with nothing
    /// launched.
    pub(crate) fn maximal_step(
        &mut self,
        seats: &mut dyn Seats,
    ) -> Result<(), crate::error::StepError> {
        let stepping = self.step_members()?;
        seats.before_choices(self, stepping.as_ref().map_or(&[], |(members, _)| members))?;
        let Some((members, level)) = stepping else {
            self.update_holds(&|net: &Net, transition| {
                net.needs_no_seat(transition) || seats.can_start(net, transition)
            });
            return Ok(());
        };
        // The transitions that have had their turn in this step, by
        // declaration index: found no longer enabled when launched, or timed
        // and launched or reserved once, in this step or earlier in the
        // run's round. An untimed one that launched is offered again while
        // it can launch, up to its auto-concurrency. A timed one is not:
        // chosen, its start is set again, and a timing that answers its own
        // start, such as a delay of 0, is due again at once.
        let mut had_turn: Vec<bool> = (0..self.transitions.len())
            .map(|index| seats.timed_launched_earlier(self, TransitionId::of(self.family(), index)))
            .collect();
        // Those that held at the first offer and were offered after it, and
        // whether the end has holds to look at; `None` before that offer.
        let mut since: Option<(Vec<TransitionId>, bool)> = None;
        // Whether it has launched or reserved something, without which its end
        // finds what its first offer did.
        let mut launched = false;
        loop {
            match seats.more() {
                More::Goes => {}
                More::Ends if since.is_some() => break,
                More::Ends | More::Fails => return Ok(()),
            }
            // A transition whose function cannot start now, for
            // want of a thread, is not offered: it waits, firable still.
            let offered: Vec<TransitionId> = self
                .step_offer(&members, level)?
                .into_iter()
                .filter(|transition| {
                    !had_turn[transition.0 as usize]
                        && (self.needs_no_seat(*transition) || seats.can_start(self, *transition))
                })
                .collect();
            match &mut since {
                None => {
                    let looks = self.update_holds(&|net: &Net, transition| {
                        net.needs_no_seat(transition) || seats.can_start(net, transition)
                    });
                    since = Some((Vec::new(), looks));
                }
                Some((since, _)) => {
                    since.extend(offered.iter().filter(|&&each| self.holds_for(each)));
                }
            }
            let Some(chosen) = self.select_among(&offered)? else {
                break;
            };
            if !seats.may_launch(self, chosen) {
                return Ok(());
            }
            if self.transitions[chosen.0 as usize].waits_for_launch {
                // Reserved, with no seat; an observer that panics at the
                // reservation does so once the firing is handed on.
                let (outcome, told) = self.keeping_panics(|net| net.reserve_on(chosen, level));
                match outcome {
                    Ok(firing) => {
                        launched = true;
                        self.count_choice(chosen);
                        had_turn[chosen.0 as usize] |= self.kept.is_timed(chosen.0 as usize);
                        seats.reserved(self, firing);
                    }
                    Err(
                        NetError::NotEnabled { .. }
                        | NetError::TokensBeingRead { .. }
                        | NetError::CarrierBusy { .. },
                    ) => had_turn[chosen.0 as usize] = true,
                    Err(misuse) => unreachable!("a step reserves only what it chose: {misuse}"),
                }
                resume(told);
                continue;
            }
            // Where its transition function will run, before anything
            // moves. A thread the system refuses while a function is in
            // flight is a wait, as if the limit were reached: what needs a
            // thread is no longer offered.
            let seat = match seats.seat(self, chosen) {
                Ok(Some(seat)) => seat,
                Ok(None) => continue,
                Err(Unseated::Thread(_)) if seats.ends_where_refused() => break,
                Err(refused) => return Err(refused.into()),
            };
            // An observer that panics at the launch does so once the firing
            // is handed on.
            let (outcome, told) = self.keeping_panics(|net| net.launch_on(chosen, seat, level));
            let launch = match outcome {
                Ok(launch) => launch,
                // A guard that answered otherwise when it was asked again.
                Err(
                    NetError::NotEnabled { .. }
                    | NetError::TokensBeingRead { .. }
                    | NetError::CarrierBusy { .. },
                ) => {
                    had_turn[chosen.0 as usize] = true;
                    continue;
                }
                Err(misuse) => unreachable!("a step launches only what it chose: {misuse}"),
            };
            launched = true;
            self.count_choice(chosen);
            had_turn[chosen.0 as usize] |= self.kept.is_timed(chosen.0 as usize);
            launch.wake_if_none(seats.wake());
            let firing = self.start(launch);
            seats.launched(self, firing);
            resume(told);
        }
        let (since, looks) = since.unwrap_or_default();
        self.update_holds_at_end(launched && looks, &since, &|net: &Net, transition| {
            net.needs_no_seat(transition) || seats.can_start(net, transition)
        })?;
        Ok(())
    }

    /// Whether a firing of `transition` needs no seat when it is chosen: it
    /// waits for its launch, which takes the seat.
    pub(crate) fn needs_no_seat(&self, transition: TransitionId) -> bool {
        self.transitions[transition.0 as usize].waits_for_launch
    }

    /// Works out what this net holds still, at a choice of its own
    /// (`nets-inside-nets.md` 21): the nets of the tokens a firable
    /// transition waits for while their nets have a firing in flight, and of
    /// every token a filter over all of its reset arcs would be handed
    /// ([`holding_nets`](Net::holding_nets)), and those a transition held
    /// before and holds on while it still waits, for a thread, its tokens
    /// free, or for one of those tokens that a launched firing reads or an
    /// abandoned function keeps. One offered holds nothing, and neither does
    /// one no longer firable or one that waits only for firings reserved or
    /// between tries.
    ///
    /// Called once the first offer of a step, or of a fire with no transition
    /// named, is known, and again as it ends
    /// ([`update_holds_at_end`](Net::update_holds_at_end)). Between the two
    /// nothing changes the holds, so that a failure leaves those of the first
    /// offer.
    /// Whether the end has anything to look at: not where this net could hold
    /// none, or held none with nothing in flight in a net inside it, which no
    /// launch of its own changes.
    pub(crate) fn update_holds(&mut self, can_start: &dyn Fn(&Net, TransitionId) -> bool) -> bool {
        match self.holds_now(can_start) {
            Ok(Some(holds)) => self.holds = holds,
            Ok(None) => return false,
            Err(_) => {}
        }
        true
    }

    /// [`update_holds`](Net::update_holds) as a step, or a fire with no
    /// transition named, ends after its last launch, where a failure has not
    /// ended it: `looks` what that said at the first offer, `since` the
    /// transitions that held then and were offered after it, chosen or not.
    ///
    /// A designer's function that fails here fails the step or the fire,
    /// though all that could launch has, and the holds stay as they are.
    ///
    /// # Errors
    ///
    /// As [`holding_nets`](Net::holding_nets)'.
    pub(crate) fn update_holds_at_end(
        &mut self,
        looks: bool,
        since: &[TransitionId],
        can_start: &dyn Fn(&Net, TransitionId) -> bool,
    ) -> Result<(), crate::SelectionFailed> {
        let held = |transition| !since.contains(&transition) && self.holds_for(transition);
        let can_start = |transition| can_start(self, transition);
        if !looks {
            if self.kept.check {
                self.check_holding(&self.holds, &held, &can_start);
            }
            return Ok(());
        }
        self.holds = self.holding_nets(held, can_start)?;
        Ok(())
    }

    /// What [`update_holds`](Net::update_holds) would set now; `None`, and
    /// nothing asked, for a net that holds none. That is one where no arc
    /// takes or reads at a place that holds nets, as its build says
    /// ([`waits_for_nets`](Net::waits_for_nets)), and one that held none before
    /// with nothing in flight in a net inside it, as it keeps.
    ///
    /// # Errors
    ///
    /// As [`holding_nets`](Net::holding_nets)'.
    pub(crate) fn holds_now(
        &self,
        can_start: &dyn Fn(&Net, TransitionId) -> bool,
    ) -> Result<Option<Vec<(TransitionId, NetId)>>, crate::SelectionFailed> {
        if self.waits_for_nets.is_empty() {
            return Ok(None);
        }
        let held = |transition| self.holds_for(transition);
        let can_start = |transition| can_start(self, transition);
        if self.holds.is_empty() && !self.summary().in_flight_within {
            if self.kept.check {
                self.check_holding(&[], &held, &can_start);
            }
            return Ok(None);
        }
        self.holding_nets(held, can_start).map(Some)
    }

    /// Whether this net holds a net still for `transition`.
    fn holds_for(&self, transition: TransitionId) -> bool {
        self.holds.iter().any(|&(by, _)| by == transition)
    }

    /// The firing of this net with this id in flight, its transition
    /// function started by the net: its handle, to hand on.
    pub(crate) fn firing_in_flight(&self, firing: FiringId) -> Option<Firing> {
        self.transitions
            .iter()
            .enumerate()
            .find_map(|(index, slot)| {
                slot.flight(firing).map(|flight| {
                    Firing::own(
                        (self.id, self.family()),
                        firing,
                        TransitionId::of(self.family(), index),
                        std::sync::Arc::clone(&flight.end),
                    )
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, mpsc};
    use std::time::{Duration, SystemTime};

    use crate::{Clock, Lent, ManualTime, Net, NetBuilder, ReadArc, Stepping, TakeArc, Timing};

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    /// A net whose `Charge`, declined once, is tried again 5 seconds on, its
    /// deadline 7 seconds on.
    fn till() -> Net {
        let mut b = NetBuilder::new();
        b.exposed();
        let orders = b.place::<u32>("Orders");
        b.seed(orders, [1]);
        b.transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (),
            |_: Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(secs(5)))
        .net_time_deadline(Timing::after(secs(7)));
        b.build().unwrap()
    }

    /// The shortest time a run that waits for a firing of its own sleeps for
    /// the nets inside `net`: `None` for good.
    fn sleeps(net: &Net) -> Option<Duration> {
        let (tell, _heard) = mpsc::channel();
        let mut earliest: Option<Duration> = None;
        let returned = net.arm_flights_within(&tell, net.now(), &mut |left| {
            earliest = Some(earliest.map_or(left, |earliest| earliest.min(left)));
        });
        assert!(!returned, "nothing has returned");
        earliest
    }

    /// The next try of a firing inside, at any depth, in a passive place too,
    /// wakes such a run, and then its deadline; but neither in a net a firing
    /// reads, where nothing launches or fails, so that the run does not go
    /// round for it.
    #[test]
    fn a_run_that_waits_for_its_own_firing_wakes_for_what_is_due_inside() {
        let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
        let mut middle = NetBuilder::new();
        middle.exposed();
        middle.subnet_place("Till", till());
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::real().source(hand.clone()));
        let bay = b.place_nested::<Net>("Bay");
        b.stepping(bay, Stepping::Passive);
        b.seed(bay, [middle.build().unwrap()]);
        let look = b
            .transition("Look", (ReadArc::new(bay).named("net"),), (), |_: &Net| {})
            .waits_for_launch()
            .id();
        let mut net = b.build().unwrap();
        assert_eq!(sleeps(&net), None);
        let token = net.tokens(bay.id()).next().unwrap().0;
        net.nested_scope(bay.id(), token, |nets| {
            let middle = &mut *nets[0].1;
            let seat = middle.place_named("Till").unwrap();
            middle.subnet_scope(seat, |till| till.fire(None).unwrap())
        })
        .unwrap()
        .unwrap()
        .expect("Charge");
        assert_eq!(sleeps(&net), Some(secs(5)), "the next try");
        net.fire(look).unwrap().expect("named");
        assert_eq!(sleeps(&net), None, "Look holds the net");
        net.cancel(crate::Reservation::Oldest(look)).unwrap();
        hand.move_on(secs(6));
        assert_eq!(sleeps(&net), Some(secs(1)), "the deadline");
    }

    /// A wait for a try due that needs a thread, where work in a net another
    /// firing has with its token has one: that work gives its thread back only
    /// once the token is let go, so the wait sleeps until then, whether the
    /// function of that work has returned or is past its limit, and does not
    /// go round without sleeping.
    #[test]
    fn a_wait_for_the_thread_of_work_in_a_net_a_firing_has_sleeps() {
        const PATIENCE: Duration = Duration::from_secs(20);
        for returns in [true, false] {
            let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
            let gate = || {
                let (go, wait) = mpsc::channel::<()>();
                let wait = Mutex::new(wait);
                (go, move || {
                    let _ = wait.lock().unwrap().recv_timeout(PATIENCE);
                })
            };
            let ((loads, load_waits), (moves, move_waits)) = (gate(), gate());
            let mut b = NetBuilder::new();
            let ask = b.place::<u32>("Ask");
            b.seed(ask, [1]);
            let inputs = (TakeArc::new(ask).named("x"),);
            let load = b
                .transition("Load", inputs, (), move |_: Lent<u32>| load_waits())
                .real_time_limit(secs(5))
                .switched_off_when_failed(true)
                .id();
            let player = b.build().unwrap();
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::real().source(hand.clone()));
            let waiting = b.place_nested::<Net>("Waiting");
            let lobby = b.place_nested::<Net>("Lobby");
            b.stepping(waiting, Stepping::Passive);
            b.seed(waiting, [player]);
            let assign = b
                .transition(
                    "Assign",
                    (TakeArc::new(waiting).named("x"),),
                    (lobby.named("q").passing_on("x"),),
                    move |x: Lent<Net>| {
                        move_waits();
                        (x.pass_on(),)
                    },
                )
                .real_time_limit(secs(1000))
                .id();
            let jobs = b.place::<u32>("Jobs");
            b.seed(jobs, [1]);
            let mut declines = true;
            let declines = Mutex::new(move || std::mem::take(&mut declines));
            let inputs = (TakeArc::new(jobs).named("x"),);
            let job = b
                .transition("Job", inputs, (), move |_: Lent<u32>| {
                    match (declines.lock().unwrap())() {
                        true => Err(std::io::Error::other("declined")),
                        false => Ok(()),
                    }
                })
                .tries(2)
                .wait_between_tries(Timing::after(secs(1)))
                .id();
            let mut net = b.build().unwrap();
            net.set_thread_limit(2.try_into().unwrap());
            let returned = |firing: &crate::Firing| {
                let (tell, heard) = mpsc::channel();
                if !firing.end.arm(&tell) {
                    heard.recv_timeout(PATIENCE).expect("its return");
                }
            };
            let job = net.fire(job).unwrap().expect("named");
            returned(&job);
            net.catch_up().unwrap();
            assert!(job.is_between_tries());
            let token = net.tokens(waiting.id()).next().unwrap().0;
            let loading = net
                .nested_scope(waiting.id(), token, |nets| nets[0].1.fire(load))
                .unwrap()
                .unwrap()
                .expect("named");
            net.fire(assign).unwrap().expect("named");
            if returns {
                loads.send(()).unwrap();
                returned(&loading);
                hand.move_on(secs(1));
            } else {
                hand.move_on(secs(6));
            }
            let waits = hand.hear_waits();
            let waited = job.clone();
            let wait = std::thread::spawn(move || {
                let ended = net.wait(&[waited]).map(|_| ());
                (net, ended)
            });
            let slept = waits.recv_timeout(PATIENCE);
            // Whatever it did, it goes on once the move is over.
            moves.send(()).unwrap();
            let _ = loads.send(());
            let (_net, ended) = wait.join().unwrap();
            ended.unwrap();
            let slept = slept.expect("it sleeps while the move goes on");
            let past = if returns { 1 } else { 6 };
            assert_eq!(slept, Some(secs(1000 - past)), "until Assign's limit");
            assert!(job.outcome().is_some_and(crate::Outcome::landed));
        }
    }
}
