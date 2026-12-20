//! The firing cycle (PROTOCOL.md §6.3): `fire`, `step` and a press that
//! fires launch through the library's own calls and are answered at
//! launch, or, with `wait`, once what they launched has ended; a transition
//! function's return lands its firing; a running net fires one transition
//! at a time.

use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroUsize};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use petritype::{Firing, FiringId, Launch, Net, NetError, NetId, Outcome, Reservation};

use crate::errors::{CoreError, code_of};
use crate::protocol::{ErrorCode, Fired, FiringStatus, Firings, Notification};
use crate::registry::Hosting;
use crate::time::iso8601;
use crate::translate;

use super::address::{Found, Target, descend, descend_mut, inner_address};
use super::args::{Args, flag, optional, optional_string, u64_arg};
use super::clock::next_due_of;
use super::dispatch::Method;
use super::events::AfterLaunch;
use super::room::{Room, fits_beside, share};
use super::{
    Loaded, Outgoing, Owner, RpcError, Waiting, lock, panic_message, path_text, push, respond,
};

/// A launching call that launched nothing: the answer that says why, and,
/// for a run that meets it, the word its `execution_stopped` gives.
pub(super) struct Refusal {
    pub(super) answer: RpcError,
    error_type: &'static str,
}

/// A firing inside a net within the loaded one that an unnamed `fire`
/// launched, and the real time the loaded net's source had passed then:
/// how long it took is counted from here.
pub(super) type InnerStart = Option<((NetId, FiringId), Duration)>;

impl Owner {
    /// How every launch on the loaded net is made: judged against the
    /// capacity in threads `load` stated, and never waited for here.
    pub(super) fn launch(&self) -> Launch {
        Launch {
            threads: NonZeroUsize::new(self.loaded_ref().room.threads() as usize),
            wait: false,
        }
    }

    /// `fire {transition?, wait?}` (PROTOCOL.md §6.3): the transition named,
    /// or the net's choice, one deep step, answered at launch, or with
    /// `wait` once it has ended.
    pub(super) fn fire(
        &mut self,
        id: &str,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let wait = flag(args, "wait")?;
        let fired = match optional_string(args, "transition")? {
            Some(name) => {
                let act = format!("firing {name:?} by name");
                let transition = self
                    .loaded_ref()
                    .net
                    .transition_named(name)
                    .ok_or_else(|| {
                        RpcError::new(
                            ErrorCode::UnknownTransition,
                            format!("{act} is refused: the net has no transition {name:?}"),
                        )
                    })?;
                let launch = self.launch();
                let called = self.call(out, |net| net.fire_with(transition, launch));
                self.launched(&act, called)?
            }
            None => self
                .fire_choice("a firing", out)
                .map_err(|refusal| refusal.answer)?,
        };
        self.answer(id, fired.into_iter().collect(), wait, out);
        Ok(())
    }

    /// `step {wait?}` (PROTOCOL.md §6.3): a maximal step of the loaded net's
    /// own transitions, answered at launch, or with `wait` once each firing
    /// it launched has ended.
    pub(super) fn step(
        &mut self,
        id: &str,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let wait = flag(args, "wait")?;
        let launch = self.launch();
        let called = self.call(out, |net| net.step_with(launch));
        let firings = self.launched("a step", called)?;
        self.answer(id, firings, wait, out);
        Ok(())
    }

    /// `launch {transition | firing, value?, wait?, path?, nested_id?}`
    /// (PROTOCOL.md §6.3, §12.3): the oldest reservation of the transition
    /// named, or the firing named, launched with `value`, a boolean, a
    /// number or a string, or none. Answered at launch as a named `fire`
    /// is, or with `wait` once the firing has ended. A `value` of those
    /// kinds, or `invalid_params`; the reservation named as
    /// [`reservation_named`](Owner::reservation_named) has it. Any other
    /// refusal is a named `fire`'s, the reservation left standing: a
    /// transition switched off is `not_enabled`.
    ///
    /// Addressed as `inject` is, it launches in that net inside
    /// ([`launch_inside`](Owner::launch_inside)).
    pub(super) fn launch_request(
        &mut self,
        id: &str,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let wait = flag(args, "wait")?;
        let value = translate::launch_value(optional(args, "value"))
            .map_err(|message| RpcError::new(ErrorCode::InvalidParams, message))?;
        let (reservation, found, act) = self.reservation_named(args, Method::Launch)?;
        let launch = self.launch();
        let Some(found) = found else {
            let called = self.call(out, |net| net.launch_with(reservation, value, launch));
            let fired = self.launched(&act, called)?;
            self.answer(id, vec![fired], wait, out);
            return Ok(());
        };
        self.launch_inside(id, &found, (reservation, value, launch), &act, out)
    }

    /// `cancel {transition | firing, path?, nested_id?}` (PROTOCOL.md
    /// §6.3, §12.3): the oldest reservation of the transition named, or the
    /// firing named, failed as cancelled, whether its transition is
    /// switched on or off. Answered as a `launch` is, the firing listed
    /// with its end; it never waits. The reservation is named as
    /// [`reservation_named`](Owner::reservation_named) has it, and a cancel
    /// is refused for nothing else.
    ///
    /// Addressed as `inject` is, it cancels in that net inside
    /// ([`cancel_inside`](Owner::cancel_inside)).
    pub(super) fn cancel_request(
        &mut self,
        id: &str,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let (reservation, found, act) = self.reservation_named(args, Method::Cancel)?;
        let Some(found) = found else {
            let called = self.call(out, |net| net.cancel(reservation));
            let cancelled = self.launched(&act, called)?;
            self.answer(id, vec![cancelled], false, out);
            return Ok(());
        };
        self.cancel_inside(id, &found, reservation, &act, out)
    }

