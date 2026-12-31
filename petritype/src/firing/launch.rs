//! The first moment of a firing, its reservation, with its inputs taken out
//! of their places, all of them or none, and its launch, at once or on
//! request ([`launch`](Net::launch)).

use std::sync::{Arc, Weak};

use crate::arc::{Count, Does};
use crate::control::Value;
use crate::encapsulated::{Hold, Mark, Reaching, mark};
use crate::erased::ErasedInput;
use crate::error::{DeadlineFailed, NetError, Panicked, PathStep, ThreadUnavailable};
use crate::event::{Event, InputToken};
use crate::ids::{FiringId, PlaceId, TokenId, TransitionId};
use crate::index::KeyIndex;
use crate::limits::RoomReserved;
use crate::net::{Net, arc_slot, slot_of};
use crate::param::{ParamSlot, param_slot};
use crate::place::{ErasedToken, PlaceSlot, Removed, Taken, Window};
use crate::search::{Chosen, Found};
use crate::transition::{ArgSource, Flight, FlightMark, Stage, TransitionSlot};

use super::hand_over::Deadline;
use super::task::Unseated;
use super::{Arg, End, Firing, FunctionWatch, Holding, Launched, Seat};

/// Why an input place is never empty once the launch starts, for an arc
/// that [requires presence](crate::ArcKind::requires_presence): being
/// enabled is what was checked. A reset or a survey arc with no least
/// never asks.
const NON_EMPTY: &str = "an enabled transition's input places all hold a token";

/// Why the launch finds a binding: the enabling check asked the same search
/// of the same marking, and filters and guards give the same answer for the
/// same tokens.
const MATCHING: &str = "an enabled transition has a binding: its filters and its guard give \
                        the same answer for the same tokens";

/// What delivers a firing's result to its [`End`], which nudges whoever
/// waits for it when it is dropped with no result delivered.
struct Delivers(Arc<End>);

impl Drop for Delivers {
    fn drop(&mut self) {
        self.0.nudge();
    }
}

/// What the launch hands [`Net::launch_now`]: the transition function's
/// arguments, what the firing took and read, its hold on the nets it handed
/// its function, and what [`take`] gathered.
struct Launch {
    args: Vec<Arg>,
    took: Took,
    hold: Option<Arc<Hold>>,
    /// The room it reserves, by place with a capacity.
    room: Vec<(PlaceId, u32)>,
    /// Every room it reserves, as it is told: [`room`](Launch::room)'s,
    /// then that for its transition function's puts in the nets it takes,
    /// which its hold keeps.
    room_reserved: Vec<RoomReserved>,
    /// Each arc of every token a limit held to fewer than it accepted.
    left_behind: Vec<crate::limits::LeftBehind>,
    /// What it does at quantitative places, where its binding function gave an
    /// amount.
    moves: Option<crate::amount_arcs::Moves>,
    /// For a batch firing, its times; `None` for any other.
    times: Option<u64>,
}

/// What [`take`] gathers, token by token in arc order.
#[derive(Default)]
struct Took {
    /// Whether anything observes the net, so that `tokens` is gathered.
    observed: bool,
    /// Every token taken or read, with its arc: what the
    /// [`Launched`](Event::Launched) lists, gathered only for a net that
    /// something observes.
    tokens: Vec<InputToken>,
    /// Each token taken, and where it was.
    consumed: Vec<(PlaceId, TokenId)>,
    /// Beside `consumed`, the arc that took each one.
    arcs: Vec<usize>,
    /// Beside `consumed`, the firing's hold on each one.
    taken: Vec<Holding>,
    /// The firing's share of each token it reads.
    reads: Vec<ErasedToken>,
    /// Beside `reads`, each token read, and where it is.
    reading: Vec<(PlaceId, TokenId)>,
    /// Beside `reading`, the arc that reads each one.
    read_arcs: Vec<usize>,
}

impl Net {
    // ----- launching ------------------------------------------------------

    /// Launches a firing and hands back the firing with its transition
    /// function in hand, for this crate's unit tests, which run the
    /// function and land it themselves. It refuses as a named
    /// [`fire`](Net::fire) does, but for the thread limit, which it does
    /// not count.
    #[cfg(test)]
    #[must_use = "a Launched that is dropped instead of landed fails: the net puts its tokens \
                  back at its next call that launches, lands, waits or cancels"]
    pub(crate) fn launch_by_hand(
        &mut self,
        transition: TransitionId,
    ) -> Result<Launched, NetError> {
        self.sweep_firings();
        let priority = self.may_fire(transition)?;
        Ok(self.launch_now(transition, priority)?)
    }

    /// `launch_by_hand` for a driver's step, the transition function's seat
    /// found: its worker, or the driver's thread for an inline transition,
    /// and the priority the step launches at. The driver refuses a run
    /// while a function the engine abandoned runs before it launches, so
    /// this does not ask again, and the step chose among what was firable
    /// when it started, so this does not ask whether it is outranked. It ends
    /// no firing: the call has done so before the step, and what runs out of
    /// time since fails only after the step's last launch.
    pub(crate) fn launch_on(
        &mut self,
        transition: TransitionId,
        seat: Seat,
        priority: f64,
    ) -> Result<Launched, NetError> {
        let index = transition.0 as usize;
        if !self.knows(transition) {
            return Err(NetError::UnknownTransition { transition });
        }
        let _work = self.begin_need();
        if !self.kept_enabled(index) {
            return Err(self.not_enabled(transition));
        }
        if !self.kept_can_launch(index) {
            return Err(self.cannot_launch(transition));
        }
        Ok(self.launch_seated(transition, seat, priority))
    }

    /// [`launch_on`](Net::launch_on) for a transition that waits for its
    /// launch: reserved, with no seat, at the priority the step chose it at.
    pub(crate) fn reserve_on(
        &mut self,
        transition: TransitionId,
        priority: f64,
    ) -> Result<Firing, NetError> {
        let _work = self.begin_need();
        let index = transition.0 as usize;
        if !self.kept_enabled(index) {
            return Err(self.not_enabled(transition));
        }
        if !self.kept_can_launch(index) {
            return Err(self.cannot_launch(transition));
        }
        Ok(self.reserve_now(transition, priority))
    }

    // ----- the launch, written once ---------------------------------------

    /// The launch, with the transition already known to be able to launch:
    /// the firing gets the net's next id, and its
    /// [`Launched`](Event::Launched) is logged.
    ///
    /// The launch runs code of the net's own: a key function, a `Clone` of
    /// a token or a parameter, [`Nested::nets_mut`](crate::Nested::nets_mut).
    /// It takes all its tokens or none: every one of those calls is made
    /// before the first token moves, so should one panic, every
    /// token is where it was, with its id, and the transition is not in
    /// flight when the panic goes on: it is put in flight once its tokens
    /// are taken. Nothing is counted. The transition is
    /// enabled again when its places say so.
    ///
    /// Every arc that takes passes over the tokens firings in flight are
    /// reading, and every arc that takes or reads, but one that only passes
    /// its tokens on ([`moves`](TransitionSlot::moves)), passes over a token
    /// whose carried net has a firing in flight, as the check whether it can
    /// launch did, which let a reset arc go only with none of the tokens it
    /// takes so held.
    ///
    /// `priority` is the one worked out from its binding when it was found
    /// able to launch, which the firing keeps while it is in flight.
    #[cfg(test)]
    pub(crate) fn launch_now(
        &mut self,
        transition: TransitionId,
        priority: f64,
    ) -> Result<Launched, Unseated> {
        let seat = self.seat_for(transition)?;
        Ok(self.launch_seated(transition, seat, priority))
    }

