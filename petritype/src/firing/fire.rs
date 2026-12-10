//! The calls a program launches with and waits on (since 2026-12-07):
//! [`fire`](Net::fire), [`step`](Net::step), [`wait`](Net::wait) and
//! [`catch_up`](Net::catch_up), and what each launching call is judged
//! against: the capacity in threads and the hold.

use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::mpsc;

use crate::capacity::Capacity;
use crate::clock::Instant;
use crate::error::{NetError, NetHeld, ThreadUnavailable, WaitingForThread};
use crate::ids::{FiringId, NetId, TransitionId};
use crate::net::Net;
use crate::observe::resume;

use super::{Firing, Launch, Outcome, Seat, Wake};

/// Why a body has no seat for now.
pub(crate) enum NoSeat {
    /// The capacity is reached, or the system refused a thread while a
    /// body was in flight on one: a wait.
    Waiting(WaitingForThread),
    /// The system refused a thread with none in flight: an error.
    Unavailable(ThreadUnavailable),
}

/// Where the firings of a maximal step get their seats and go: a `step`'s
/// threads of their own, or a run's crew.
pub(crate) trait Seats {
    /// Whether a body of `transition` of `net` can start now as far as the
    /// capacity goes: an inline one always.
    fn can_start(&self, net: &Net, transition: TransitionId) -> bool;
    /// Where the body of a firing of `transition` of `net` runs, a
    /// transition [`can_start`](Seats::can_start) says can: `Ok(None)` when
    /// the system refused a thread while a body was in flight, which is a
    /// wait from now on.
    ///
    /// # Errors
    ///
    /// [`ThreadUnavailable`] when the system refused one with none in
    /// flight.
    fn seat(
        &mut self,
        net: &Net,
        transition: TransitionId,
    ) -> Result<Option<Seat>, ThreadUnavailable>;
    /// Asked before each choice: false ends the step there, cut short,
    /// with no hold set.
    fn more(&mut self) -> bool {
        true
    }
    /// Asked of the choice before it launches: false ends the step there,
    /// cut short, the choice not launched and not counted, with no hold
    /// set.
    fn may_launch(&mut self, _net: &Net, _chosen: TransitionId) -> bool {
        true
    }
    /// The firing `net` launched, its body started.
    fn launched(&mut self, net: &Net, firing: Firing);
    /// What a body launched in a net inside calls when it returns: that of
    /// the net the run or step was asked of.
    fn wake(&self) -> Option<&Wake> {
        None
    }
}

/// A `step`'s seats: each body on a thread of its own, within the
/// capacity, and every firing kept in launch order.
struct OwnSeats {
    capacity: Capacity,
    launched: Vec<Firing>,
}

impl Seats for OwnSeats {
    fn can_start(&self, net: &Net, transition: TransitionId) -> bool {
        let slot = &net.transitions[transition.0 as usize];
        slot.inline || self.capacity.fits(slot.share())
    }

    fn seat(
        &mut self,
        net: &Net,
        transition: TransitionId,
    ) -> Result<Option<Seat>, ThreadUnavailable> {
        match net.seat_within(transition, &mut self.capacity) {
            Ok(seat) => Ok(Some(seat)),
            Err(NoSeat::Waiting(_)) => Ok(None),
            Err(NoSeat::Unavailable(refused)) => Err(refused),
        }
    }

    fn launched(&mut self, _net: &Net, firing: Firing) {
        self.launched.push(firing);
    }
}