    /// The reservation a `launch` or a `cancel` names, `method` being
    /// which, with the net inside it is addressed to, `None` for the loaded
    /// net, and the act a refusal names. Exactly one of `transition` and
    /// `firing`, or `invalid_params`; an address that names no live net is
    /// refused as an `inject`'s is, and `held_by_firing` while a firing
    /// holds that net; a transition that net does not have is
    /// `unknown_transition`. A firing named is looked for by the library.
    fn reservation_named(
        &mut self,
        args: &Args,
        method: Method,
    ) -> Result<(Reservation, Option<Found>, String), RpcError> {
        let verb = if method == Method::Cancel {
            "cancelling"
        } else {
            "launching"
        };
        let named = optional_string(args, "transition")?;
        let number = u64_arg(args, "firing")?;
        if named.is_some() == number.is_some() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{} names a \"transition\" or a \"firing\", exactly one",
                    method.name()
                ),
            ));
        }
        let found = match self.target(args, method)? {
            Target::Outer => None,
            Target::Inner(found) => Some(found),
        };
        let loaded = self.loaded_ref();
        let net = match &found {
            None => &loaded.net,
            Some(found) => descend(&loaded.net, &found.levels).ok_or_else(|| {
                RpcError::new(
                    ErrorCode::UnknownNet,
                    format!("no live inner net at {}", path_text(&found.path)),
                )
            })?,
        };
        let (reservation, act) = match (named, number) {
            (Some(name), _) => {
                let act = format!("{verb} {name:?}");
                let transition = net.transition_named(name).ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::UnknownTransition,
                        format!("{act} is refused: the net has no transition {name:?}"),
                    )
                })?;
                (Reservation::Oldest(transition), act)
            }
            (None, Some(number)) => (
                Reservation::Firing(FiringId::new(number)),
                format!("{verb} firing {number}"),
            ),
            (None, None) => unreachable!("exactly one, as just checked"),
        };
        Ok((reservation, found, act))
    }

    /// A `launch` in the net inside `found` names, reached through the
    /// library's scopes as an `inject` is, so that the program's way of
    /// launching there is the runner's (PROTOCOL.md §12.3). The firing is
    /// told as an unnamed `fire` tells a firing inside: its `launched`, the
    /// `enabled`s the launch left, and its end, for it runs and lands
    /// within the request, since no call of the loaded net lands a firing
    /// of a net inside it. The answer is about that net, as an `inject`'s
    /// is: its version, `path` and `nested_id`, the firing listed with its
    /// end. The capacity in threads is the loaded tree's: the library
    /// judges a launch made in a net inside against the functions running
    /// on threads in that net and the nets inside it, so the runner first
    /// counts the functions running on threads anywhere in the tree
    /// ([`waits_in_tree`]), and refuses as a named `fire` is refused for
    /// want of a thread, the reservation standing.
    fn launch_inside(
        &mut self,
        id: &str,
        found: &Found,
        (reservation, value, launch): (Reservation, petritype::control::Value, Launch),
        act: &str,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        self.mirror_running();
        let loaded = self.loaded_ref();
        let began = loaded.net.real_time().elapsed();
        let (threads, in_use) = (loaded.room.threads(), loaded.net.threads_in_use());
        let net = &mut self.loaded_mut().net;
        let called = catch_unwind(AssertUnwindSafe(|| {
            descend_mut(net, &found.levels, |inner| {
                match waits_in_tree(inner, reservation, threads, &in_use) {
                    Some(name) => Err(name),
                    None => Ok(inner.launch_with(reservation, value, launch)),
                }
            })
        }));
        let no_net = || {
            RpcError::new(
                ErrorCode::UnknownNet,
                format!("no live inner net at {}", path_text(&found.path)),
            )
        };
        let firing = match called {
            Ok(Some(Ok(Ok(firing)))) => firing,
            Ok(Some(Err(name))) => {
                self.tell_now(None, None, out);
                return Err(no_thread_in_tree(act, &name, threads, &in_use));
            }
            Ok(Some(Ok(Err(error)))) => {
                self.tell_now(None, None, out);
                return Err(self.refusal(act, &error).answer);
            }
            Ok(None) => {
                self.tell_now(None, None, out);
                return Err(no_net());
            }
            Err(panic) => {
                self.tell_now(None, None, out);
                return Err(panicked(act, panic.as_ref()).answer);
            }
        };
        let key = (firing.net(), firing.id());
        // The entries as the launch left them, for the `enabled`s told
        // after its `launched`, and what the heartbeat reads while the
        // transition function runs; an inline function has landed already.
        let after = firing.outcome().is_none().then(|| {
            let Loaded {
                net,
                names,
                inner,
                seats,
                room,
                ..
            } = self.loaded.as_ref().expect("a launch needs a net");
            let per_thread = super::address::find(net, |each| each.id() == firing.net())
                .and_then(|(_, inner)| share(inner, firing.transition()));
            let room = at_launch(room, net, key, per_thread);
            *lock(&self.status) = in_flight_now(net, names, inner);
            AfterLaunch::take(
                net,
                names,
                seats,
                inner,
                Some((firing.net(), firing.id())),
                &room,
            )
        });
        if after.is_some() {
            let net = &mut self.loaded_mut().net;
            let landed = catch_unwind(AssertUnwindSafe(|| {
                descend_mut(net, &found.levels, |inner| {
                    inner.wait(std::slice::from_ref(&firing)).map(drop)
                })
            }));
            if let Err(panic) = landed {
                self.tell_now(after.as_ref(), Some((key, began)), out);
                return Err(panicked(act, panic.as_ref()).answer);
            }
        }
        self.tell_now(after.as_ref(), Some((key, began)), out);
        let loaded = self.loaded_ref();
        let name = loaded.inner.get(&firing.net()).map_or_else(
            || firing.transition().to_string(),
            |record| record.names.transition(firing.transition()),
        );
        let answer = Firings {
            firings: vec![loaded.fired(key, &name)],
            reserved: None,
            marking_version: loaded
                .inner
                .get(&found.nested_id)
                .map_or(0, |inner| inner.marking_version),
            running: loaded.running,
            path: Some(found.path.clone()),
            nested_id: Some(found.nested_id.to_string()),
        };
        respond(out, id, answer);
        Ok(())
    }

    /// A `cancel` in the net inside `found` names, reached through the
    /// library's scopes as a `launch` there is (PROTOCOL.md §12.3): the
    /// firing's `failed` told inside `nested` lines, and the answer about
    /// that net, as a `launch`'s there is, the firing listed with its end.
    fn cancel_inside(
        &mut self,
        id: &str,
        found: &Found,
        reservation: Reservation,
        act: &str,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let net = &mut self.loaded_mut().net;
        let called = catch_unwind(AssertUnwindSafe(|| {
            descend_mut(net, &found.levels, |inner| inner.cancel(reservation))
        }));
        self.tell_now(None, None, out);
        let firing = match called {
            Ok(Some(Ok(firing))) => firing,
            Ok(Some(Err(error))) => return Err(self.refusal(act, &error).answer),
            Ok(None) => {
                return Err(RpcError::new(
                    ErrorCode::UnknownNet,
                    format!("no live inner net at {}", path_text(&found.path)),
                ));
            }
            Err(panic) => return Err(panicked(act, panic.as_ref()).answer),
        };
        let loaded = self.loaded_ref();
        let name = loaded.inner.get(&firing.net()).map_or_else(
            || firing.transition().to_string(),
            |record| record.names.transition(firing.transition()),
        );
        let answer = Firings {
            firings: vec![loaded.fired((firing.net(), firing.id()), &name)],
            reserved: None,
            marking_version: loaded
                .inner
                .get(&found.nested_id)
                .map_or(0, |inner| inner.marking_version),
            running: loaded.running,
            path: Some(found.path.clone()),
            nested_id: Some(found.nested_id.to_string()),
        };
        respond(out, id, answer);
        Ok(())
    }

    /// Calls the loaded net with `call`, a call that may launch, and tells
    /// what it did, what it landed first included, whatever it came to. A
    /// panic of the net's own code is caught and handed back.
    pub(super) fn call<R>(
        &mut self,
        out: &mut Vec<Outgoing>,
        call: impl FnOnce(&mut Net) -> R,
    ) -> std::thread::Result<R> {
        let net = &mut self.loaded_mut().net;
        let called = catch_unwind(AssertUnwindSafe(|| call(net)));
        self.tell_now(None, None, out);
        called
    }

    /// What a launching call came to, as a request is answered: what it
    /// launched, or the refusal, `act` naming what was refused.
    fn launched<R>(
        &self,
        act: &str,
        called: std::thread::Result<Result<R, NetError>>,
    ) -> Result<R, RpcError> {
        match called {
            Ok(Ok(made)) => Ok(made),
            Ok(Err(error)) => Err(self.refusal(act, &error).answer),
            Err(panic) => Err(panicked(act, panic.as_ref()).answer),
        }
    }

    /// The answer to a launch `act` that the net refused with `error`
    /// (PROTOCOL.md §6.3): its code, and the library's words after what was
    /// refused; a failure before any launch is `net_function_failed`.
    pub(super) fn refusal(&self, act: &str, error: &NetError) -> Refusal {
        let code = code_of(CoreError::Net(error));
        let (text, error_type) = match error {
            NetError::SelectionFailed(failed) => {
                (self.loaded_ref().selection_text(failed), "selection")
            }
            NetError::NotReserved(refused) => {
                (self.loaded_ref().not_reserved_text(refused), "error")
            }
            NetError::NotDue(refused) if refused.net == self.loaded_ref().net.id() => {
                (self.loaded_ref().not_due_text(refused), "error")
            }
            other => (other.to_string(), "error"),
        };
        let message = if code == ErrorCode::NetFunctionFailed {
            format!("{act} met an error before any launch: {text}")
        } else {
            format!("{act} is refused: {text}")
        };
        Refusal {
            answer: RpcError::new(code, message),
            error_type,
        }
    }

    /// An unnamed `fire` of the loaded net, one deep step (PROTOCOL.md
    /// §12.3), `act` naming it in a refusal: the firing launched, or `None`
    /// when nothing could launch. Where the turn falls to a net inside, the
    /// sets the launch left are taken just before that transition function
    /// runs, to be told after its `launched`, and the heartbeat reads the
    /// tree as that launch left it while the function runs within the call.
    pub(super) fn fire_choice(
        &mut self,
        act: &str,
        out: &mut Vec<Outgoing>,
    ) -> Result<Option<Firing>, Refusal> {
        self.mirror_running();
        let launch = self.launch();
        let status = &self.status;
        let Loaded {
            net,
            names,
            inner,
            seats,
            room,
            ..
        } = self.loaded.as_mut().expect("a firing needs a net");
        let mut after = None;
        let mut started: InnerStart = None;
        let called = catch_unwind(AssertUnwindSafe(|| {
            net.fire_choice_with(launch, |firing, outer| {
                let key = (firing.net(), firing.id());
                let per_thread = super::address::find(outer, |net| net.id() == firing.net())
                    .and_then(|(_, inner)| share(inner, firing.transition()));
                let room = at_launch(room, outer, key, per_thread);
                after = Some(AfterLaunch::take(
                    outer,
                    names,
                    seats,
                    inner,
                    Some((firing.net(), firing.id())),
                    &room,
                ));
                *lock(status) = in_flight_now(outer, names, inner);
                started = Some((key, outer.real_time().elapsed()));
            })
        }));
        self.tell_now(after.as_ref(), started, out);
        match called {
            Ok(Ok(fired)) => Ok(fired),
            Ok(Err(error)) => Err(self.refusal(act, &error)),
            Err(panic) => Err(panicked(act, panic.as_ref())),
        }
    }

    /// Answers request `id`, which launched or reserved `firings`, in the
    /// order chosen: at once, or with `wait` once each it launched has
    /// ended, when it has not yet. A reserved firing is listed apart, under
    /// `reserved`, and never waited for (PROTOCOL.md §6.3).
    pub(super) fn answer(
        &mut self,
        id: &str,
        firings: Vec<Firing>,
        wait: bool,
        out: &mut Vec<Outgoing>,
    ) {
        let loaded = self.loaded_mut();
        let name = |firing: &Firing| {
            if firing.net() == loaded.net.id() {
                loaded.names.transition(firing.transition())
            } else {
                loaded.inner.get(&firing.net()).map_or_else(
                    || firing.transition().to_string(),
                    |record| record.names.transition(firing.transition()),
                )
            }
        };
        let (reserved, launched): (Vec<&Firing>, Vec<&Firing>) =
            firings.iter().partition(|firing| firing.is_reserved());
        let launched = launched
            .into_iter()
            .map(|firing| ((firing.net(), firing.id()), name(firing)))
            .collect();
        // A reservation has not ended, so no `landed` or `failed` carries
        // its address: a reservation in a net inside is given its own.
        let reserved = reserved
            .into_iter()
            .map(|firing| {
                let address = (firing.net() != loaded.net.id())
                    .then(|| {
                        inner_address(
                            &loaded.names,
                            &loaded.inner,
                            firing.path(),
                            firing.nested_ids(),
                        )
                    })
                    .flatten();
                ((firing.net(), firing.id()), name(firing), address)
            })
            .collect();
        loaded.waits.push(Waiting {
            id: id.to_owned(),
            firings: launched,
            reserved,
            wait,
        });
        self.answer_waits(out);
    }

    /// Writes the answer of each request that waits and whose firings have
    /// all ended, in arrival order, and that of each that does not wait.
    pub(super) fn answer_waits(&mut self, out: &mut Vec<Outgoing>) {
        let marking_version = self.marking_version;
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        // A firing between tries is waited for through its tries on a clock
        // that moves, and answered as it stands on one that stands still, as
        // the Python runner does (PROTOCOL.md §6.3).
        let net = &loaded.net;
        let still = net.clock_rate() == Some(0.0);
        let between = |key: &(NetId, petritype::FiringId)| {
            let firings = if key.0 == net.id() {
                net.firings_between_tries()
            } else {
                super::address::find(net, |each| each.id() == key.0)
                    .map(|(_, inner)| inner.firings_between_tries())
                    .unwrap_or_default()
            };
            firings.iter().any(|each| each.firing == key.1)
        };
        let ended = |key: &(NetId, petritype::FiringId)| {
            loaded.ends.contains_key(key) || (still && between(key))
        };
        let mut ready = Vec::new();
        for each in std::mem::take(&mut loaded.waits) {
            if !each.wait || each.firings.iter().all(|(key, _)| ended(key)) {
                ready.push(each);
            } else {
                loaded.waits.push(each);
            }
        }
        self.respond_ready(ready, marking_version, out);
    }

    /// Answers each of `ready`, as [`answer_waits`](Owner::answer_waits)
    /// found it.
    fn respond_ready(
        &mut self,
        ready: Vec<super::Waiting>,
        marking_version: u64,
        out: &mut Vec<Outgoing>,
    ) {
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        for each in ready {
            let firings = each
                .firings
                .iter()
                .map(|(key, name)| loaded.fired(*key, name))
                .collect();
            let reserved: Vec<Fired> = each
                .reserved
                .iter()
                .map(|(key, name, address)| loaded.fired_reserved(*key, name, address.as_ref()))
                .collect();
            respond(
                out,
                &each.id,
                Firings {
                    firings,
                    reserved: (!reserved.is_empty()).then_some(reserved),
                    marking_version,
                    running: loaded.running,
                    path: None,
                    nested_id: None,
                },
            );
        }
    }

    /// Lands every firing whose transition function has returned, fails
    /// every one whose time is up and launches the tries due, in the loaded
    /// net and in every net inside it with a firing in flight or between
    /// tries, and tells what that changed ([`Net::catch_up_deep`]): a
    /// function the engine abandoned that returned among it.
    pub(super) fn catch_up(&mut self, out: &mut Vec<Outgoing>) {
        if self.hosted || self.loaded.is_none() {
            return;
        }
        let net = &mut self.loaded_mut().net;
        let caught = catch_unwind(AssertUnwindSafe(|| net.catch_up_deep()));
        self.tell_now(None, None, out);
        if let Err(panic) = caught {
            eprintln!(
                "petritype-runner: the net's own code panicked landing a firing: {}",
                panic_message(panic.as_ref())
            );
            if self.loaded_ref().running {
                self.stop_on(
                    "panic",
                    format!(
                        "the net's own code panicked landing a firing: {}",
                        panic_message(panic.as_ref())
                    ),
                    out,
                );
            }
        }
    }

    /// Keeps a running net going (PROTOCOL.md §6.3): once the run's own
    /// last firing has ended, the next turn, an unnamed `fire`. The run
    /// stops on the failure of any firing in its tree told while it runs, a
    /// cancel excepted, whoever launched it, the first told
    /// ([`stop_on_told`](Owner::stop_on_told)); on a refusal or a failing
    /// choice it meets itself; on a clock that moves, once the turn that
    /// begins as the clock reads its `until` has ended, or at once where
    /// that turn fires nothing; and, with nothing it could launch and
    /// nothing in flight, as [`at_rest`](Owner::at_rest) says. With nothing
    /// to launch and something in flight, it waits for a landing. A turn
    /// that ended within its call, inline or inside, or an advance of the
    /// clock, asks for a tick before the next
    /// ([`wants_tick`](Owner::wants_tick)).
    pub(super) fn drive(&mut self, out: &mut Vec<Outgoing>) {
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        // A hosted net is the host program's to fire, running or not.
        if self.hosted || !loaded.running {
            return;
        }
        if self.stop_on_told(None, out) {
            return;
        }
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        // A turn between tries is followed by the next at once, as one
        // reserved is: it holds no thread, and its next try launches in a
        // call that finds it due.
        if loaded
            .turn
            .as_ref()
            .is_some_and(petritype::Firing::is_between_tries)
        {
            loaded.turn = None;
        }
        if let Some(turn) = &loaded.turn {
            let Some(outcome) = turn.outcome().cloned() else {
                return;
            };
            loaded.turn = None;
            // A failure that switched its transition off stops no run.
            if let Outcome::Failed(failed) = outcome
                && !failed.switched_off
            {
                self.stop_on_failure(&failed, out);
                return;
            }
        }
        if self.poke {
            return;
        }
        // A turn launches the tries due in every net of the tree first, as
        // a wake does, whatever place holds the net and whether a step
        // enters it.
        if loaded.net.in_flight_summary().between_tries > 0 {
            self.catch_up(out);
            if self.stop_on_told(None, out) {
                return;
            }
        }
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        // On a clock that moves, the turn that begins once the clock reads
        // `until` is the run's last, as the library's round at `until` is:
        // the run stops once it has ended, or at once where it fires
        // nothing.
        let net = &loaded.net;
        let at_until = loaded
            .until
            .is_some_and(|until| net.clock_rate() != Some(0.0) && net.now() >= until);
        if at_until && loaded.until_turn {
            self.stop_for("until_reached", None, out);
            return;
        }
        let continuous = self.nets[loaded.entry].hosting == Hosting::Continuous;
        // A function the engine abandoned keeps the tree from launching: the
        // run stops on one whose transition is not switched off when its
        // firing fails, naming it, and waits for the return of each that
        // is, which wakes the runner.
        if let Some(refused) = net.function_ending_runs() {
            let refusal = self.refusal(
                "the run's next firing",
                &petritype::NetError::FunctionStillRunning(refused),
            );
            self.stop_on(refusal.error_type, refusal.answer.message, out);
            return;
        }
        if net.function_still_running().is_some() {
            if at_until {
                self.stop_for("until_reached", None, out);
            }
            return;
        }
        match self.fire_choice("the run's next firing", out) {
            Ok(Some(firing)) => {
                let loaded = self.loaded_mut();
                loaded.idle = false;
                loaded.until_turn = at_until;
                match firing.outcome() {
                    // A reservation is not waited for (PROTOCOL.md §6.3),
                    // nor a firing between tries: the next turn comes as
                    // after one that ended.
                    None if firing.is_reserved() || firing.is_between_tries() => {
                        self.poke = true;
                    }
                    None => self.loaded_mut().turn = Some(firing.clone()),
                    Some(Outcome::Failed(failed)) if !failed.switched_off => {
                        let failed = failed.clone();
                        if !self.stop_on_told(Some(&firing), out) {
                            self.stop_on_failure(&failed, out);
                        }
                    }
                    Some(_) => self.poke = true,
                }
                // A failure the turn's call met, landing what had returned
                // before it launched, stops the run now.
                if self.loaded_ref().running {
                    self.stop_on_told(Some(&firing), out);
                }
            }
            Ok(None) if at_until => self.stop_for("until_reached", None, out),
            Ok(None) => {
                // A firing between tries is in flight no longer.
                if self
                    .loaded_ref()
                    .flights
                    .iter()
                    .all(|flight| flight.between)
                {
                    self.at_rest(continuous, out);
                }
            }
            Err(refusal) => self.stop_on(refusal.error_type, refusal.answer.message, out),
        }
    }

    /// Stops a running net on the first failure told in its tree while it
    /// ran, a cancel excepted, whoever launched the firing (PROTOCOL.md
    /// §6.3), if there was one: true when it stopped. The run's own firing,
    /// `own` or its turn, stops it as [`stop_on_failure`] says; any other
    /// with the words its `failed` was told with. Either way `error_type`
    /// is `"error"`. A turn that has ended is let go of, so that a later
    /// `start` does not stop on it.
    ///
    /// [`stop_on_failure`]: Owner::stop_on_failure
    fn stop_on_told(&mut self, own: Option<&petritype::Firing>, out: &mut Vec<Outgoing>) -> bool {
        let loaded = self.loaded_mut();
        let Some((key, words)) = loaded.failed_while_running.take() else {
            return false;
        };
        let failed = own
            .or(loaded.turn.as_ref())
            .filter(|firing| (firing.net(), firing.id()) == key)
            .and_then(petritype::Firing::outcome)
            .and_then(Outcome::failure)
            .cloned();
        if loaded
            .turn
            .as_ref()
            .is_some_and(|turn| turn.outcome().is_some())
        {
            loaded.turn = None;
        }
        match failed {
            Some(failed) => self.stop_on_failure(&failed, out),
            None => self.stop_on("error", words, out),
        }
        true
    }

    /// Stops a run whose own firing failed, saying how, in the words its
    /// `failed` was told with, with `error_type` `"error"` whatever it
    /// failed with, a panic among them, as PROTOCOL.md §6.3 says of a
    /// firing that fails and as for one another call found failed
    /// ([`stop_on_told`](Owner::stop_on_told)).
    fn stop_on_failure(&mut self, failed: &petritype::FiringFailed, out: &mut Vec<Outgoing>) {
        let key = (failed_net(failed, self.loaded_ref()), failed.firing);
        let message = match self.loaded_ref().ends.get(&key).map(|end| &end.how) {
            Some(Err((_, error))) => error.clone(),
            _ => failed.error_text(),
        };
        self.stop_on("error", message, out);
    }

    /// Stops a run that could not go on, with `execution_stopped`, reason
    /// `transition_failed`, and `error_type` and `message` saying why.
    pub(super) fn stop_on(&mut self, error_type: &str, message: String, out: &mut Vec<Outgoing>) {
        self.halt();
        push(
            out,
            Notification::ExecutionStopped {
                reason: "transition_failed".into(),
                error_type: Some(error_type.into()),
                message: Some(message),
                next_due: None,
                marking_version: self.marking_version,
                running: false,
            },
        );
    }

    /// Stops a run that came to rest, or to its `until`, with
    /// `execution_stopped` and `reason`, carrying `next_due` when given.
    fn stop_for(&mut self, reason: &str, next_due: Option<String>, out: &mut Vec<Outgoing>) {
        self.halt();
        push(
            out,
            Notification::ExecutionStopped {
                reason: reason.into(),
                error_type: None,
                message: None,
                next_due,
                marking_version: self.marking_version,
                running: false,
            },
        );
    }

    /// The loaded net no longer runs, and its run's `until` and a failure
    /// it had yet to stop on go with it.
    fn halt(&mut self) {
        let loaded = self.loaded_mut();
        loaded.running = false;
        loaded.until = None;
        loaded.until_turn = false;
        loaded.failed_while_running = None;
    }

    /// A running net found nothing to launch and nothing in flight.
    ///
    /// Given `until`, on a clock that stands still, the run advances the
    /// clock, as the library's run does: to the next thing due, where that
    /// is at or before `until`, and goes on with a tick, or else to `until`,
    /// and stops, `until_reached`; an advance refused, for something due
    /// that has not happened, stops it, `waiting_for_clock`. Each advance is
    /// told by its `clock` and `enabled` first. On a clock that moves, short
    /// of `until`, the run goes on, its timer set for the next thing due or
    /// `until` ([`wake_in`](Owner::wake_in)), a `"24/7"` net idling meanwhile
    /// unless it waits for the clock.
    ///
    /// Without `until`, a net that waits for the clock as
    /// [`Net::waiting`](petritype::Net::waiting) says, for a timed
    /// transition or for a try or the deadline of a firing between tries,
    /// wherever the library's run wakes for one, on a clock that
    /// moves, goes on and does not idle; on one that stands still, a
    /// `"24/7"` net idles and any other stops, `waiting_for_clock`. Otherwise
    /// a `"24/7"` net idles and any other stops, `waiting_for_launch` while
    /// a firing in its tree is reserved and `no_enabled_transitions` else.
    /// An `idle` and a stop for the clock carry `next_due`.
    fn at_rest(&mut self, continuous: bool, out: &mut Vec<Outgoing>) {
        let loaded = self.loaded_ref();
        let net = &loaded.net;
        let still = net.clock_rate() == Some(0.0);
        let next_due = catch_unwind(AssertUnwindSafe(|| net.next_due()))
            .ok()
            .flatten();
        let reserved = net.in_flight_summary().reserved > 0;
        // The words go on after the head where a firing between tries waits
        // for its switch as well (`Net::waiting`).
        let waits_for_clock = !reserved
            && catch_unwind(AssertUnwindSafe(|| net.waiting()))
                .ok()
                .flatten()
                .is_some_and(|words| words.starts_with(petritype::WAITS_FOR_CLOCK));
        if let Some(until) = loaded.until {
            if !still {
                if continuous && !waits_for_clock {
                    self.idle(next_due, out);
                }
                return;
            }
            let net = &mut self.loaded_mut().net;
            let before = net.now();
            let advanced = match next_due {
                Some(due) if due <= until => net.advance().map(|_| true),
                _ if before < until => net.advance_to(until).map(|_| false),
                _ => Ok(false),
            };
            match advanced {
                Ok(goes_on) => {
                    if self.loaded_ref().net.now() != before {
                        self.tell_advanced(out);
                    }
                    if goes_on {
                        self.poke = true;
                    } else {
                        self.stop_for("until_reached", None, out);
                    }
                }
                Err(_) => {
                    let next_due = next_due_of(&self.loaded_ref().net);
                    self.stop_for("waiting_for_clock", next_due, out);
                }
            }
            return;
        }
        if waits_for_clock && !still {
            return;
        }
        if continuous {
            self.idle(next_due, out);
            return;
        }
        let reason = if reserved {
            "waiting_for_launch"
        } else if waits_for_clock {
            "waiting_for_clock"
        } else {
            "no_enabled_transitions"
        };
        let next_due = (reason == "waiting_for_clock")
            .then(|| next_due.map(iso8601))
            .flatten();
        self.stop_for(reason, next_due, out);
    }

    /// `idle`, once per idle spell, with the next time anything is due.
    fn idle(&mut self, next_due: Option<petritype::SystemTime>, out: &mut Vec<Outgoing>) {
        if self.loaded_ref().idle {
            return;
        }
        let loaded = self.loaded_mut();
        loaded.idle = true;
        let now = loaded.net.now();
        push(
            out,
            Notification::Idle {
                idle_since: iso8601(now),
                next_due: next_due.map(iso8601),
                marking_version: self.marking_version,
                running: true,
            },
        );
    }

    /// Reads, for the heartbeat, what is in flight in the loaded net's tree
    /// ([`in_flight_now`]); all nothing while no net is loaded. A hosted
    /// net's heartbeat is the host program's ([`Host::heartbeat`]).
    ///
    /// [`Host::heartbeat`]: crate::Host::heartbeat
    pub(super) fn read_in_flight(&self) {
        if self.hosted {
            return;
        }
        *lock(&self.status) = self.in_flight_now();
    }

    /// What is in flight in the loaded net's tree, as the heartbeat tells
    /// it ([`in_flight_now`]); all nothing while no net is loaded.
    pub(crate) fn in_flight_now(&self) -> super::InFlightNow {
        self.loaded
            .as_ref()
            .map_or_else(Default::default, |loaded| {
                in_flight_now(&loaded.net, &loaded.names, &loaded.inner)
            })
    }
}

