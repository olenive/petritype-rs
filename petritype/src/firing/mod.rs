//! Firing: which transitions could fire, which one does, and how one
//! firing is launched, is in flight and lands.
//!
//! # Enabled, and switched on
//!
//! Two different questions are easy to confuse, so they have two names here:
//!
//! - **switched on** is the author's on/off switch,
//!   [`TransitionInfo::switched_on`](crate::TransitionInfo::switched_on),
//!   flipped by
//!   [`Net::switch_on`] and [`Net::switch_off`] and reported by
//!   [`Event::Switched`](crate::Event::Switched). A switched-off transition is
//!   ignored however full its places are.
//! - **enabled** is whether this transition could fire *right now*:
//!   switched on, not in flight, and a binding exists, a choice of tokens
//!   for every input arc that the arcs' filters and the
//!   [guard](crate::Guard) accept. That is [`Net::enabled`] and a
//!   transition's [status](Net::transition_status); a launch fires the
//!   binding the search found.
//!
//! "Enabled" is the Petri net literature's word for the second.
//!
//! # One firing: launched, in flight, landed
//!
//! Every firing is launched, is in flight while its transition function
//! runs, and then lands or fails. [`Net::fire`] launches one transition,
//! named or the net's choice, and [`Net::step`] a maximal step: each
//! returns at launch with the [`Firing`]s, each a small value with the
//! firing's id, its transition and, once it has ended, its [`Outcome`].
//!
//! 1. The launch marks the transition in flight and takes the inputs out
//!    of their places, one argument per input arc. The tokens taken are out
//!    of their places the moment it returns, which is what resolves a
//!    conflict between two transitions that wanted the same token. The
//!    transition function starts at once, on a thread of its own unless its
//!    transition is [inline](crate::TransitionBuilder::inline), when it
//!    runs within the launch, or async, when a task of the program's
//!    executor runs it ([`Spawner`]).
//! 2. In flight, the transition function runs, and its result waits with
//!    the net once it has returned. **The net changes only inside a call
//!    the program makes on it**: there is no thread of the library's own
//!    that lands.
//! 3. The landing clears the in-flight mark, resolves where every token the
//!    transition function returned belongs, mints an id for each, pushes
//!    them into their output places, and logs what happened. It is made by
//!    the next [`Net::wait`], [`Net::catch_up`], [`Net::fire`] or
//!    [`Net::step`] of the net, each of which lands what has returned
//!    before it does anything else, or by a [run](crate::drivers).
//!    Resolution happens before any write, so a
//!    [`Placement`](crate::Placement) that names an arc that is not one of
//!    this transition's fails the firing without leaving half of it behind.
//!
//! The net is the only writer throughout: launching and landing take
//! `&mut Net`. Every firing logs both of its moments: an
//! [`Event::Launched`](crate::Event::Launched) when its tokens are taken,
//! and then an [`Event::Landed`](crate::Event::Landed) or an
//! [`Event::Failed`](crate::Event::Failed), each carrying the firing's
//! [`FiringId`](crate::FiringId) (DESIGN §8.1).
//!
//! # Readers
//!
//! A read or a survey arc leaves its tokens in their places and lends the
//! transition function each one from a share the firing holds, as a take
//! lends from the share of a token it took, so every firing leaves the net
//! at launch and its function runs while it is in flight. Any
//! number of firings may read one token at once. While one does, the token
//! is in its place, and an arc that takes passes over it for the oldest
//! free token: a transition that fits only tokens being read stays
//! [enabled](Net::enabled) and cannot launch until one is free, and nothing
//! holds the readers back for it. The shares go back as the firing lands or
//! fails.
//!
//! # When a firing fails
//!
//! A transition function fails by returning `Err` or by panicking, and the
//! two arrive the same way (DESIGN §7). The transition function is called
//! in one place, in flight, and the call is wrapped in
//! [`catch_unwind`](std::panic::catch_unwind), so a panic becomes a
//! [`Panicked`](crate::Panicked) failure instead of unwinding out through a
//! worker thread with the firing in its hand. Landing then reports it: the
//! in-flight mark is cleared first of all, nothing is landed, and
//! [`Event::Failed`] says which tokens the firing had taken.
//!
//! Those tokens are back in their places by then, each where it was among
//! the others, with its id: the transition function was only lent them
//! ([`Lent`](crate::Lent)), and the engine kept them. A firing that fails
//! at landing, on an output its place refuses, puts them back the same way.
//!
//! # Time
//!
//! Every transition has a real-time limit
//! ([`TransitionBuilder::real_time_limit`](crate::TransitionBuilder::real_time_limit)),
//! counted from the launch until the transition function returns. A firing
//! past it fails as [timed out](crate::FailureKind::TimedOut), its tokens
//! back. A transition function on a thread cannot be stopped: one still
//! running is abandoned and runs on, its result and writes refused, and
//! until it returns the net and every net inside it launch nothing
//! ([`Net::abandoned`],
//! [`FunctionStillRunning`](crate::FunctionStillRunning)). It has begun
//! once its firing launches: one whose thread has not yet called it is
//! abandoned all the same, and never runs, until its thread lets go of it.
//! An async function is stopped, its future dropped, and is abandoned only
//! while the step it was in has not returned.