    /// Sets what starts the thread each launch of this net hands a
    /// transition function to that is not
    /// [inline](crate::TransitionBuilder::inline): `start` runs the work it
    /// is handed on a new thread and returns, or returns the error that
    /// says why no thread could be had, and the launch is then refused,
    /// [`NetError::ThreadUnavailable`], before it takes anything. A net is
    /// built with the library's own, which names its threads `petritype
    /// call`.
    ///
    /// It holds for this net's own launches, in `fire`, `step`, a press,
    /// the deep steps and the sequential driver, and not for a net inside
    /// it, which has its own, nor for the concurrent driver, whose workers
    /// are its own. A net rebuilt, restored or duplicated has the
    /// library's.
    ///
    /// Not part of the public interface: it exists so that the refusal can
    /// be tested, in this crate's unit tests and in any build inside this
    /// repository's workspace, whose `.cargo/config.toml` sets
    /// `--cfg petritype_workspace`. A program that uses the crate shapes its
    /// threads with the thread limit it states,
    /// [`Launch::threads`](crate::Launch::threads) or
    /// [`Mode::ConcurrentWith`](crate::drivers::Mode::ConcurrentWith)'s
    /// `threads`, and [`per_thread`](crate::TransitionBuilder::per_thread)
    /// alone.
    #[cfg(any(test, petritype_workspace))]
    pub fn set_thread_starter(
        &mut self,
        start: fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    ) {
        self.thread_starter = start;
    }

    /// Where the transition function of a firing of `transition` will run:
    /// here, for an inline transition; in a task the tree's spawner takes
    /// now, for an async function; else on a thread the net's thread
    /// starter (`Net::set_thread_starter`, for the tests) starts now for
    /// it. Each waits for its job. Asked before anything moves.
    ///
    /// # Errors
    ///
    /// [`ThreadUnavailable`] when no thread can be started, and in a
    /// browser, which has no threads, always; [`NoSpawner`](crate::NoSpawner)
    /// when no executor takes an async function's task.
    pub(crate) fn seat_for(&self, transition: TransitionId) -> Result<Seat, Unseated> {
        let slot = &self.transitions[transition.0 as usize];
        if slot.inline {
            return Ok(Seat::Inline);
        }
        if slot.function.is_async() {
            return self.task_seat(transition).map_err(Unseated::Spawner);
        }
        Seat::own_thread(self.thread_starter).map_err(|error| {
            Unseated::Thread(ThreadUnavailable {
                transition,
                name: slot.name.clone(),
                reason: error.to_string(),
                path: Vec::new(),
                names: None,
                stays: None,
            })
        })
    }