impl Net {
    /// Launches one firing now and returns at once with it (since
    /// 2026-12-07; until then `fire` ran the body and landed it, and
    /// `step` fired the net's choice so): the transition named, or, given
    /// `None`, the net's own choice.
    ///
    /// **Named**, the transition launches now or the call is refused with
    /// the reason, the first of these that applies, and nothing else
    /// changes (what has returned lands all the same, below):
    /// [`NetError::UnknownTransition`]; [`NetError::FunctionStillRunning`],
    /// while a function the engine abandoned still runs; [`NetError::NetHeld`],
    /// while a net around holds this one still; [`NetError::NotEnabled`],
    /// with why; [`NetError::Outranked`], by a transition of higher
    /// [priority](crate::priority); [`NetError::TokensBeingRead`] or
    /// [`NetError::CarrierBusy`], while it waits for a free token; and
    /// [`NetError::WaitingForThread`], while its body would take the net
    /// past its capacity in threads ([`Launch`]). The caller may ask again.
    ///
    /// **Unnamed**, it fires one transition chosen as the stepping rules
    /// take turns across this net and the nets inside it
    /// ([`Stepping`](crate::Stepping)): this net's own choice is its
    /// [selector](crate::NetBuilder::selector)'s, or its [`TieBreak`](crate::TieBreak)'s,
    /// among the firable transitions that can launch now and whose body
    /// fits the capacity, and it moves the round robin's cursor. A
    /// transition whose body does not fit is firable all the same, holds
    /// lower ones back and is not offered. Where the turn falls to a net
    /// inside, that firing is launched, run and landed within the call, and
    /// the [`Firing`] says where by its [`path`](Firing::path). `Ok(None)`
    /// when nothing could fire, which is not an error. It is refused only
    /// for what stops the whole net, a function still running or a hold,
    /// and for a choice that cannot be made ([`NetError::SelectionFailed`]).
    ///
    /// Either way, before anything else it lands every firing of this net
    /// whose body has returned, and fails every one whose time is up. The
    /// body of the firing it launches runs on a thread of its own, unless
    /// its transition is [inline](crate::TransitionBuilder::inline), when it
    /// runs within the launch and lands before this returns. Otherwise its
    /// result waits with the net once the body has returned, for
    /// [`wait`](Net::wait), [`catch_up`](Net::catch_up), the next `fire` or
    /// [`step`](Net::step), or a run, to land. Where the system refuses a
    /// thread while a body of the net is in flight on one, the capacity is
    /// reached; with none in flight it is [`NetError::ThreadUnavailable`].
    ///
    /// ```
    /// # use petritype::{Event, Lent, NetBuilder, Outcome, TakeArc};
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
    /// assert!(matches!(&outcomes[..], [Outcome::Landed { .. }]));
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
    /// A body that fails is not an error of the call: it is its firing's
    /// [`Outcome`].
    ///
    /// # Panics
    ///
    /// Not for a panicking body, which fails its firing. A panic of the
    /// net's own code, a filter, a guard, a priority or the selector while
    /// the choice is made, or what the launch runs (a token's or a
    /// parameter's `Clone`, [`Nested::nets_mut`](crate::Nested::nets_mut)),
    /// goes on to the caller, and a panic before the firing takes its
    /// tokens moves nothing. A panic of an observer attached to stop goes on
    /// once the launch is whole, its firing in flight, and an inline one
    /// landed.
    pub fn fire(
        &mut self,
        transition: impl Into<Option<TransitionId>>,
    ) -> Result<Option<Firing>, NetError> {
        self.fire_with(transition, Launch::default())
    }