mod abandon;
mod fire;
mod hand_over;
mod in_flight;
mod land;
mod launch;
mod outcome;
mod selection;
mod task;
mod tries;

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use crate::encapsulated::Hold;
use crate::erased::{
    ErasedFn, ErasedInput, ErasedInputs, ErasedOutcome, Function, OwnedInput, OwnedRead,
    OwnedTaken, TakenToken as ErasedTaken,
};
use crate::error::{NetError, Panicked, PathStep};
use crate::event::Event;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::lent::Ticket;
use crate::net::{Net, slot_of};
use crate::place::{ErasedToken, is_read};
use crate::transition::FlightMark;

pub(crate) use abandon::{Elsewhere, LetGo};
pub(crate) use fire::{More, NoSeat, OwnChange, Seats};
pub(crate) use hand_over::{
    Done, FunctionWatch, Job, Seat, ThreadStarter, Wake, Work, countable, start_thread,
};
pub use in_flight::{FiringInFlight, FiringReserved, Holder, Outranker, TakenToken};
pub(crate) use outcome::{End, Ping};
pub use outcome::{Firing, Launch, Outcome, Reservation, Waited};
pub(crate) use selection::{Choice, Held};
pub use selection::{TieBreak, TransitionStatus};
pub(crate) use task::Unseated;
pub use task::{FiringTask, SpawnRefused, Spawner};
pub use tries::FiringBetweenTries;
pub(crate) use tries::{Went, held_by_switch};

use hand_over::{Returned, run_on};

impl Net {
    // ----- the switch -----------------------------------------------------

    /// Switches a transition on or off. A switched-off transition is never
    /// [enabled](Net::enabled), however full its input places are.
    ///
    /// Emits [`Event::Switched`] when the switch actually moves, and nothing
    /// at all when it was already where it was asked to go, so a driver that
    /// switches off a failing transition on every failure does not flood the log.
    ///
    /// # Errors
    ///
    /// [`NetError::UnknownTransition`] for an unknown id, or one of
    /// another net's transitions.
    pub fn set_switched_on(
        &mut self,
        transition: TransitionId,
        switched_on: bool,
    ) -> Result<(), NetError> {
        if !self.knows(transition) {
            return Err(NetError::UnknownTransition { transition });
        }
        let slot = &mut self.transitions[transition.0 as usize];
        if slot.switched_on == switched_on {
            return Ok(());
        }
        slot.switched_on = switched_on;
        self.mark_transition(transition);
        let told = TransitionId::of(self.family(), transition.0 as usize);
        self.emit(|| Event::Switched {
            transition: told,
            switched_on,
        });
        Ok(())
    }

    /// Switches a transition on: [`set_switched_on(t, true)`](Net::set_switched_on).
    pub fn switch_on(&mut self, transition: TransitionId) -> Result<(), NetError> {
        self.set_switched_on(transition, true)
    }

    /// Switches a transition off: [`set_switched_on(t, false)`](Net::set_switched_on).
    ///
    /// ```
    /// # use petritype::{Event, Lent, NetBuilder, TakeArc};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # b.port(inbox);
    /// # let out = b.place::<u32>("Out");
    /// # let double = b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,)).id();
    /// # let mut net = b.build()?;
    /// # net.put(inbox, 21);
    /// net.switch_off(double)?;
    /// assert!(!net.transition_status(double).unwrap().enabled, "switched off");
    /// assert!(!net.is_switched_on(double));
    /// assert_eq!(net.fire(None)?, None);
    ///
    /// net.switch_on(double)?;
    /// assert_eq!(net.fire(None)?.map(|firing| firing.transition()), Some(double));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn switch_off(&mut self, transition: TransitionId) -> Result<(), NetError> {
        self.set_switched_on(transition, false)
    }

    /// Whether a transition is switched on. An unknown id is not.
    ///
    /// The switch only: a switched-on transition with empty input places is
    /// still `is_switched_on`. See [`enabled`](Net::enabled) for whether it
    /// could fire.
    pub fn is_switched_on(&self, transition: TransitionId) -> bool {
        self.transitions
            .get(transition.0 as usize)
            .is_some_and(|slot| slot.switched_on)
    }
}