    /// The net-time deadline of firing `id` of `transition`, launched at
    /// `at`, worked out now from the net's parameters as they are, for a
    /// transition that declares one: the instant its function answers, or
    /// why it failed, answering none, one after the last a clock keeps, or
    /// panicking.
    fn deadline_of(
        &self,
        transition: TransitionId,
        id: FiringId,
        at: crate::clock::SystemTime,
    ) -> Option<Deadline> {
        let slot = &self.transitions[transition.0 as usize];
        let deadline = slot.net_time_deadline.as_ref()?;
        let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            deadline.due(at, &self.params)
        }));
        let failed = |panic| {
            Deadline::Failed(DeadlineFailed {
                firing: id,
                transition,
                name: slot.name.clone(),
                panic,
            })
        };
        Some(match answer {
            Ok(Some(instant)) => Deadline::At(instant),
            Ok(None) => failed(None),
            Err(payload) => failed(Some(Panicked::from_payload(payload).message)),
        })
    }

    /// [`launch_now`](Net::launch_now), the transition function's seat
    /// found: its own thread, the caller's, or a driver's worker. A
    /// transition that waits for its launch is reserved instead
    /// ([`reserve_now`](Net::reserve_now)).
    pub(crate) fn launch_seated(
        &mut self,
        transition: TransitionId,
        seat: Seat,
        priority: f64,
    ) -> Launched {
        let mut launched = self
            .begin_firing(transition, priority, false)
            .expect("a firing that does not wait for its launch is launched as it is reserved");
        launched.seat = Some(seat);
        launched
    }

    /// Reserves a firing of `transition`, known able to launch, which waits
    /// for its launch: its tokens are taken as a launch takes them, it has
    /// its id, and its [`Reserved`](Event::Reserved) is logged, but no
    /// thread is taken, no clock starts and no parameter is read. The net
    /// keeps the firing until [`launch`](Net::launch) or its cancelling.
    /// The firing as the program is handed it.
    pub(crate) fn reserve_now(&mut self, transition: TransitionId, priority: f64) -> Firing {
        let id = self.next_firing;
        let kept = self.begin_firing(transition, priority, true);
        debug_assert!(kept.is_none(), "a reserved firing is kept by the net");
        self.firing_in_flight(id)
            .expect("a firing just reserved is kept by the net")
    }

    /// The first moment of a firing, written once: the firing gets the
    /// net's next id, its tokens are taken, and it is counted as reserved.
    /// With `reserve`, the net keeps it and logs its
    /// [`Reserved`](Event::Reserved), and this hands back nothing;
    /// otherwise it is launched in the same moment, its time counting from
    /// here, its [`Launched`](Event::Launched) logged with its tokens, and
    /// it is handed back with no seat, for its caller to give it one.
    ///
    /// It runs code of the net's own: a key function, a `Clone` of
    /// a token or a parameter, [`Nested::nets_mut`](crate::Nested::nets_mut).
    /// It takes all its tokens or none: every one of those calls is made
    /// before the first token moves, so should one panic, every
    /// token is where it was, with its id, and the transition is not in
    /// flight when the panic goes on: it is put in flight once its tokens
    /// are taken. Nothing is counted. The transition is
    /// enabled again when its places say so.
    ///
    /// Every arc that takes passes over the tokens firings in flight are
    /// reading, and every arc that takes or reads, but one that only passes
    /// its tokens on ([`moves`](TransitionSlot::moves)), passes over a token
    /// whose carried net has a firing in flight, as the check whether it can
    /// launch did, which let a reset arc go only with none of the tokens it
    /// takes so held.
    ///
    /// `priority` is the one worked out from its binding when it was found
    /// able to launch, which the firing keeps until it ends.
    fn begin_firing(
        &mut self,
        transition: TransitionId,
        priority: f64,
        reserve: bool,
    ) -> Option<Launched> {
        let index = transition.0 as usize;
        debug_assert!(
            self.transitions[index].room() > 0,
            "an enabled transition has fewer firings reserved, in flight or between tries than its auto-concurrency"
        );
        // The due instant a timed transition is chosen for, asked before
        // anything moves.
        let due_at = self.due_at(index);
        // One time for the firing's first moment, on the clock of the
        // net's tree: what the net keeps of it, and what its event tells.
        let clock = self.clock.shared();
        let at = clock.now();
        let watch = Arc::new(FunctionWatch::new(
            self.next_firing,
            self.transitions[index].limit(),
            clock,
        ));
        if let Some(due_at) = due_at {
            watch.set_due_at(due_at);
        }
        if !reserve {
            // Its time counts from here, and its deadline is worked out.
            let deadline = self.deadline_of(transition, self.next_firing, at);
            watch.launch(Value::None, at, deadline);
        }
        watch.set_wake(self.wake_in_force());
        let Launch {
            args,
            took,
            hold,
            room,
            room_reserved,
            left_behind,
            moves,
            times,
        } = self.launch_inputs(index, &watch, reserve);
        if let Some(times) = times {
            watch.set_times(times);
        }
        let Took {
            observed: _,
            tokens,
            consumed,
            arcs,
            taken,
            mut reads,
            reading,
            read_arcs,
        } = took;
        let id = self.next_firing;
        self.next_firing = id.next();
        // Kept until it lands or fails, which counts against the
        // transition's auto-concurrency; the net keeps what it took, to put
        // back should it fail or be dropped, and what it reads, for a
        // refusal to name it by.
        let mark = Arc::new(FlightMark);
        let end = Arc::new(End::of(&self.transitions[index].shared_name, watch.clock()));
        // What the firing reaches: the places it took from and read, and
        // the transition's own room.
        for &(place, _) in consumed.iter().chain(&reading) {
            self.touch(place);
        }
        // The room it reserves is held from its first moment.
        self.reserve_room(&room);
        let moves = self.hold_amounts(transition, id, moves);
        // Every change that the firing makes at the ports of a subnet that it reads whole
        // is made: from here it holds a share of that subnet.
        for (share, &(place, token)) in reads.iter_mut().zip(&reading) {
            if self.places[place.0 as usize].meta.subnet {
                let slot = self.places[place.0 as usize].as_read();
                debug_assert_eq!(slot.tokens[0].0, token, "a subnet place has one subnet");
                *share = Arc::clone(&slot.tokens[0].1);
            }
        }
        self.mark_transition(transition);
        // Chosen: its start is set again as the event is noted.
        self.chosen(index);
        let shares = reads.iter().map(Arc::clone).collect();
        let weak = Arc::downgrade(&mark);
        let held = hold.as_ref().map_or_else(Weak::new, Arc::downgrade);
        let slot = &mut self.transitions[index];
        // What each try after the first is handed, kept only where one may
        // come.
        let shape = if slot.tries() > 1 {
            Arg::shape_of(&args)
        } else {
            Vec::new()
        };
        let launched = Launched {
            net: self.id,
            transition,
            id,
            taken,
            reads,
            function: slot.function.clone(),
            args,
            hold,
            seat: None,
            watch: Arc::clone(&watch),
            end: Arc::clone(&end),
            mark,
        };
        slot.counts.reserved += 1;
        if let Some(due_at) = due_at {
            let _ = end.due_at.set(due_at);
        }
        let deadline_at = watch.deadline_at();
        let (stage, launched) = if reserve {
            let _ = end.reserved_at.set(at);
            (Stage::Reserved(Box::new(launched)), None)
        } else {
            slot.counts.launched += 1;
            let _ = end.launched_at.set(at);
            if let Some(deadline_at) = deadline_at {
                let _ = end.deadline_at.set(deadline_at);
            }
            (Stage::Launched(at), Some(launched))
        };
        let counted = if reserve {
            None
        } else {
            self.count_call(transition, id, false)
        };
        let slot = &mut self.transitions[index];
        slot.flights.push(Flight {
            id,
            mark: weak,
            consumed,
            arcs,
            reading,
            read_arcs,
            reserved_at: at,
            due_at,
            stage,
            shares,
            watch,
            counted,
            priority,
            end,
            hold: held,
            room,
            room_reserved: room_reserved.clone(),
            left_behind: left_behind.clone(),
            moves: moves.clone(),
            times,
            try_number: u32::from(!reserve),
            shape,
            asked: std::sync::OnceLock::new(),
        });
        self.tell_subnets(transition, id);
        // Told once the firing is kept and its tokens taken: an observer
        // reads the net as the firing left it.
        let amounts = self.amounts_told(transition, moves.as_ref(), None);
        if reserve {
            let told = TransitionId::of(self.family(), index);
            self.emit(|| Event::Reserved {
                firing: id,
                transition: told,
                reserved_at: at,
                due_at,
                tokens,
                room_reserved,
                left_behind,
                times,
                amounts,
            });
        } else {
            let told = TransitionId::of(self.family(), index);
            self.emit(|| Event::Launched {
                firing: id,
                transition: told,
                launched_at: at,
                due_at,
                deadline_at,
                tokens: Some(tokens),
                launch_value: Value::None,
                room_reserved,
                left_behind,
                times,
                amounts,
            });
        }
        launched
    }

    /// The launch of firing `id` of `transition`, reserved: its transition
    /// function is handed `value` and the net's parameters as they are now,
    /// its time counts from here, it is counted as launched and its
    /// [`Launched`](Event::Launched), with no tokens, is logged. Handed
    /// back on `seat`, for its caller to start; its priority holds lower
    /// transitions back from here. A parameter's `Clone` runs first, and
    /// should it panic, the firing stays reserved.
    pub(crate) fn launch_reserved(
        &mut self,
        transition: TransitionId,
        id: FiringId,
        seat: Seat,
        value: Value,
    ) -> Launched {
        let index = transition.0 as usize;
        let params = self.params_now(index);
        let at = self.now();
        // Worked out at the launch, from the parameters as they are now.
        let deadline = self.deadline_of(transition, id, at);
        let wake = self.wake_in_force();
        let counted = self.count_call(transition, id, false);
        let flight = self.transitions[index]
            .flights
            .iter_mut()
            .find(|flight| flight.id == id)
            .expect("a firing launched is reserved");
        let due_at = flight.due_at;
        flight.try_number = 1;
        flight.counted = counted;
        let Stage::Reserved(launched) = std::mem::replace(&mut flight.stage, Stage::Launched(at))
        else {
            unreachable!("only a reserved firing is launched")
        };
        let mut launched = *launched;
        for (at, param) in params {
            launched.args[at] = param;
        }
        launched.seat = Some(seat);
        let _ = launched.end.launched_at.set(at);
        launched.watch.set_wake(wake);
        // Its time counts from here.
        launched.watch.launch(value.clone(), at, deadline);
        let deadline_at = launched.watch.deadline_at();
        if let Some(deadline_at) = deadline_at {
            let _ = launched.end.deadline_at.set(deadline_at);
        }
        self.transitions[index].counts.launched += 1;
        // Its priority holds lower transitions back from now.
        self.mark_transition(transition);
        let told = TransitionId::of(self.family(), index);
        self.emit(|| Event::Launched {
            firing: id,
            transition: told,
            launched_at: at,
            due_at,
            deadline_at,
            tokens: None,
            launch_value: value,
            // Told at its reservation.
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: Vec::new(),
        });
        launched
    }

    /// The parameters the transition function of a firing of the transition
    /// at `index` names, as they are now, each a clone at its place among
    /// the function's arguments: what a launch of a reserved firing, and
    /// each try after the first, reads. A parameter's `Clone` runs here.
    fn params_now(&self, index: usize) -> Vec<(usize, Arg)> {
        self.transitions[index]
            .args
            .iter()
            .enumerate()
            .filter_map(|(at, source)| match source {
                ArgSource::Param { name, .. } => {
                    let param = param_slot(&self.params, name)
                        .expect("build refuses a net whose declared parameter has no value");
                    Some((at, Arg::Ready(ErasedInput::Token(param.clone_value()))))
                }
                _ => None,
            })
            .collect()
    }

    /// [`params_now`](Net::params_now) for the next try of a firing of
    /// `transition`, a parameter's `Clone` that panics caught: what the try
    /// is handed, or the panic, which fails the firing of kind
    /// [`ParameterCopy`](crate::FailureKind::ParameterCopy). Nothing of the
    /// net changes here.
    pub(crate) fn try_params(
        &self,
        transition: TransitionId,
    ) -> Result<Vec<(usize, Arg)>, crate::error::Panicked> {
        let index = transition.0 as usize;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.params_now(index)))
            .map_err(crate::error::Panicked::from_payload)
    }

    /// The launch of the next try of firing `id` of `transition`, between
    /// tries: its transition function handed the firing's tokens, its
    /// launch value and `params`, the net's parameters as they are now
    /// ([`try_params`](Net::try_params)), its real-time limit counting from
    /// here, its deadline the one worked out at its first launch, and its
    /// [`TryLaunched`](Event::TryLaunched) logged. Handed back on `seat`,
    /// for its caller to start; its priority holds lower transitions back
    /// from here. Nothing is counted: the firing was counted launched once.
    pub(crate) fn launch_try(
        &mut self,
        transition: TransitionId,
        id: FiringId,
        (seat, params): (Seat, Vec<(usize, Arg)>),
    ) -> Launched {
        let index = transition.0 as usize;
        let at = self.now();
        let wake = self.wake_in_force();
        let counted = self.count_call(transition, id, false);
        let flight = self.transitions[index]
            .flights
            .iter_mut()
            .find(|flight| flight.id == id)
            .expect("a try is launched of a firing between tries");
        flight.counted = counted;
        let first = flight
            .launched_at()
            .expect("a firing between tries was launched");
        let Stage::BetweenTries(between) =
            std::mem::replace(&mut flight.stage, Stage::Launched(first))
        else {
            unreachable!("only a firing between tries launches a try")
        };
        flight.try_number += 1;
        let try_number = flight.try_number;
        let crate::transition::BetweenTries {
            launched,
            launch_value,
            ..
        } = *between;
        let mut launched = launched;
        for (at, param) in params {
            launched.args[at] = param;
        }
        launched.seat = Some(seat);
        launched.watch.set_wake(wake);
        // Its real time counts from here; its deadline is the firing's, and
        // the launch its transition function is told is the firing's first,
        // as every list of the firing gives it.
        launched.watch.launch(launch_value, first, None);
        if let Some(hold) = &launched.hold {
            hold.next_try(&launched.watch);
            launched.watch.hold_by(hold);
        }
        launched.end.tried();
        // Its priority holds lower transitions back from now.
        self.mark_transition(transition);
        let told = TransitionId::of(self.family(), index);
        self.emit(|| Event::TryLaunched {
            firing: id,
            transition: told,
            try_number,
            launched_at: at,
        });
        launched
    }

    /// Launches `transition`, known able to launch, its transition function
    /// on `seat`, and starts the function at once: on its thread, or here
    /// for an inline transition. Its result waits with the net once it has
    /// returned, for a call to land
    /// ([`land_returned`](Net::land_returned)). The firing as the program
    /// is handed it.
    pub(crate) fn launch_started(
        &mut self,
        transition: TransitionId,
        seat: Seat,
        priority: f64,
    ) -> Firing {
        let launched = self.launch_seated(transition, seat, priority);
        self.start(launched)
    }

    /// Whether firing `firing` of `transition`, just launched, lands in the
    /// call that launched it: an inline transition's, and one whose
    /// transition function never starts
    /// ([`refused_at_launch`](crate::firing::FunctionWatch::refused_at_launch)).
    pub(crate) fn lands_at_launch(&self, transition: TransitionId, firing: FiringId) -> bool {
        let slot = &self.transitions[transition.0 as usize];
        slot.inline
            || slot
                .flight(firing)
                .is_some_and(|flight| flight.watch.refused_at_launch())
    }

    /// Starts the transition function of `launched`, which this net
    /// launched: its result waits with the net once it has returned.
    pub(crate) fn start(&self, launched: Launched) -> Firing {
        let end = Arc::clone(&launched.end);
        let firing = Firing::own(
            (self.id, self.family()),
            launched.id(),
            launched.transition(),
            Arc::clone(&end),
        );
        end.mind();
        // Should what delivers the result be dropped uncalled, with the
        // job of a task its executor let go of, a wait is told to look.
        let delivers = Delivers(end);
        launched.start(move |completed| delivers.0.home(completed));
        firing
    }

    /// The launch's work for [`launch_now`](Net::launch_now): the inputs
    /// taken and read, and the arguments packed. Nothing of the net's own
    /// code runs after the firing is packed.
    ///
    /// In three passes, so that it takes all its tokens or none: [`binding`]
    /// reads the net, running every key function and `Clone` the launch
    /// needs, and changes nothing but the share counts of the tokens it
    /// reads; [`mark_taken`] runs `nets_mut` on the tokens to be taken
    /// where they lie, which moves none of them; and [`take`] moves the
    /// tokens, running none of the net's own code.
    fn launch_inputs(&mut self, index: usize, watch: &Arc<FunctionWatch>, reserve: bool) -> Launch {
        // Every arc's tokens, as the net keeps them chosen for a launch.
        let found = self.kept_launch(index).expect(MATCHING);
        // The tokens its limits leave behind.
        let left_behind = if self.transitions[index].limited {
            let counts: Vec<u32> = found.iter().map(crate::limits::chosen_count).collect();
            self.with_notes(index, |notes| {
                left_behind(self, &self.transitions[index], &found, &counts, notes)
            })
        } else {
            Vec::new()
        };
        let mut took = Took {
            observed: self.observed(),
            ..Took::default()
        };
        // The mark of this firing, made when it first lends its transition
        // function a token's net, and held until the firing ends (DESIGN
        // §6.9). A panic before the firing is packed drops it, and every
        // net it marked is held by nothing again.
        let mut hold = None;
        let family = self.family();
        // Field by field, so that the input places can be emptied while the
        // arc list and the parameter values are read out of the net beside
        // them.
        let Net {
            places,
            transitions,
            params,
            index: key_index,
            ..
        } = &mut *self;
        let transition = &transitions[index];
        // A batch firing's times, fixed from here.
        let times = found.times;
        // The room it reserves, read off the marking the binding was found
        // in.
        let room = if transition.limited {
            let counts: Vec<u32> = found.iter().map(crate::limits::chosen_count).collect();
            crate::limits::reservation(places, transition, &counts, &[], times)
                .expect("a firing that can launch has the room it reserves")
        } else {
            Vec::new()
        };
        let moves = found.moves.clone();
        let bound = binding(places, params, transition, found, reserve, times);
        // As it is told: its own net's places in output order, then those
        // of the nets it takes.
        let mut room_reserved: Vec<RoomReserved> = room
            .iter()
            .map(|&(place, room)| RoomReserved {
                place,
                room,
                path: Vec::new(),
                name: places[place.0 as usize].meta.name.clone(),
                net: None,
            })
            .collect();
        room_reserved.extend(mark_taken(
            places,
            (transition, TransitionId::of(family, index)),
            &bound,
            &mut hold,
            watch,
        ));
        // Every piece of the net's own code has run: from here on, nothing
        // can panic before the firing is packed.
        let args = take(places, key_index, bound, &mut took);
        Launch {
            args,
            took,
            hold,
            room,
            room_reserved,
            left_behind,
            moves,
            times: transition.batch.map(|_| times),
        }
    }
}