/// What is in flight in the tree of the loaded net `outer`, as the library
/// reads it ([`Net::in_flight_summary`]), with the firing launched earliest
/// named on the wire: its transition by the name its net gives it, from
/// `names`, the loaded net's, or the record `inner` keeps of a net inside,
/// and its net's address when that is not the loaded net.
pub(super) fn in_flight_now(
    outer: &Net,
    names: &crate::translate::Names,
    inner: &std::collections::HashMap<NetId, super::Inner>,
) -> super::InFlightNow {
    let summary = outer.in_flight_summary();
    let longest = summary.longest.map(|longest| {
        let transition = match longest.nested_ids.last() {
            None => names.transition(longest.transition),
            Some(id) => inner.get(id).map_or_else(
                || {
                    super::address::find(outer, |net| net.id() == *id)
                        .and_then(|(_, net)| {
                            net.transitions()
                                .nth(longest.transition.index() as usize)
                                .map(|(_, info)| info.name.to_owned())
                        })
                        .unwrap_or_else(|| longest.transition.to_string())
                },
                |record| record.names.transition(longest.transition),
            ),
        };
        super::LongestNow {
            firing: longest.firing.get(),
            transition,
            launched_at: longest.launched_at,
            address: inner_address(names, inner, &longest.path, &longest.nested_ids),
        }
    });
    super::InFlightNow {
        reserved: summary.reserved,
        in_flight: summary.in_flight,
        between_tries: summary.between_tries,
        abandoned: summary.abandoned,
        longest,
    }
}