impl Net {
    /// Whether `transition` names a transition of this net: its index is
    /// one, and it records this net or none
    /// ([`TransitionId`]), so that one of another net's transitions acts on
    /// nothing here.
    pub(crate) fn knows(&self, transition: TransitionId) -> bool {
        transition.is_of(&self.takes) && (transition.0 as usize) < self.transitions.len()
    }

    /// Whether a launched firing, not one reserved, reads `token` of
    /// `place`, or a function this net abandoned keeps it: here, or, for a
    /// window, in its subnet. What a transition that waits for the token
    /// waits for, beyond firings reserved, so that the hold it began goes on
    /// ([`holding_nets`](Net::holding_nets)).
    pub(crate) fn kept_past_reservations(&self, place: PlaceId, token: TokenId) -> bool {
        let read = self.transitions.iter().any(|slot| {
            slot.flights
                .iter()
                .any(|flight| !flight.is_waiting() && flight.reading.contains(&(place, token)))
        });
        let kept = || {
            self.abandoned
                .iter()
                .any(|function| function.net == self.id && function.held.contains(&(place, token)))
        };
        let in_subnet = || {
            let Some(window) = self
                .places
                .get(place.0 as usize)
                .and_then(|slot| slot.meta.window)
            else {
                return false;
            };
            self.places[window.subnet.0 as usize]
                .subnet
                .as_deref()
                .is_some_and(|holder| holder.net.kept_past_reservations(window.port, token))
        };
        read || kept() || in_subnet()
    }

    /// Whether a firing in flight reads `token` of `place`. False for a
    /// token the place does not hold.
    pub(crate) fn token_is_read(&self, place: PlaceId, token: TokenId) -> bool {
        slot_of(&self.places, place).is_some_and(|slot| {
            slot.position(token)
                .is_some_and(|at| is_read(&slot.tokens[at].1))
        })
    }

    /// The refusal of `act` on a token a firing in flight reads, or that an
    /// abandoned function or a loan keeps, naming the firing
    /// ([`NetError::BeingRead`]).
    pub(crate) fn being_read(&self, place: PlaceId, token: TokenId, act: &'static str) -> NetError {
        self.each_reader(place, token, act).swap_remove(0)
    }

    /// [`being_read`](Net::being_read) for each firing that holds the token,
    /// in the order [`token_held_by`](Net::token_held_by) gives them; for a
    /// firing of a net around this one, which no net sees, one that names
    /// none.
    pub(crate) fn each_reader(
        &self,
        place: PlaceId,
        token: TokenId,
        act: &'static str,
    ) -> Vec<NetError> {
        let window = self
            .places
            .get(place.0 as usize)
            .and_then(|slot| slot.meta.window);
        let refusal = |holder: Option<Holder>| {
            // A firing of the subnet whose port holds the token is a step
            // down.
            let (net, at, path) = match (&holder, window) {
                (Some(holder), Some(window)) if holder.net != self.id => (
                    self.subnet(window.subnet),
                    window.port,
                    vec![PathStep::Subnet {
                        place: window.subnet,
                    }],
                ),
                _ => (Some(self), place, Vec::new()),
            };
            let name = |holder: &Holder| {
                net.map_or_else(String::new, |net| net.transition_name(holder.transition))
            };
            let held_by = holder.as_ref().map(|holder| holder.firing);
            NetError::BeingRead {
                place,
                name: self.place_name(place).into_boxed_str(),
                token,
                act,
                reader: holder
                    .as_ref()
                    .map(|holder| (holder.transition, name(holder).into_boxed_str())),
                firing: held_by,
                abandoned: held_by.and_then(|firing| net?.abandoned_holding((at, token), firing)),
                loan: held_by.is_some_and(|firing| {
                    net.is_some_and(|net| net.keeps_a_loan((at, token), firing))
                }),
                between_tries: holder.as_ref().is_some_and(|holder| holder.between_tries),
                names: self.way_names(&path),
                path: path.into_boxed_slice(),
                also: Box::default(),
            }
        };
        let holders = self.token_held_by(place, token);
        if holders.is_empty() {
            return vec![refusal(None)];
        }
        holders
            .into_iter()
            .map(|holder| refusal(Some(holder)))
            .collect()
    }
}