/// Each arc of every token of `transition` that a place's limit held to
/// fewer tokens than its filter accepts and its own most allows, with how many
/// it leaves for that and why:
/// `counts` is what each arc chose. A filter is asked of no token `notes`
/// hold its answer about.
fn left_behind(
    firing_net: &Net,
    transition: &TransitionSlot,
    found: &Found,
    counts: &[u32],
    notes: &std::cell::RefCell<crate::search::Notes>,
) -> Vec<crate::limits::LeftBehind> {
    let places = &firing_net.places[..];
    // With a binding function, what an arc of all left to the default may
    // take is worked out once the others chose, its answer among them, and
    // an arc it decides is never held to fewer tokens.
    let decides = transition
        .binding
        .as_ref()
        .map_or(&[][..], |binding| &binding.decides[..]);
    let known: Vec<Option<u32>> = transition
        .inputs
        .iter()
        .zip(counts)
        .enumerate()
        .map(|(arc, ((_, kind), &count))| {
            (kind.count.weight().is_some() || decides.contains(&arc)).then_some(count)
        })
        .collect();
    transition
        .inputs
        .iter()
        .enumerate()
        .filter(|&(arc, (_, kind))| kind.takes_every() && !decides.contains(&arc))
        .filter_map(|(arc, (_, kind))| {
            let own = if transition.binding.is_some() {
                crate::limits::take_all_limit_after(places, transition, arc, 0, &[], &known)
            } else {
                crate::limits::take_all_limit(places, transition, arc, 0, &[])
            };
            // The room in the nets of the token an arc that reaches took,
            // where its reach puts as many as this arc takes.
            let reach =
                crate::limits::follows_reach(transition, arc)
                    .then(|| {
                        crate::limits::reach_take_all_limit(places, transition, arc, |other| {
                            match found.get(other) {
                                Some(Chosen::One(at, _)) => Some(*at),
                                _ => None,
                            }
                        })
                    })
                    .flatten();
            // Its own net's place by its name here; a carried net's by the
            // net's id and the place's name there.
            let own_name = |place: PlaceId| places[place.0 as usize].meta.name.clone();
            let (limiter, path, limit, name, net) = match (own, reach) {
                (Some((most, place, limit)), Some((room, ..))) if most <= room => {
                    (place, Vec::new(), limit, own_name(place), None)
                }
                (_, Some((_, step, place, net, name))) => (
                    place,
                    vec![step],
                    crate::limits::Limit::Room,
                    name,
                    Some(net),
                ),
                (Some((_, place, limit)), None) => {
                    (place, Vec::new(), limit, own_name(place), None)
                }
                (None, None) => return None,
            };
            // A token whose nets do not fit the arc's reach was passed
            // over as one its filter refuses, and one another arc on its
            // place chose is no candidate, so neither is left behind.
            let accepted =
                crate::search::accepted_beside(firing_net, transition, arc, found, notes);
            // What its own most leaves is no limit's doing.
            let accepted = crate::place::count_u32(accepted);
            let within = kind.at_most().map_or(accepted, |most| accepted.min(most));
            let left = within.saturating_sub(counts[arc]);
            (left > 0).then(|| crate::limits::LeftBehind {
                arc: transition.input_names[arc].clone(),
                left,
                place: limiter,
                limit,
                path,
                name,
                net,
            })
        })
        .collect()
}