    /// [`fire`](Net::fire), judged against the capacity in threads `launch`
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
        let mut capacity = self.begin_launching(launch.threads);
        let fired = match transition.into() {
            Some(transition) => Some(self.fire_named(transition, &mut capacity)?),
            None => self.fire_choice(capacity, None)?,
        };
        if launch.wait
            && let Some(firing) = &fired
        {
            self.wait(std::slice::from_ref(firing))?;
        }
        Ok(fired)
    }

    /// An unnamed [`fire`](Net::fire), judged against `launch` as
    /// [`fire_with`](Net::fire_with) is, that calls `at_inner_launch` when
    /// the turn falls to a net inside (since 2026-12-07): once that firing
    /// has launched and before its body runs, with the firing, whose
    /// [`path`](Firing::path) says where it is, and this net as the launch
    /// left it, to read. It is called at most once, and not at all for a
    /// firing of this net's own. Should it panic, the firing still runs
    /// and lands, and the panic then goes on.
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
    /// inner.transition("Sit", (TakeArc::new(door).named("p"),), (seats.named("seats"),), |p: Lent<u32>| (p.pass_on(),));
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
        let capacity = self.begin_launching(launch.threads);
        let fired = self.fire_choice(capacity, Some(&mut at_inner_launch))?;
        if launch.wait
            && let Some(firing) = &fired
        {
            self.wait(std::slice::from_ref(firing))?;
        }
        Ok(fired)
    }

    /// Launches a maximal step of this net's own transitions and returns at
    /// once with its firings, in the order they launched, possibly none,
    /// which is not an error (since 2026-12-07; until then `step` fired one
    /// transition and waited for its body).
    ///
    /// It is one step of a run's launch phase in this net: the transitions
    /// that may launch in it are those [firable](Net::is_firable) when it
    /// starts, which share one priority, and a launch never lets another
    /// in. Each launch is the net's own choice among those of them that can
    /// launch now, within their auto-concurrency, whose body fits the
    /// capacity in threads: its selector's, or its tie-break's, the round
    /// robin's cursor moving with each, asked afresh after each launch until
    /// none is offered. Nothing in the nets inside this one launches: they
    /// are reached by an unnamed [`fire`](Net::fire), or a run. A net whose
    /// own transitions wait for a net inside answers with nothing launched.
    ///
    /// Before anything else it lands every firing of this net whose body
    /// has returned, and fails every one whose time is up. Each body runs
    /// on a thread of its own unless its transition is
    /// [inline](crate::TransitionBuilder::inline); nothing lands while the
    /// step launches, and the inline ones land in launch order after its
    /// last launch, before this returns. The rest land as for
    /// [`fire`](Net::fire). Where the system refuses a thread while a body
    /// is in flight on one, the step launches what needs none, and with
    /// none in flight it ends there, keeping what it launched.
    ///
    /// The step sets what this net holds still: the nets of the tokens a
    /// firable transition waits for, while they have a firing in flight
    /// ([`NetHeld`](crate::NetHeld)).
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
    /// cannot be made, the firings launched before it in flight; and
    /// [`NetError::ThreadUnavailable`] when the step launched nothing. A
    /// body that fails is its firing's [`Outcome`].
    ///
    /// # Panics
    ///
    /// As [`fire`](Net::fire)'s: a panic of an observer attached to stop goes
    /// on once the step is whole.
    pub fn step(&mut self) -> Result<Vec<Firing>, NetError> {
        self.step_with(Launch::default())
    }

    /// [`step`](Net::step), judged against the capacity in threads
    /// `launch` states, and with `launch.wait`, returning only once every
    /// firing it launched has landed or failed.
    ///
    /// # Errors
    ///
    /// As [`step`](Net::step)'s.
    pub fn step_with(&mut self, launch: Launch) -> Result<Vec<Firing>, NetError> {
        let capacity = self.begin_launching(launch.threads);
        self.refuse_while_abandoned()?;
        self.refuse_while_held()?;
        let mut seats = OwnSeats {
            capacity,
            launched: Vec::new(),
        };
        // An observer's panic goes on once the step is whole.
        let (stepped, told) = self.keeping_panics(|net| {
            let stepped = net.maximal_step(&mut seats);
            for firing in &seats.launched {
                if net.transitions[firing.transition.0 as usize].inline {
                    net.land_firing(firing.id);
                }
            }
            stepped
        });
        resume(told);
        let launched = seats.launched;
        match stepped {
            Ok(_) => {}
            Err(crate::error::StepError::ThreadUnavailable(_)) if !launched.is_empty() => {}
            Err(error) => return Err(error.into()),
        }
        if launch.wait {
            self.wait(&launched)?;
        }
        Ok(launched)
    }

    /// Blocks until each of `firings` has landed or failed, and hands back
    /// each one's [`Outcome`], in the same order (since 2026-12-07).
    ///
    /// Meanwhile it lands every firing of this net whose body returns, in
    /// the order the firings were launched, and fails every one whose time
    /// is up, as it comes. A firing that has ended already, here or
    /// anywhere, answers at once. It waits on the bodies' return and the
    /// firings' limits, never polling: a firing's limit bounds the wait,
    /// unless its transition is inline, whose body never waits.
    ///
    /// # Errors
    ///
    /// [`NetError::ForeignFiring`] for a firing in flight in another net,
    /// which no call of this net could end, nothing waited for.
    pub fn wait(&mut self, firings: &[Firing]) -> Result<Vec<Outcome>, NetError> {
        if let Some(foreign) = firings
            .iter()
            .find(|firing| firing.net != self.id && firing.outcome().is_none())
        {
            return Err(NetError::ForeignFiring {
                transition: foreign.transition,
                from: foreign.net,
            });
        }
        let (tell, heard) = mpsc::channel();
        loop {
            self.land_returned();
            self.sweep_firings();
            if firings.iter().all(|firing| firing.outcome().is_some()) {
                break;
            }
            // Told when any body of this net returns, to land it as it
            // comes; woken at the first limit.
            let mut returned = false;
            let mut until: Option<Instant> = None;
            for slot in &self.transitions {
                for flight in &slot.flights {
                    if flight.end.arm(&tell) {
                        returned = true;
                    } else if !flight.watch.returned() {
                        until = Some(until.map_or(flight.watch.deadline, |until| {
                            until.min(flight.watch.deadline)
                        }));
                    }
                }
            }
            if returned {
                continue;
            }
            // A body that has returned and not yet handed its result over
            // tells the wait when it does; one still out has a limit.
            let got = match until {
                Some(until) => heard
                    .recv_timeout(until.saturating_duration_since(Instant::now()))
                    .map_err(|error| error == mpsc::RecvTimeoutError::Disconnected),
                None => heard.recv().map_err(|_| true),
            };
            assert!(
                got != Err(true),
                "the wait keeps a sender of its own channel"
            );
        }
        Ok(firings
            .iter()
            .map(|firing| firing.outcome().cloned().expect("each has ended"))
            .collect())
    }

    /// Lands every firing of this net whose body has returned, in the order
    /// the firings were launched, and fails every one whose time is up,
    /// without blocking, and hands back what it ended, in the order of the
    /// firings' ids, each with its [`Outcome`] (since 2026-12-07; until then
    /// it failed what was out of time or dropped, and landed nothing).
    ///
    /// For a program that draws frames and must not stop to wait. It also
    /// logs [`Event::FunctionReturned`](crate::Event::FunctionReturned) for
    /// each function the engine abandoned that has returned. A net inside
    /// this one is caught up by its own calls.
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
    ///     .transition("Copy", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let firing = net.fire(copy)?.expect("named");
    /// let mut ended = Vec::new();
    /// while ended.is_empty() {
    ///     // ... the program draws a frame ...
    ///     std::thread::sleep(Duration::from_millis(1));
    ///     ended = net.catch_up();
    /// }
    /// assert_eq!(ended, [firing.clone()]);
    /// assert!(matches!(firing.outcome(), Some(Outcome::Landed { .. })));
    /// assert_eq!(net.count(out.id()), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn catch_up(&mut self) -> Vec<Firing> {
        let mut ended = self.land_returned();
        ended.extend(self.sweep_firings());
        ended.sort_by_key(|firing| firing.id.0);
        ended
    }

    /// The capacity in threads of the last call that launched here (since
    /// 2026-12-07): what a transition is judged
    /// [waiting for a thread](Net::is_waiting_for_thread) against between
    /// calls. The machine's until a call states another ([`Launch`]).
    pub fn threads(&self) -> NonZeroUsize {
        self.threads
    }

    /// What of the capacity in threads is in use (since 2026-12-07): how
    /// many bodies of this net and of every net inside it, at any depth,
    /// are in flight on a thread and have not returned, at each
    /// `per_thread`, in increasing order of it, none at 0. An inline body
    /// uses none. A read: a body that returns frees its share here before
    /// a call lands it.
    pub fn threads_in_use(&self) -> BTreeMap<NonZeroU32, u64> {
        self.in_use_deep()
    }

    /// Whether `transition` is waiting for a thread (since 2026-12-07):
    /// firable, able to launch as far as its tokens go, and its body would
    /// take the net past the capacity of the last call that launched here,
    /// [`threads`](Net::threads), with what is
    /// [in use](Net::threads_in_use). A named [`fire`](Net::fire) of it is
    /// refused [`NetError::WaitingForThread`], and a `step` passes over it.
    pub fn is_waiting_for_thread(&self, transition: TransitionId) -> bool {
        self.begin_need();
        let capacity = Capacity::with(self.threads, self.in_use_deep());
        self.waits_for_thread(transition, &capacity)
    }

    /// Has the net call `wake`, on the body's thread, each time the body
    /// of a firing it launched returns on a thread of its own (since
    /// 2026-12-07): a firing of this net, or one it launched in a net
    /// inside it, a function the engine abandoned among them. It is called
    /// once the body's result is with the net, so a
    /// [`catch_up`](Net::catch_up) that follows finds it. An inline body,
    /// which lands within the call that launched it, calls nothing.
    ///
    /// For a program that waits on other things as well, requests from
    /// outside say, and must wake when a body returns, with no poll: the
    /// function only tells, and nothing lands outside the program's own
    /// calls (`catch_up`, `wait`, `fire`, `step`, a run). It must be quick
    /// and must not call the net: it runs on the body's thread, while the
    /// program may be inside a call of the net. Sending on a channel the
    /// program listens to is the usual use.
    ///
    /// One function per net: a later call replaces it, for the bodies in
    /// flight too, and [`clear_wake_on_return`](Net::clear_wake_on_return)
    /// takes it off. In memory only: a net rebuilt, restored or duplicated
    /// has none, and a net with none pays one check per body.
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
    /// assert_eq!(net.catch_up(), [firing]);
    /// assert_eq!(net.count(out.id()), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn wake_on_return(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Some(std::sync::Arc::new(wake));
        self.spread_wake();
    }

    /// Takes off what [`wake_on_return`](Net::wake_on_return) gave: no
    /// body's return calls anything from now on, those in flight included.
    pub fn clear_wake_on_return(&mut self) {
        self.wake = None;
        self.spread_wake();
    }

    /// Gives this net's wake to every body it has in flight or abandoned,
    /// and those of the nets inside it, at any depth.
    pub(crate) fn spread_wake(&self) {
        let wake = self.wake.clone();
        self.each_watch(&mut |watch| watch.set_wake(wake.clone()));
    }

    /// Calls `visit` with the watch of every body in flight or abandoned in
    /// this net and in the nets inside it, at any depth, and of every
    /// function abandoned elsewhere that keeps it from launching.
    fn each_watch(&self, visit: &mut dyn FnMut(&super::BodyWatch)) {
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
    /// fails what is out of time or dropped, keeps `threads` as the cap in
    /// force, and hands back the account it is judged against, begun from
    /// what the net has in use.
    pub(crate) fn begin_launching(&mut self, threads: Option<NonZeroUsize>) -> Capacity {
        self.land_returned();
        self.sweep_firings();
        self.threads = threads.unwrap_or_else(Capacity::default_cap);
        Capacity::with(self.threads, self.in_use_deep())
    }

    /// A named fire, the net caught up: launched with its body started, an
    /// inline one landed, or refused with the first reason that applies.
    pub(crate) fn fire_named(
        &mut self,
        transition: TransitionId,
        capacity: &mut Capacity,
    ) -> Result<Firing, NetError> {
        let priority = self.may_fire(transition)?;
        let seat = match self.seat_within(transition, capacity) {
            Ok(seat) => seat,
            Err(NoSeat::Waiting(waiting)) => return Err(NetError::WaitingForThread(waiting)),
            Err(NoSeat::Unavailable(refused)) => return Err(NetError::ThreadUnavailable(refused)),
        };
        // An observer that panics at the launch does so once the firing is
        // in flight, and an inline one has landed.
        let (firing, told) = self.keeping_panics(|net| {
            let firing = net.launch_started(transition, seat, priority);
            if net.transitions[transition.0 as usize].inline {
                net.land_firing(firing.id);
            }
            firing
        });
        resume(told);
        Ok(firing)
    }

    /// Whether `transition` may launch now, named, but for a thread: the
    /// priority its firing keeps, or the first refusal that applies. Unknown;
    /// a function still running; held still; then not enabled, outranked,
    /// or waiting for a free token.
    pub(crate) fn may_fire(&self, transition: TransitionId) -> Result<f64, NetError> {
        if self.transitions.get(transition.0 as usize).is_none() {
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

    /// The nets inside this one that a net around it holds still, lent by
    /// a scope: what a walk of the nets inside passes over, beside those
    /// this net's own transitions hold.
    pub(crate) fn held_from_around(&self) -> Vec<NetId> {
        let lent = self.held_still.as_ref().and_then(std::sync::Weak::upgrade);
        lent.iter()
            .flat_map(|lent| lent.each.iter().map(|(held, _)| *held))
            .collect()
    }

    /// Where the body of a firing of `transition` runs, judged against
    /// `capacity`: here for an inline transition; else on a thread of its
    /// own, started now, when its share fits, counted in.
    pub(crate) fn seat_within(
        &self,
        transition: TransitionId,
        capacity: &mut Capacity,
    ) -> Result<Seat, NoSeat> {
        let slot = &self.transitions[transition.0 as usize];
        if slot.inline {
            return Ok(Seat::Inline);
        }
        let waiting = |capacity: &Capacity| WaitingForThread {
            transition,
            name: slot.name.clone(),
            cap: capacity.cap(),
            in_use: capacity.in_use().clone(),
            refused: capacity.is_refused(),
        };
        if !capacity.fits(slot.share()) {
            return Err(NoSeat::Waiting(waiting(capacity)));
        }
        match self.seat_for(transition) {
            Ok(seat) => {
                capacity.take(slot.share());
                Ok(seat)
            }
            Err(_) if capacity.is_busy() => {
                capacity.refuse();
                Err(NoSeat::Waiting(waiting(capacity)))
            }
            Err(refused) => Err(NoSeat::Unavailable(refused)),
        }
    }

    /// Whether `transition` waits for a thread against `capacity`: firable,
    /// able to launch as far as its tokens go, its body needs a thread and
    /// its share does not fit, or the system refused a thread.
    pub(crate) fn waits_for_thread(&self, transition: TransitionId, capacity: &Capacity) -> bool {
        let index = transition.0 as usize;
        let Some(slot) = self.transitions.get(index) else {
            return false;
        };
        if slot.inline || capacity.fits(slot.share()) {
            return false;
        }
        if self.uniform_priority().is_some() {
            return self.kept_can_launch(index);
        }
        self.ranking()
            .is_ok_and(|ranking| ranking.is_firable(index) && ranking.each[index].launch)
    }

    /// What is in use of the capacity in threads, in this net and every net
    /// inside it at any depth: the bodies in flight on a thread that have
    /// not returned, by their `per_thread`.
    pub(crate) fn in_use_deep(&self) -> BTreeMap<NonZeroU32, u64> {
        let mut in_use = BTreeMap::new();
        self.add_in_use(&mut in_use);
        in_use
    }

    fn add_in_use(&self, into: &mut BTreeMap<NonZeroU32, u64>) {
        for (share, watch) in &self.summary().on_threads {
            if !watch.returned() {
                *into.entry(*share).or_default() += 1;
            }
        }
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
    /// ([`step_offer`](Net::step_offer)), whose body `seats` can start, that
    /// this step has not found unable to launch, in declaration order,
    /// made afresh after each launch, guards and priorities asked again,
    /// until none is offered or `seats` cuts it short. A selector that
    /// declines is a choice that cannot be made.
    ///
    /// Once the step is over, and not cut short, the net sets what it holds
    /// still ([`set_holds`](Net::set_holds)).
    ///
    /// # Errors
    ///
    /// [`StepError::SelectionFailed`](crate::StepError::SelectionFailed)
    /// for a choice that cannot be made, and
    /// [`StepError::ThreadUnavailable`](crate::error::StepError::ThreadUnavailable)
    /// when the system refuses a thread with no body in flight on one; the
    /// firings launched before either are handed on all the same, and no
    /// hold is set.
    pub(crate) fn maximal_step(
        &mut self,
        seats: &mut dyn Seats,
    ) -> Result<(), crate::error::StepError> {
        let Some((members, level)) = self.step_members()? else {
            self.set_holds(&[], &|net: &Net, transition| {
                seats.can_start(net, transition)
            });
            return Ok(());
        };
        // The transitions that have had their turn in this step, by
        // declaration index: found no longer enabled when launched. One that
        // launched is offered again while it can launch, up to its
        // auto-concurrency.
        let mut had_turn = vec![false; self.transitions.len()];
        // Those offered to the selector in this step, chosen or not.
        let mut offered_now = vec![false; self.transitions.len()];
        loop {
            if !seats.more() {
                return Ok(());
            }
            // A transition whose body cannot start now, for want of a
            // thread, is not offered: it waits, firable still.
            let offered: Vec<TransitionId> = self
                .step_offer(&members, level)?
                .into_iter()
                .filter(|transition| {
                    !had_turn[transition.0 as usize] && seats.can_start(self, *transition)
                })
                .collect();
            for transition in &offered {
                offered_now[transition.0 as usize] = true;
            }
            let Some(chosen) = self.select_among(&offered)? else {
                break;
            };
            if !seats.may_launch(self, chosen) {
                return Ok(());
            }
            // Where its body will run, before anything moves. A thread the
            // system refuses while a body is in flight is a wait, as if the
            // cap were reached: what needs a thread is no longer offered.
            let Some(seat) = seats.seat(self, chosen)? else {
                continue;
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
            self.count_choice(chosen);
            launch.wake_if_none(seats.wake());
            let firing = self.start(launch);
            seats.launched(self, firing);
            resume(told);
        }
        self.set_holds(&offered_now, &|net: &Net, transition| {
            seats.can_start(net, transition)
        });
        Ok(())
    }

    /// Sets what this net holds still, at a choice of its own (since
    /// 2026-12-07; a run's own until then): the nets of the tokens a
    /// firable transition waits for while their nets have a firing in
    /// flight ([`holding`](Net::holding)), and those a transition held
    /// before and holds on while, its tokens free, it waits for a thread.
    /// One `offered` at this choice, chosen or not, holds nothing, and
    /// neither does one no longer firable.
    pub(crate) fn set_holds(
        &mut self,
        offered: &[bool],
        can_start: &dyn Fn(&Net, TransitionId) -> bool,
    ) {
        if self.holds.is_empty() && !self.has_in_flight_within() {
            return;
        }
        let held = self.holding(|transition| {
            !offered.get(transition.0 as usize).copied().unwrap_or(false)
                && self.holds.iter().any(|&(by, _)| by == transition)
                && !can_start(self, transition)
        });
        self.holds = held;
    }

    /// Whether a net inside this one, at any depth, has a firing in flight.
    fn has_in_flight_within(&self) -> bool {
        self.summary().in_flight_within
    }

    /// The firing of this net with this id in flight, its body started by
    /// the net: its handle, to hand on.
    pub(crate) fn firing_in_flight(&self, firing: FiringId) -> Option<Firing> {
        self.transitions
            .iter()
            .enumerate()
            .find_map(|(index, slot)| {
                slot.flight(firing).map(|flight| {
                    Firing::own(
                        self.id,
                        firing,
                        TransitionId(index as u32),
                        std::sync::Arc::clone(&flight.end),
                    )
                })
            })
    }
}