/// A firing that has left the net: launched, the transition function in
/// hand, which the net starts itself ([`Net::fire`]), a run's worker runs,
/// or this crate's tests run and land.
///
/// It holds shares of the tokens its transition took, which its function is
/// lent while the net keeps them, a share of the function, and, unless its
/// transition is inline, the thread its launch started for the function. It
/// borrows nothing of the net, so it is `Send`. `run` turns it into a
/// [`Completed`], and `start` hands one over when the function returns,
/// which the net lands. The net starts the function of every firing a
/// program launches itself ([`Net::fire`]), so none is ever dropped.
///
/// # A dropped firing
///
/// A `Launched`, or the [`Completed`] it becomes, that is dropped instead of
/// landed is a failed firing. The tokens it read are free again at
/// once, its shares of them dropped with it. The rest waits for the net's
/// next call that launches, lands, waits or cancels, which first puts the
/// tokens the firing took
/// back where they were, each with its id, as a failure does; logs an
/// [`Event::Failed`](crate::Event::Failed) of kind
/// [`FailureKind::Cancelled`](crate::FailureKind::Cancelled) with the
/// firing's id and the tokens put back, what its function failed with
/// after it; counts the firing as failed; and frees its transition. A
/// firing whose time is up is noticed at the same calls, and fails as
/// [timed out](crate::FailureKind::TimedOut), or past its deadline; so does
/// a dropped one whose function returned past its limit, told as its
/// landing would have told it.
#[must_use = "a Launched that is dropped instead of run and landed fails: the net puts its \
              tokens back at its next call that launches, lands, waits or cancels"]
pub(crate) struct Launched {
    /// The net that launched this firing, checked by
    /// [`land`](Net::land) before anything else.
    net: NetId,
    /// The transition this firing belongs to.
    transition: TransitionId,
    /// This firing's id in its net, which a [`PassOn`](crate::PassOn) of
    /// its tokens names it by. The net keeps what the launch took, by place
    /// and id ([`Flight`](crate::transition::Flight)).
    id: FiringId,
    /// This firing's mark, when it handed or lent its transition function a
    /// token's net: every such net holds a `Weak` to it, which lapses when
    /// this is dropped, as landing begins (DESIGN §6.9). Declared before
    /// the tokens, so that a firing dropped after its net ends its hold
    /// before it drops the last share of a token, whose `Drop` then finds
    /// its nets held by nothing.
    hold: Option<Arc<Hold>>,
    /// Beside `consumed`, the firing's hold on each token it took: what its
    /// transition function is lent, and what landing passes on or puts
    /// back.
    taken: Vec<Holding>,
    /// A share of each token its read and survey arcs chose, in arc order,
    /// which stay in their places: what its transition function is lent to
    /// look at, and what holds each token from takers until the firing
    /// ends.
    reads: Vec<ErasedToken>,
    /// A share of the function, called by [`run`](Launched::run), or by a
    /// task for an async one.
    function: Function,
    /// The transition function's arguments, which own what they hold or
    /// name the firing's own shares, never a borrow into a place, which is
    /// what makes a `Launched` `Send`.
    args: Vec<Arg>,
    /// Where the transition function runs: here, for an inline transition,
    /// or on the thread the launch started for it. `None` while the firing
    /// is reserved: its launch gives it one.
    seat: Option<Seat>,
    /// What the transition function has done, against the real-time limit,
    /// which the net watches too.
    watch: Arc<FunctionWatch>,
    /// Where the transition function's result waits for the net, when the
    /// net starts the function itself, and the firing's outcome.
    end: Arc<End>,
    /// The mark the net keeps a `Weak` to
    /// ([`Flight::mark`](crate::transition::Flight::mark)), which lapses
    /// when this is dropped and so tells the net that it was. Declared last,
    /// so that it lapses after every other field has gone: a net that finds
    /// it lapsed finds every share of a token the firing held let go.
    mark: Arc<FlightMark>,
}

/// A firing's hold on one token it took: a share of a token its place
/// keeps too.
pub(crate) struct Holding {
    /// The share.
    pub(crate) value: ErasedToken,
    /// Whether the token carries nets, which the engine lends with it.
    pub(crate) carried: bool,
}