/// One argument of a firing, as [`binding`] decided it before anything moved:
/// the token each consuming arc takes, where it stands, and its keys where
/// its place keeps none for it; a share of each token a read arc reads; or
/// an argument that is ready already.
enum Bound {
    /// An argument in hand: a parameter's clone.
    Ready(ErasedInput<'static>),
    /// A parameter of a reserved firing, read at its launch.
    Param,
    /// What an arc of an amount hands.
    Amount(crate::amount_arcs::AnyAmountArc),
    /// The transition function's own firing, made when the function is
    /// called.
    Firing,
    /// A take: the token `token`, at `at` in `place`.
    Take {
        arc: usize,
        place: PlaceId,
        at: usize,
        token: TokenId,
    },
    /// A reset arc or a take that declares a list: the tokens of `place` at
    /// `at`, in queue order: every token a reset arc's filter accepts, or
    /// the number of the list.
    TakeMany {
        arc: usize,
        place: PlaceId,
        at: Vec<usize>,
    },
    /// A read or a survey arc: a share of each token it chose, oldest
    /// first, with its id, which stays in `place`. `one` for an arc of one
    /// token, which hands its transition function that token rather than a
    /// list.
    Read {
        arc: usize,
        place: PlaceId,
        tokens: Vec<(TokenId, ErasedToken)>,
        one: bool,
    },
}

/// The launch's first pass: one argument per input, in declaration order,
/// decided while nothing moves. It reads the net and changes nothing, and
/// runs every `Clone` the launch needs (a parameter's) and every key
/// function (only for a token a consuming arc will take whose place keeps
/// no keys for it), so that a panic of any of them leaves every token where
/// it was. [`take`] then moves them.
///
/// No argument it produces borrows the net, which is what lets a
/// [`Firing`] be `Send` and outlive the call that made it. A
/// [`ReadArc`](crate::ReadArc) or a [`SurveyArc`](crate::SurveyArc) leaves
/// its tokens in their place and takes a share of each
/// ([`Bound::Read`]), which the firing holds until it lands: the token is
/// being read meanwhile.
///
/// An arc with a filter chooses its token with the key index
/// ([`first_match`]): the first in queue order its filter accepts, which is
/// wherever it is. A [`TakeArc`](crate::TakeArc) with one takes it out of
/// the middle of the place, as one without takes the front, and every other
/// token stays where it is. Every arc takes what `found` chose, the binding
/// a launch would take as the net keeps it, before any arc has moved a
/// thing, and every position is the token's in the marking as it stands:
/// [`take`] counts past the tokens taken before it from the same place
/// (DESIGN §8.3).
///
/// A [`ResetArc`](crate::ResetArc) takes every token, which for an empty
/// place is nothing: an empty argument, nothing in `consumed`.
///
/// That binding passes over the tokens in use ([`Busy`](crate::deep::Busy)):
/// a take arc chose the first token that is neither being read nor
/// carrying a net with a firing in flight, unless it only passes its tokens
/// on, and a read arc the first that is not carrying one. A reset arc takes every token its filter accepts,
/// since its transition could launch only with none of them so held.
///
/// A [`Param<T>`](crate::Param) argument is a clone of the net's current
/// value, taken here (DESIGN §10): the transition function may run for a
/// long time somewhere else, and a [`set_param`](Net::set_param) meanwhile
/// must not change what it is working with. A parameter takes nothing, so
/// it is not in `consumed` and puts nothing in an event.
///
/// The transition's `args` are the tuple order (one entry per argument,
/// saying which input arc or which parameter fills it), because its
/// `inputs` are the arcs alone.
fn binding(
    places: &[PlaceSlot],
    params: &[ParamSlot],
    transition: &TransitionSlot,
    found: Found,
    reserve: bool,
    times: u64,
) -> Vec<Bound> {
    let mut bound = Vec::with_capacity(transition.args.len());

    for source in &transition.args {
        let arc = match *source {
            ArgSource::Arc(arc) => arc,
            // A reserved firing reads its parameters at its launch.
            ArgSource::Param { .. } if reserve => {
                bound.push(Bound::Param);
                continue;
            }
            ArgSource::Param { ref name, .. } => {
                let slot = param_slot(params, name)
                    .expect("build refuses a net whose declared parameter has no value");
                bound.push(Bound::Ready(ErasedInput::Token(slot.clone_value())));
                continue;
            }
            ArgSource::Amount { ref name, .. } => {
                let amounts = transition.amounts.as_deref();
                let (amounts, (index, _)) = amounts
                    .and_then(|amounts| Some((amounts, amounts.asked(name)?)))
                    .expect("the build checked that an arc of this name hands an amount");
                let moves = found.moves.as_ref().unwrap_or(amounts.moves());
                bound.push(Bound::Amount(amounts.of_a_firing(moves).handed(
                    places,
                    index,
                    &crate::amount_arcs::CountedAmounts::default(),
                )));
                continue;
            }
            ArgSource::AmountByName { ref name, .. } => {
                let amounts = transition.amounts.as_deref();
                let (amounts, (named, _)) = amounts
                    .and_then(|amounts| Some((amounts, amounts.asked_as_given(name)?)))
                    .expect("the build checked that an arc names this amount");
                let moves = found.moves.as_ref().unwrap_or(amounts.moves());
                let given = amounts.of_a_firing(moves).given_as(named);
                bound.push(Bound::Amount(crate::amount_arcs::AnyAmountArc::Given(
                    given,
                )));
                continue;
            }
            ArgSource::Firing => {
                bound.push(Bound::Firing);
                continue;
            }
        };
        let (place, kind) = transition.inputs[arc];
        let chosen = &found[arc];
        // The one token an arc of one token chose, and where it stands.
        let one = || match *chosen {
            Chosen::One(at, token) => (at, token),
            _ => unreachable!("an arc of one token chose one"),
        };
        // The holder's slot: a window's is its port's.
        let slot = || arc_slot(places, place).expect(NON_EMPTY);
        match (kind.does, kind.count) {
            (Does::Take, Count::One) => {
                let slot = slot();
                let (at, chosen) = one();
                let (token, _) = slot.tokens.get(at).expect(NON_EMPTY);
                debug_assert_eq!(chosen, *token, "a chosen token is where it was chosen");
                bound.push(Bound::Take {
                    arc,
                    place,
                    at,
                    token: *token,
                });
            }
            // A reset arc with no least is one its place cannot hold back,
            // so an empty place gives it an empty list through the same
            // code.
            (Does::Take, count) => {
                let at = chosen.positions();
                // A batch firing takes the arc's number once for each time.
                debug_assert!(
                    !matches!(count, Count::Number(n) if at.len() as u64 != u64::from(n) * times),
                    "{MATCHING}"
                );
                bound.push(Bound::TakeMany { arc, place, at });
            }
            // A read arc moves nothing and is told of in no event: the
            // firing takes a share of each token it chose, which stays in
            // its place, being read, until the firing lands.
            (Does::Read, count) => {
                let slot = slot();
                // A share of a whole subnet is taken once the arcs beside this one have
                // taken from its ports, since nothing changes a net that is shared.
                if places[place.0 as usize].meta.subnet {
                    let (at, token) = one();
                    debug_assert_eq!(at, 0, "a subnet place has one subnet");
                    bound.push(Bound::Read {
                        arc,
                        place,
                        tokens: vec![(token, Arc::new(()))],
                        one: true,
                    });
                    continue;
                }
                let tokens = chosen
                    .positions()
                    .into_iter()
                    .map(|at| {
                        let (token, value) = slot.tokens.get(at).expect(NON_EMPTY);
                        (*token, Arc::clone(value))
                    })
                    .collect();
                bound.push(Bound::Read {
                    arc,
                    place,
                    tokens,
                    one: count == Count::One,
                });
            }
            (Does::Inhibit, _) => {
                unreachable!("an inhibitor arc fills no argument of the function")
            }
        }
    }

    bound
}

/// The launch's second pass, for the tokens the consuming arcs will take
/// from a [nested](crate::NetBuilder::place_nested) place: each one's nets
/// marked as held by this firing through its arc while it lies in its
/// place. [`Nested::nets_mut`](crate::Nested::nets_mut) runs here, the last
/// of the net's own code before [`take`] moves a token, so a panic of it
/// leaves every token where it was.
///
/// Nothing is lifted from a token taken: every call that writes into an
/// inner net lifts what it logged before it returns, so no inner log holds
/// anything when a firing launches.
fn mark_taken(
    places: &mut [PlaceSlot],
    (transition, id): (&TransitionSlot, TransitionId),
    bound: &[Bound],
    hold: &mut Option<Arc<Hold>>,
    watch: &Arc<FunctionWatch>,
) -> Vec<RoomReserved> {
    let taken = |step: &Bound| match step {
        Bound::Take { arc, place, at, .. } => Some((*arc, *place, vec![*at])),
        Bound::TakeMany { arc, place, at, .. } => Some((*arc, *place, at.clone())),
        Bound::Ready(_) | Bound::Param | Bound::Amount(_) | Bound::Firing | Bound::Read { .. } => {
            None
        }
    };
    // How many tokens each input arc takes, which a most that follows an
    // arc reads.
    let took = || {
        let mut took = vec![0; transition.inputs.len()];
        for (arc, _, at) in bound.iter().filter_map(taken) {
            took[arc] = crate::place::count_u32(at.len());
        }
        took
    };
    // The room the reach of each arc needs in the nets of the tokens it
    // takes, at each place with a capacity: its most less the least it
    // removes, reserved there where that is more than none. In the order of
    // the input arcs, then of each arc's tokens, then of the entries of its
    // reach, then of the nets the token carries.
    let mut room: Vec<RoomReserved> = Vec::new();
    if transition.reach_room {
        let took = took();
        let mut arcs: Vec<(usize, PlaceId, Vec<usize>)> = bound.iter().filter_map(taken).collect();
        arcs.sort_by_key(|&(arc, ..)| arc);
        for (arc, place, at) in arcs {
            let Some(slot) = slot_of(places, place) else {
                continue;
            };
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            let reach = transition.reaches[arc]
                .iter()
                .zip(transition.reach_rules[arc].iter());
            for at in at {
                let (token, value) = slot.tokens.get(at).expect(NON_EMPTY);
                let nets = (nested.nets)(&**value);
                for (entry, rule) in reach.clone() {
                    let Some(most) = rule.at_most else {
                        continue;
                    };
                    let most = most
                        .of(|arc| took[arc])
                        .saturating_sub(entry.removes_least());
                    for &(name, net) in &nets {
                        let Some(at) = net.place_named(&entry.place) else {
                            continue;
                        };
                        if net.holding(at).room.is_some() && most > 0 {
                            room.push(RoomReserved {
                                place: at,
                                room: most,
                                path: vec![PathStep::Token {
                                    place,
                                    token: *token,
                                    net: name.to_owned(),
                                }],
                                name: entry.place.clone(),
                                net: Some(net.id()),
                            });
                        }
                    }
                }
            }
        }
    }
    let reaching = || {
        (
            Reaching {
                reaches: Arc::clone(&transition.reaches),
                rules: Arc::clone(&transition.reach_rules),
                transition: transition.name.clone(),
                transition_id: id,
                arcs: transition.input_names.clone(),
                took: took(),
            },
            room.iter()
                .filter_map(|each| Some((each.net?, each.place, each.room)))
                .collect(),
        )
    };
    let mut reaching = Some(reaching);
    for (arc, place, at) in bound.iter().filter_map(taken) {
        let slot = slot_mut(places, place);
        let Some(nested) = slot.meta.nested else {
            continue;
        };
        for at in at {
            let (_, value) = slot.tokens.get_mut(at).expect(NON_EMPTY);
            // The transition function reaches the token's nets by this arc
            // once it is taken, until the firing ends.
            let make = || reaching.take().expect("the hold is made once")();
            mark(nested, value, &Mark::by_arc(hold, make, arc, watch));
        }
    }
    room
}

/// The slot that holds a place's tokens, mutably: its own, or a window's
/// port's in the subnet. The mutable [`slot_of`].
fn slot_mut(places: &mut [PlaceSlot], place: PlaceId) -> &mut PlaceSlot {
    let at = place.0 as usize;
    match places[at].meta.window {
        None => &mut places[at],
        Some(window) => resolve_port(places, window).0,
    }
}

/// The launch's last pass: the tokens [`binding`] chose, taken out of their
/// places' queues in arc order, each leaving the key index with the keys
/// `binding` read, so that none of the net's own code runs here and every
/// token is taken once the first is. The arguments come out in declaration
/// order, and what `took` gathers in arc order. A position `binding` gave
/// is the token's before anything moved, so a take counts past the tokens
/// taken ahead of it from the same place.
///
/// Each place keeps what was taken from it ([`PlaceSlot::keep_taken`]):
/// its share of the token, the firing holding another.
fn take(
    places: &mut [PlaceSlot],
    index: &mut KeyIndex,
    bound: Vec<Bound>,
    took: &mut Took,
) -> Vec<Arg> {
    // Where each take found its token, for the takes after it: a token
    // taken from in front of another, out of the same place, moves that
    // one forward by one. The arcs of a binding never choose one token
    // twice, so every position here is another token's.
    let mut removed: Vec<(PlaceId, usize)> = Vec::new();
    bound
        .into_iter()
        .map(|step| match step {
            Bound::Ready(arg) => Arg::Ready(arg),
            Bound::Param => Arg::Param,
            Bound::Amount(amount) => Arg::Amount(amount),
            Bound::Firing => Arg::Firing,
            Bound::Take {
                arc,
                place,
                at,
                token,
            } => {
                let ahead = removed
                    .iter()
                    .filter(|&&(from, there)| from == place && there < at)
                    .count();
                removed.push((place, at));
                let (slot, index, here) = resolve_mut(places, index, place);
                let out = slot.tokens.remove(at - ahead).expect(NON_EMPTY);
                debug_assert_eq!(out.token, token, "a token is where it was bound");
                let holding = keep(slot, index, here, out);
                took.took(arc, place, token, holding);
                Arg::Take
            }
            Bound::TakeMany { arc, place, at } => {
                let (slot, index, here) = resolve_mut(places, index, place);
                let count = at.len();
                for at in at {
                    let ahead = removed
                        .iter()
                        .filter(|&&(from, there)| from == place && there < at)
                        .count();
                    removed.push((place, at));
                    let out = slot.tokens.remove(at - ahead).expect(NON_EMPTY);
                    let token = out.token;
                    let holding = keep(slot, index, here, out);
                    took.took(arc, place, token, holding);
                }
                Arg::TakeMany(count)
            }
            Bound::Read {
                arc,
                place,
                tokens,
                one,
            } => {
                let count = tokens.len();
                for (token, share) in tokens {
                    // A subnet is no token, and no event names it.
                    if took.observed && !places[place.0 as usize].meta.subnet {
                        took.tokens.push(InputToken {
                            arc,
                            place,
                            id: token,
                            does: Does::Read,
                        });
                    }
                    took.reading.push((place, token));
                    took.read_arcs.push(arc);
                    took.reads.push(share);
                }
                if one { Arg::Read } else { Arg::ReadMany(count) }
            }
        })
        .collect()
}

impl Took {
    /// One token taken by the input arc `arc` out of `place`, and the
    /// firing's hold on it.
    fn took(&mut self, arc: usize, place: PlaceId, token: TokenId, holding: Holding) {
        if self.observed {
            self.tokens.push(InputToken {
                arc,
                place,
                id: token,
                does: Does::Take,
            });
        }
        self.consumed.push((place, token));
        self.arcs.push(arc);
        self.taken.push(holding);
    }
}

/// One token out of its place's queue and into the place's keeping, with
/// its keys, out of the key index: the firing's hold on it, a share of what
/// the place keeps. Its keys are those kept beside it, none for a token
/// that rests without keys. A token that carries nets is kept so too: its
/// transition function reads the nets and its writes into them land with
/// the firing, so nothing moves before.
fn keep(slot: &mut PlaceSlot, index: &mut KeyIndex, here: PlaceId, out: Removed) -> Holding {
    let keys = out.keys;
    index.left(&slot.meta, here, out.arrival, keys.indexed());
    let carried = slot.meta.nested.is_some();
    let value = out.value;
    slot.keep_taken(Taken {
        token: out.token,
        arrival: out.arrival,
        value: Arc::clone(&value),
        keys,
    });
    Holding { value, carried }
}

/// The slot that holds a place's tokens, the key index that holds their
/// entries, and the place's id there: the place's own and this net's index,
/// or, for a window, its port's slot, index and id in the subnet.
///
/// The mutable half of [`slot_of`], over the places and the index alone, as
/// [`consume`] needs them.
#[inline]
fn resolve_mut<'a>(
    places: &'a mut [PlaceSlot],
    index: &'a mut KeyIndex,
    place: PlaceId,
) -> (&'a mut PlaceSlot, &'a mut KeyIndex, PlaceId) {
    let at = place.0 as usize;
    match places[at].meta.window {
        None => (&mut places[at], index, place),
        Some(window) => resolve_port(places, window),
    }
}