impl Loaded {
    /// The words of a [`NotDue`](petritype::NotDue) refusal of the loaded
    /// net's: the transition, the net as the wire names it, the instant it
    /// is due and the clock's reading (PROTOCOL.md §6.3).
    fn not_due_text(&self, refused: &petritype::NotDue) -> String {
        format!(
            "transition {:?} of {} is not due until {}, and the clock reads {}",
            self.names.transition(refused.transition),
            crate::errors::WireNet::Loaded(self.name),
            iso8601(refused.due),
            iso8601(self.net.now())
        )
    }

    /// Firing `key`, which a request reserved, as its answer's `reserved`
    /// names it (PROTOCOL.md §6.3), shaped as an entry of `firings`: with
    /// `address`, its net's, for a firing in a net inside, and with its end
    /// should it have been launched and ended before the answer was
    /// written.
    pub(super) fn fired_reserved(
        &self,
        key: (NetId, FiringId),
        name: &str,
        address: Option<&super::InnerAddress>,
    ) -> Fired {
        let mut fired = self.fired(key, name);
        if fired.status.is_none()
            && let Some(address) = address
        {
            fired.path = Some(address.path.clone());
            fired.nested_id = Some(address.nested_id.clone());
        }
        fired
    }

    /// Firing `key` as an answer names it (PROTOCOL.md §6.3): with its end
    /// when its `landed` or `failed` has been told.
    pub(super) fn fired(&self, key: (NetId, FiringId), name: &str) -> Fired {
        let Some(end) = self.ends.get(&key) else {
            return Fired {
                firing: key.1.get(),
                transition: name.to_owned(),
                path: None,
                nested_id: None,
                status: None,
                produced: None,
                note: None,
                kind: None,
                error: None,
            };
        };
        let (status, produced, note, kind, error) = match &end.how {
            Ok((produced, note)) => (
                FiringStatus::Landed,
                Some(produced.clone()),
                note.clone(),
                None,
                None,
            ),
            Err((kind, error)) => (
                FiringStatus::Failed,
                None,
                None,
                Some(kind.clone()),
                Some(error.clone()),
            ),
        };
        Fired {
            firing: key.1.get(),
            transition: end.transition.clone(),
            path: end.path.clone(),
            nested_id: end.nested_id.clone(),
            status: Some(status),
            produced,
            note,
            kind,
            error,
        }
    }
}