/// One argument of a firing's transition function, as the launch packs it:
/// an argument in hand, or the next of the tokens the firing took or reads,
/// lent when the function is called.
pub(crate) enum Arg {
    /// A parameter's clone.
    Ready(ErasedInput<'static>),
    /// A parameter of a reserved firing, which its launch reads
    /// ([`Net::launch_reserved`]): never seen by a transition function.
    Param,
    /// The next token taken, for a take arc of one token.
    Take,
    /// The next this many tokens taken, oldest first, for a reset arc or a
    /// take that declares a list, a list of 1 included.
    TakeMany(usize),
    /// The next token read, for a read arc of one token.
    Read,
    /// The next this many tokens read, oldest first, for a survey arc or a
    /// read that declares a list, a list of 1 included.
    ReadMany(usize),
    /// What an arc of an amount hands, as its place stood at the
    /// firing's first moment, for every try.
    Amount(crate::amount_arcs::AnyAmountArc),
    /// The transition function's own firing, for
    /// [`AskFiring`](crate::AskFiring).
    Firing,
}

impl Arg {
    /// The shape of a firing's arguments `args`, for each try after the
    /// first: every argument as it is packed, but a parameter's clone,
    /// which each try reads at its launch.
    pub(crate) fn shape_of(args: &[Arg]) -> Vec<Arg> {
        args.iter()
            .map(|arg| match arg {
                Arg::Ready(_) | Arg::Param => Arg::Param,
                Arg::Take => Arg::Take,
                Arg::TakeMany(count) => Arg::TakeMany(*count),
                Arg::Read => Arg::Read,
                Arg::ReadMany(count) => Arg::ReadMany(*count),
                Arg::Amount(amount) => Arg::Amount(*amount),
                Arg::Firing => Arg::Firing,
            })
            .collect()
    }
}

impl Launched {
    /// The transition this firing belongs to, the one that is in flight
    /// until this firing is landed.
    pub(crate) fn transition(&self) -> TransitionId {
        self.transition
    }

    /// This firing's id in its net, the one its
    /// [`Launched`](crate::Event::Launched) carries.
    pub(crate) fn id(&self) -> FiringId {
        self.id
    }

    /// Runs the transition function and waits for it, while the firing is
    /// in flight: on the thread the launch started for it, or here for an
    /// [inline](crate::TransitionBuilder::inline) transition. The program
    /// chooses when, the library where.
    ///
    /// The wait ends when the function returns, or when the firing's time
    /// is up, counted from its launch, whichever comes first. A function
    /// still running then is abandoned: it runs on, its result going
    /// nowhere, and the [`Completed`] that comes back fails as [timed
    /// out](crate::FailureKind::TimedOut) when it lands. A function whose
    /// time is up before its thread calls it is never called, and is
    /// abandoned all the same. An inline function is waited for however
    /// long it takes, and its result refused if late.
    ///
    /// A panicking function does not panic this call: the function runs
    /// inside [`catch_unwind`](std::panic::catch_unwind), and a panic
    /// becomes a [`Panicked`](crate::Panicked) failure carried home like
    /// any other. The panic message still reaches stderr through the panic
    /// hook, which this crate does not touch.
    ///
    /// # Panics
    ///
    /// Not for a panicking function, as above. Under `panic = "abort"`
    /// there is nothing to catch and the process dies, as that profile
    /// asked.
    pub(crate) fn run(self) -> Completed {
        let (work, seat, head) = self.into_parts();
        let returned = match seat {
            Seat::Inline => Some(work.run()),
            Seat::Thread(jobs) => run_on(&jobs, work),
            Seat::Task(task) => task::run_task(task, work),
        };
        head.completed(returned)
    }

    /// Starts the transition function and returns at once: on the thread
    /// the launch started for it, where `deliver` is called with the
    /// [`Completed`] when the function returns, or, for an
    /// [inline](crate::TransitionBuilder::inline) transition, here, before
    /// this returns.
    ///
    /// Nothing watches the time meanwhile: the net notices a firing whose
    /// time is up at its next call that launches, lands, waits or cancels,
    /// and fails it there, its tokens back ([`Net::catch_up`]). `deliver` is called all the same
    /// when the function returns, late or not, and the net refuses a late
    /// result.
    ///
    /// # Panics
    ///
    /// Not for a panicking function, which fails the firing as for
    /// [`run`](Launched::run). A `deliver` that panics does so on the
    /// function's thread, and the `Completed` it held is dropped: the
    /// firing fails as [cancelled](crate::FailureKind::Cancelled) at the
    /// net's next call.
    pub(crate) fn start<F>(self, deliver: F)
    where
        F: FnOnce(Completed) + Send + 'static,
    {
        let (work, seat, head) = self.into_parts();
        // A transition function that never starts is handed to no thread:
        // its work is done here, in the call that launched it.
        let seat = if work.watch.refused_at_launch() {
            Seat::Inline
        } else {
            seat
        };
        match seat {
            Seat::Inline => deliver(head.completed(Some(work.run()))),
            Seat::Thread(jobs) => {
                let job = Job {
                    work,
                    then: Then { head, deliver }.boxed(),
                };
                job.send(&jobs);
            }
            Seat::Task(task) => task.hand(Job {
                work,
                then: Then { head, deliver }.boxed(),
            }),
        }
    }