/// [`resolve_mut`]'s other branch, for a window, kept out of line.
#[cold]
fn resolve_port(
    places: &mut [PlaceSlot],
    window: Window,
) -> (&mut PlaceSlot, &mut KeyIndex, PlaceId) {
    let subnet = places[window.subnet.0 as usize]
        .subnet_net_mut()
        .expect("a window's subnet place holds its subnet, which no firing reads whole as another takes from it");
    (
        &mut subnet.places[window.port.0 as usize],
        &mut subnet.index,
        window.port,
    )
}

/// A firing launched with its transition function in hand, for this crate's
/// tests: what `launch`, [`Launched::run`] and [`Launched::start`] do that
/// `fire` does within one call.
#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::{self, ThreadId};
    use std::time::Duration;

    use crate::firing::{Completed, Launched};
    use crate::test_support::Waiting;
    use crate::{Lent, Net, NetBuilder, Param, TakeArc, ThreadUnavailable};

    fn no_thread(_: Box<dyn FnOnce() + Send>) -> io::Result<()> {
        Err(io::Error::other("no threads here"))
    }

    /// A `Launched` and a `Completed` are `Send`, whatever the transition,
    /// since `start` hands the `Completed` over from the transition
    /// function's thread: the function is `Send + Sync` and the inputs in
    /// flight are owned tokens. Checked when this compiles.
    #[test]
    fn a_launched_and_a_completed_can_cross_threads() {
        const fn assert_send<T: Send>() {}
        assert_send::<Launched>();
        assert_send::<Completed>();
    }

    /// `Launched::run` and `Launched::start` run a transition function
    /// where the net would: on a thread of its own, or on the caller's for
    /// an inline transition, `start` then running it within the call.
    #[test]
    fn a_firing_run_by_hand_runs_on_another_thread_unless_inline() {
        for inline in [false, true] {
            let seen: Arc<Mutex<Vec<ThreadId>>> = Arc::default();
            let saw = Arc::clone(&seen);
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            let out = b.place::<u32>("Out");
            b.seed(inbox, [1, 2]);
            let mut work = b.transition(
                "Work",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                move |n: Lent<u32>| {
                    saw.lock().unwrap().push(thread::current().id());
                    (n.pass_on(),)
                },
            );
            if inline {
                work.inline();
            }
            let work = work.id();
            let mut net = b.build().expect("one transition");

            let firing = net.launch_by_hand(work).unwrap();
            net.land(firing.run()).unwrap();

            let (done, came) = mpsc::channel();
            net.launch_by_hand(work).unwrap().start(move |completed| {
                done.send(completed).unwrap();
            });
            if inline {
                assert!(
                    came.try_recv().is_ok(),
                    "an inline function runs within `start`"
                );
            } else {
                net.land(came.recv().unwrap()).unwrap();
            }
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 2, "inline {inline}: each function ran");
            let here = thread::current().id();
            assert!(
                seen.iter().all(|id| (*id == here) == inline),
                "inline {inline}: {seen:?}"
            );
        }
    }

    /// A task its executor lets go of drops what `start` gave it in an
    /// order: the firing's head first, its mark lapsing with it, and then
    /// what delivers the result, which tells a wait to look. So the wait
    /// finds a firing its net can end.
    #[test]
    fn a_task_let_go_of_lets_its_mark_lapse_before_it_tells_a_wait() {
        use std::sync::Weak;

        use crate::transition::FlightMark;
        use crate::{FiringTask, Loan, Spawner};

        /// Says, as it is dropped, whether the firing's mark has lapsed.
        struct Looks(Weak<FlightMark>, mpsc::Sender<bool>);

        impl Drop for Looks {
            fn drop(&mut self) {
                let _ = self.1.send(self.0.strong_count() == 0);
            }
        }

        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        b.seed(inbox, [7]);
        let fetch = b
            .transition_async(
                "Fetch",
                (TakeArc::new(inbox).named("n"),),
                (),
                |n: Loan<u32>| async move { drop(n) },
            )
            .id();
        let mut net = b.build().unwrap();
        let tasks: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
        let keeps = Arc::clone(&tasks);
        net.set_spawner(Spawner::on_own_threads(move |task| {
            keeps.lock().unwrap().push(task);
            Ok(())
        }))
        .unwrap();

        let launched = net.launch_now(fetch, 0.0).unwrap();
        let (tell, told) = mpsc::channel();
        let looks = Looks(Arc::downgrade(&launched.mark), tell);
        launched.start(move |completed| {
            drop(looks);
            drop(completed);
        });
        let task = tasks.lock().unwrap().pop().expect("spawned");
        drop(task);
        assert_eq!(told.try_recv(), Ok(true), "the mark had lapsed");
    }

    /// The clone of a parameter a transition function gets is taken at the
    /// launch: here the parameter changes between the launch and the
    /// function's run, which keeps the value it was launched with; the next
    /// launch sees the new.
    #[test]
    fn the_clone_a_transition_function_gets_is_taken_at_launch() {
        let mut b = NetBuilder::new();
        let urls = b.place::<String>("Urls");
        let pages = b.place::<String>("Pages");
        b.seed(urls, [String::from("a"), String::from("b")]);
        b.param("site", String::from("first"));
        let fetch = b
            .transition(
                "Fetch",
                (
                    TakeArc::new(urls).named("urls"),
                    Param::<String>::named("site"),
                ),
                (pages.named("pages"),),
                |url: Lent<String>, site: String| (format!("{url}/{site}"),),
            )
            .id();
        let mut net = b.build().expect("a well-formed net");
        let pages_of = |net: &Net| -> Vec<String> {
            net.tokens(pages.id())
                .map(|(_, page)| page.downcast_ref::<String>().unwrap().clone())
                .collect()
        };

        let firing = net.launch_by_hand(fetch).expect("enabled");
        net.set_param("site", String::from("second"))
            .expect("registered");
        net.land(firing.run()).expect("in flight");
        assert_eq!(
            pages_of(&net),
            ["a/first"],
            "the firing kept the value it was launched with"
        );

        net.step_one().expect("a working function");
        assert_eq!(pages_of(&net), ["a/first", "b/second"]);
    }

    /// The real-time limit counts from the launch: a firing held before it
    /// runs is using its time, and one whose time is up before its thread
    /// calls the function never calls it, and abandons it, as one handed to
    /// its thread has begun.
    #[test]
    fn a_firing_held_before_it_runs_is_using_its_time() {
        let limit = Duration::from_millis(20);
        let started = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&started);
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
                    flag.store(true, Ordering::SeqCst);
                    (n.pass_on(),)
                },
            )
            .real_time_limit(limit)
            .id();
        let mut net = b.build().expect("one transition");

        let firing = net.launch_by_hand(work).unwrap();
        assert!(firing.watch.time_left() > Duration::ZERO);
        // The test holds the firing while its limit passes: nothing else
        // runs it meanwhile, so the sleep only lets the time go by.
        thread::sleep(limit * 2);
        assert_eq!(firing.watch.time_left(), Duration::ZERO);
        let completed = firing.run();
        assert!(!completed.succeeded());
        assert!(
            !started.load(Ordering::SeqCst),
            "its time was up: not started"
        );
        let failed = match crate::NetError::from(net.land(completed).expect_err("out of time")) {
            crate::NetError::FiringFailed(failed) => failed,
            other => panic!("{other}"),
        };
        assert_eq!(
            failed
                .error
                .downcast_ref::<crate::TimedOut>()
                .map(|out| out.limit),
            Some(limit)
        );
        assert_eq!(
            failed.error.to_string(),
            "firing 1 of transition \"Work\" ran out of its real_time_limit of 0.02 s: \
             its function, abandoned, has not returned, and no net launches beside it until \
             it returns"
        );
        assert_eq!(
            net.abandoned().len(),
            1,
            "handed to its thread, it had begun"
        );
        assert!(!started.load(Ordering::SeqCst), "never called");
        assert_eq!(net.count(inbox.id()), 1);
    }

    /// Where no thread can be had for a transition function that is not
    /// inline, the launch is refused before it takes anything: no token
    /// moves, no firing is made, no id is spent and nothing is logged or
    /// counted.
    #[test]
    fn without_a_thread_a_launch_takes_nothing_and_spends_no_id() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [7]);
        let away = b
            .transition(
                "Away",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let here = b
            .transition(
                "Here",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .inline()
            .id();
        let mut net = b.build().unwrap();
        net.set_thread_starter(no_thread);
        let (counts, next, version) = (net.counts(), net.next_firing_id(), net.state_counter());

        let crate::firing::Unseated::Thread(refused) =
            net.launch_now(away, 0.0).expect_err("no thread")
        else {
            panic!("refused for want of a thread");
        };
        assert_eq!(
            (
                refused.transition,
                refused.name.as_str(),
                refused.reason.as_str()
            ),
            (away, "Away", "no threads here")
        );
        assert_eq!(net.count(inbox.id()), 1, "the token stayed");
        assert!(net.in_flight().is_empty());
        assert_eq!(
            (net.counts(), net.next_firing_id()),
            (counts, next),
            "nothing counted, no id spent"
        );
        assert_eq!(net.state_counter(), version, "nothing logged");
        assert!(matches!(
            crate::NetError::from(refused.clone()),
            crate::NetError::ThreadUnavailable(ThreadUnavailable { .. })
        ));

        // An inline transition needs no thread.
        let firing = net.launch_now(here, 0.0).expect("inline");
        net.land(firing.run()).unwrap();
        assert_eq!(net.count(out.id()), 1);
    }
}