/// The net a failure happened in: the loaded net's own, or the last on its
/// way down.
fn failed_net(failed: &petritype::FiringFailed, loaded: &Loaded) -> NetId {
    failed
        .nested_ids
        .last()
        .copied()
        .unwrap_or_else(|| loaded.net.id())
}

/// The refusal of a launch `act` whose net's own code panicked: a guard, a
/// filter, a priority, a selector, a token's copy, before any launch.
fn panicked(act: &str, payload: &(dyn std::any::Any + Send)) -> Refusal {
    Refusal {
        answer: RpcError::new(
            ErrorCode::NetFunctionFailed,
            format!(
                "{act} met an error before any launch: the net's own code panicked: {}",
                panic_message(payload)
            ),
        ),
        error_type: "panic",
    }
}

/// The room as an inner launch left it, read at that launch: the functions
/// of the loaded net `outer` still in flight, as the lines have told them,
/// and the inner firing `key`, on a thread unless its transition is inline
/// (`per_thread` is `None` then).
fn at_launch(
    room: &Room,
    outer: &Net,
    key: (NetId, FiringId),
    per_thread: Option<NonZeroU32>,
) -> Room {
    let in_flight: Vec<FiringId> = outer
        .firings_in_flight()
        .into_iter()
        .map(|each| each.firing)
        .collect();
    room.keeping(outer.id(), &in_flight)
        .with(key.0, key.1, per_thread)
}