    /// The firing's transition function and what it is lent, where it runs,
    /// and what the [`Completed`] is made of beside what comes back.
    fn into_parts(self) -> (Work, Seat, Head) {
        let Launched {
            net,
            transition,
            id,
            hold,
            taken,
            reads,
            function,
            args,
            seat,
            watch,
            end: _,
            mark,
        } = self;
        let head = Head {
            net,
            transition,
            id,
            watch: Arc::clone(&watch),
            mark,
        };
        let work = Work {
            net,
            id,
            hold,
            taken,
            reads,
            function,
            args,
            watch,
        };
        let seat =
            seat.expect("a firing whose function starts was launched, which gave it its seat");
        (work, seat, head)
    }

    /// Where its transition function's result waits for the net, and its
    /// outcome.
    pub(crate) fn end(&self) -> Arc<End> {
        Arc::clone(&self.end)
    }

    /// Has its transition function's return call `wake`, unless the net
    /// that launched it gave it something to call already: a firing a net
    /// launched inside another wakes the program of the net it was asked
    /// of.
    pub(crate) fn wake_if_none(&self, wake: Option<&Wake>) {
        if let Some(wake) = wake
            && !self.watch.has_wake()
        {
            self.watch.set_wake(Some(Arc::clone(wake)));
        }
    }
}

/// What a transition function started elsewhere calls with what came back
/// ([`Launched::start`]): the firing's head, and what delivers its result.
///
/// Dropped uncalled, with the job of a task its executor let go of, the
/// head goes first, as the fields are declared, and the firing's mark
/// lapses with it: by the time `deliver` is dropped and tells a wait to
/// look, the net can end the firing.
struct Then<F> {
    head: Head,
    deliver: F,
}

impl<F> Then<F>
where
    F: FnOnce(Completed) + Send + 'static,
{
    /// As a job's `then`, which holds the whole of this, not its fields one
    /// by one, so that they drop in their order.
    fn boxed(self) -> Box<dyn FnOnce(Returned) + Send> {
        Box::new(move |returned| self.call(returned))
    }

    fn call(self, returned: Returned) {
        let Then { head, deliver } = self;
        deliver(head.completed(Some(returned)));
    }
}

/// What a [`Completed`] is made of beside what its transition function's
/// run gives back: the firing's name and mark, which stay with the caller
/// while the function runs elsewhere.
struct Head {
    net: NetId,
    transition: TransitionId,
    id: FiringId,
    watch: Arc<FunctionWatch>,
    mark: Arc<FlightMark>,
}

impl Head {
    /// The firing come home: with what its transition function's run gave
    /// back, or with nothing when it was given up at the end of its time.
    fn completed(self, returned: Option<Returned>) -> Completed {
        let Head {
            net,
            transition,
            id,
            watch,
            mark,
        } = self;
        let away = returned.is_none();
        let (hold, taken, reads, outcome) = match returned {
            Some(Returned {
                hold,
                taken,
                reads,
                outcome,
            }) => (hold, taken, reads, outcome),
            None => (None, Vec::new(), Vec::new(), None),
        };
        Completed {
            net,
            transition,
            id,
            hold,
            taken,
            reads,
            outcome,
            away,
            watch,
            mark,
        }
    }
}

/// A firing whose transition function has run: still in flight, the outputs
/// waiting to land.
///
/// `Send`, like the [`Launched`] it came from, so it can be posted back to
/// the thread that holds the net. Hand it to [`Net::land`], which is the
/// only thing that can be done with it: the net is the single writer, and
/// everything this value knows about where the tokens go is the net's to
/// resolve. Built as [`Launched`] is.
///
/// Dropping one fails its firing, as dropping a [`Launched`] does: the net
/// puts its tokens back at its next call that launches, lands, waits or
/// cancels ([a dropped firing](Launched#a-dropped-firing)), and the
/// function's result is lost. A `land` that refuses one, handed to a net
/// that did not launch it say, gives it back in its
/// [`LandError`](crate::LandError), to be handed to the net that did.
#[must_use = "a Completed that is dropped instead of landed fails: the net puts its tokens \
              back at its next call that launches, lands, waits or cancels"]
pub(crate) struct Completed {
    /// The net that launched this firing.
    net: NetId,
    /// The transition whose function ran.
    transition: TransitionId,
    /// The firing's id in its net. See [`Launched`](Launched#structfield.id).
    id: FiringId,
    /// The firing's mark, kept until landing begins, and declared
    /// before the tokens for the same reason. See
    /// [`Launched`](Launched#structfield.hold).
    hold: Option<Arc<Hold>>,
    /// Beside `consumed`, the firing's hold on each token it took. See
    /// [`Launched`](Launched#structfield.taken). Empty for a firing given up
    /// at the end of its time, whose abandoned transition function keeps
    /// them.
    taken: Vec<Holding>,
    /// The firing's share of each token it reads, held until it lands. See
    /// [`Launched`](Launched#structfield.reads).
    reads: Vec<ErasedToken>,
    /// What the transition function produced, or how it failed; `None` for
    /// a function that had not returned when its time was up, or was never
    /// called.
    outcome: Option<ErasedOutcome>,
    /// Whether the firing was given up at the end of its time, its
    /// transition function's thread keeping the firing's shares, rather
    /// than handed back.
    away: bool,
    /// What the transition function did, against the real-time limit.
    watch: Arc<FunctionWatch>,
    /// The mark the net keeps a `Weak` to, declared last. See
    /// [`Launched`](Launched#structfield.mark).
    mark: Arc<FlightMark>,
}

impl Completed {
    /// Whether the transition function produced outputs in time, rather
    /// than a failure (a returned `Err` or a caught panic, which are the
    /// same thing by the time they get here), a result after its time was
    /// up, or none.
    ///
    /// A driver may look before it lands, to decide what to do about a
    /// failure. It still has to land: that is what clears the in-flight
    /// mark, puts the tokens the firing took back, and logs the
    /// [`Failed`](crate::Event::Failed) event, and it is where the failure
    /// is reported as [`FiringFailed`](crate::FiringFailed). A firing whose
    /// function succeeded may still fail there, on an output its place
    /// refuses.
    pub(crate) fn succeeded(&self) -> bool {
        matches!(self.outcome, Some(ErasedOutcome::Ok(_))) && !self.watch.returned_late()
    }

    /// The number of the try whose transition function ran.
    pub(crate) fn try_number(&self) -> u32 {
        self.watch.try_number
    }
}

impl fmt::Debug for Launched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Launched")
            .field("id", &self.id)
            .field("transition", &self.transition)
            .field("net", &self.net)
            // The transition function is a closure, and the tokens may be
            // of any type.
            .field("taken", &self.taken.len())
            .field("reads", &self.reads.len())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Completed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Completed")
            .field("id", &self.id)
            .field("transition", &self.transition)
            .field("net", &self.net)
            .field("taken", &self.taken.len())
            .field("succeeded", &self.succeeded())
            .finish_non_exhaustive()
    }
}

/// A transition function's arguments, the tokens its firing took or reads
/// lent from the firing's own shares of them, in the order the launch
/// packed them, each token taken with the ticket that names it.
pub(crate) fn loans<'a>(
    args: Vec<Arg>,
    taken: &'a [Holding],
    reads: &'a [ErasedToken],
    net: NetId,
    firing: FiringId,
    watch: &Arc<FunctionWatch>,
) -> Vec<ErasedInput<'a>> {
    let mut held = taken
        .iter()
        .enumerate()
        .map(|(token, holding)| ErasedTaken {
            value: &holding.value,
            carried: holding.carried,
            ticket: Ticket { net, firing, token },
        });
    let mut read = reads.iter();
    let args = args
        .into_iter()
        .map(|arg| match arg {
            Arg::Ready(input) => input,
            Arg::Param => {
                unreachable!("a firing's launch reads its parameters before its function starts")
            }
            Arg::Take => ErasedInput::Taken(held.next().expect(PACKED)),
            Arg::TakeMany(count) => ErasedInput::TakenMany(held.by_ref().take(count).collect()),
            Arg::Read => ErasedInput::Lent(read.next().expect(PACKED)),
            Arg::ReadMany(count) => ErasedInput::LentMany(read.by_ref().take(count).collect()),
            Arg::Amount(amount) => ErasedInput::Token(amount.token()),
            Arg::Firing => ErasedInput::Token(Arc::new(crate::FiringInfo {
                watch: Arc::clone(watch),
            })),
        })
        .collect();
    debug_assert!(held.next().is_none() && read.next().is_none(), "{PACKED}");
    args
}