/// The name of the transition whose firing `reservation` names in `inner`,
/// a net inside the loaded one, when its launch would come as far as a
/// thread and its transition function does not fit a cap of `threads`
/// beside `in_use`, the functions on threads anywhere in the loaded tree.
/// `None` when it fits, when its function runs inline, or when the library
/// refuses the launch for an earlier reason, in the library's order: a
/// function abandoned that has not returned, nothing so reserved, then its
/// transition switched off.
fn waits_in_tree(
    inner: &Net,
    reservation: Reservation,
    threads: u64,
    in_use: &BTreeMap<NonZeroU32, u64>,
) -> Option<String> {
    if inner.function_still_running().is_some() {
        return None;
    }
    let transition = inner
        .firings_reserved()
        .into_iter()
        .find(|each| match reservation {
            Reservation::Oldest(transition) => each.transition == transition,
            Reservation::Firing(firing) => each.firing == firing,
        })?
        .transition;
    if !inner.is_switched_on(transition) {
        return None;
    }
    let per_thread = share(inner, transition)?;
    if fits_beside(threads, in_use, per_thread) {
        return None;
    }
    let (_, info) = inner.transitions().nth(transition.index() as usize)?;
    Some(info.name.to_owned())
}

/// The refusal of `act`, a launch in a net inside, when the loaded tree has
/// no thread free for the transition function of the transition `name`:
/// `waiting_for_thread`, in the words the library gives a named `fire`
/// refused so, with the cap and the functions on threads anywhere in the
/// tree.
fn no_thread_in_tree(
    act: &str,
    name: &str,
    threads: u64,
    in_use: &BTreeMap<NonZeroU32, u64>,
) -> RpcError {
    let used: Vec<String> = in_use
        .iter()
        .map(|(per_thread, count)| match per_thread.get() {
            1 => format!("{count} on a thread of its own"),
            share => format!("{count} at {share} to a thread"),
        })
        .collect();
    RpcError::new(
        ErrorCode::WaitingForThread,
        format!(
            "{act} is refused: transition {name:?} waits for a thread: its transition function \
             does not fit, with a capacity of {threads} threads and functions running on threads: \
             {}",
            used.join(", ")
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use petritype::{Lent, NetBuilder, TakeArc};

    /// A reservation of a transition switched off is left to the library,
    /// which refuses it `not_enabled` before any thread is asked for: the
    /// tree is not counted for it, though no thread is free. Switched on,
    /// the same reservation waits for a thread of the tree. Switching a
    /// transition off inside a token's net after it reserved is a write
    /// only the program can make, so it is made here.
    #[test]
    fn a_switched_off_reservation_is_not_counted_against_the_tree() {
        let mut b = NetBuilder::new();
        let sofa = b.place::<u32>("Sofa");
        let rested = b.place::<u32>("Rested");
        b.seed(sofa, [1]);
        let rest = b
            .transition(
                "Rest",
                (TakeArc::new(sofa).named("guest"),),
                (rested.named("rested").passing_on("guest"),),
                |guest: Lent<u32>| (guest.pass_on(),),
            )
            .waits_for_launch()
            .id();
        let mut lounge = b.build().unwrap();
        let reserved = lounge.fire(rest).unwrap().expect("named");
        let one_busy = BTreeMap::from([(NonZeroU32::MIN, 1)]);
        let named = Reservation::Firing(reserved.id());
        assert_eq!(
            waits_in_tree(&lounge, named, 1, &one_busy),
            Some("Rest".to_owned())
        );
        lounge.switch_off(rest).unwrap();
        assert_eq!(waits_in_tree(&lounge, named, 1, &one_busy), None);
        assert!(matches!(
            lounge.launch(named, petritype::control::Value::None),
            Err(petritype::NetError::NotEnabled { .. })
        ));
    }
}