/// An async function's arguments, owned, in the order the launch packed
/// them: a share of each token the firing took, with the ticket that names
/// it, or reads, as [`loans`] lends them to a function on a thread.
pub(crate) fn owned_loans(
    args: Vec<Arg>,
    taken: &[Holding],
    reads: &[ErasedToken],
    net: NetId,
    firing: FiringId,
    watch: &Arc<FunctionWatch>,
) -> Vec<OwnedInput> {
    let mut held = taken.iter().enumerate().map(|(token, holding)| OwnedTaken {
        value: Arc::clone(&holding.value),
        ticket: Ticket { net, firing, token },
        loaned: watch.loan_guard(),
    });
    let mut read = reads.iter().map(|value| OwnedRead {
        value: Arc::clone(value),
        loaned: watch.loan_guard(),
    });
    let args = args
        .into_iter()
        .map(|arg| match arg {
            Arg::Ready(ErasedInput::Token(token)) => OwnedInput::Token(token),
            Arg::Ready(_) => unreachable!("an argument in hand is a parameter's clone"),
            Arg::Param => {
                unreachable!("a firing's launch reads its parameters before its function starts")
            }
            Arg::Take => OwnedInput::Taken(held.next().expect(PACKED)),
            Arg::TakeMany(count) => OwnedInput::TakenMany(held.by_ref().take(count).collect()),
            Arg::Read => OwnedInput::Lent(read.next().expect(PACKED)),
            Arg::ReadMany(count) => OwnedInput::LentMany(read.by_ref().take(count).collect()),
            Arg::Amount(amount) => OwnedInput::Token(amount.token()),
            Arg::Firing => OwnedInput::Token(Arc::new(crate::FiringInfo {
                watch: Arc::clone(watch),
            })),
        })
        .collect();
    debug_assert!(held.next().is_none() && read.next().is_none(), "{PACKED}");
    args
}

/// Why a firing's arguments and the tokens it took or reads agree: the
/// launch packs one argument per arc and takes or reads the tokens in the
/// same order.
const PACKED: &str = "a firing packs one argument per token it took or reads, in arc order";

/// A firing in flight, wherever it runs: call the transition function, and
/// turn a panic into a failure instead of letting it out.
///
/// The one place a transition function is ever called, so the one place the
/// catch belongs; a placement function composed after it has a catch of its
/// own inside this one, so that its panic fails the firing of its own kind.
/// A panic becomes [`Panicked`](crate::Panicked) and travels on as an
/// ordinary failure: the firing lands, the net stays consistent, and a
/// worker thread running this survives to report it (DESIGN §7).
///
/// [`AssertUnwindSafe`] is the honest answer rather than a dodge. What the
/// call touches is the transition function, which is `Fn` and keeps no
/// state between firings (what it holds that is not the net's, a cache
/// behind a lock say, is documented on `Panicked` as the author's to reason
/// about), and this firing's arguments, which are owned here and dropped
/// with the unwind. The net is not in scope at all: the transition function
/// is lent the firing's own shares, which it cannot change.
///
/// What the function came to is told with a write a net it was lent
/// refused it as it is marked returned ([`FunctionWatch::finish`]).
fn call_function(function: &ErasedFn, args: Vec<ErasedInput<'_>>) -> ErasedOutcome {
    match catch_unwind(AssertUnwindSafe(move || function(ErasedInputs::new(args)))) {
        Ok(outcome) => outcome,
        Err(payload) => ErasedOutcome::Err(Arc::new(Panicked::from_payload(payload))),
    }
}

/// `outcome`, what a function came to, with `refusal`, the first write a
/// net the function was lent refused it, if one did (DESIGN §6.9). The
/// firing fails with the refusal, whatever the function made of it. A
/// function that passed it on failed once, and its failure is the
/// refusal; what a function that went on came to follows it
/// ([`ErasedOutcome::Refused`]): its own failure or its placement
/// function's, told after the refusal, or its result, which landing checks.
pub(crate) fn with_refusal(
    outcome: ErasedOutcome,
    refusal: Option<Arc<NetError>>,
) -> ErasedOutcome {
    let Some(refusal) = refusal else {
        return outcome;
    };
    match outcome {
        ErasedOutcome::Err(error) if passes_on(&*error, &refusal) => ErasedOutcome::Err(refusal),
        then => ErasedOutcome::Refused(Box::new((refusal, then))),
    }
}

/// Whether `error`, a function's own failure, passes `refusal` on: its
/// message, or that of an error in its source chain, holds the refusal's,
/// as `?` and a wrapping error give it, or its `Debug` form, as `unwrap`
/// and `expect` give it.
fn passes_on(error: &(dyn std::error::Error + 'static), refusal: &NetError) -> bool {
    let (said, debug) = (refusal.to_string(), format!("{refusal:?}"));
    std::iter::successors(Some(error), |error| error.source()).any(|error| {
        let text = error.to_string();
        text.contains(&said) || text.contains(&debug)
    })
}
