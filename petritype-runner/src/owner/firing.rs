//! The firing cycle (PROTOCOL.md §6.3): `fire`, `step` and a press that
//! fires launch through the library's own calls and are answered at
//! launch, or, with `wait`, once what they launched has ended; a transition
//! function's return lands its firing; a running net fires one transition
//! at a time.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use petritype::{FailedKey, Firing, FiringId, Launch, Net, NetError, NetId, Outcome, Reservation};

use crate::errors::{CoreError, code_of};
use crate::protocol::{self, ErrorCode, Fired, FiringStatus, Firings, Notification};
use crate::registry::Hosting;
use crate::time::iso8601;
use crate::translate;

use super::address::{Found, Level, Target, descend, descend_mut, inner_address};
use super::args::{Args, firing_arg, flag, optional, optional_string};
use super::clock::next_due_of;
use super::dispatch::Method;
use super::events::{AfterLaunch, Flushed};
use super::room::Room;
use super::{
    ErrorData, Loaded, Outgoing, Owner, RpcError, Waiting, lock, panic_message, path_text, push,
    respond, respond_error,
};

/// A launching call that launched nothing: the answer that says why, and,
/// for a run that meets it, the word its `execution_stopped` gives.
pub(super) struct Refusal {
    pub(super) answer: RpcError,
    error_type: &'static str,
}

impl Refusal {
    /// The refusal of a request whose change failed a key: answered
    /// `key_failed`, and a run that meets it stops `key_failed`.
    fn key_failed(loaded: &Loaded, refused: &petritype::KeyRefused) -> Refusal {
        Refusal {
            answer: loaded.key_failed(refused),
            error_type: super::KEY_FAILED,
        }
    }
}

/// A firing inside a net within the loaded one that an unnamed `fire`
/// launched, and the real time the loaded net's source had passed then:
/// how long it took, should it fail, is counted from here.
pub(super) type InnerStart = Option<((NetId, FiringId), Duration)>;

/// What a call that launches or cancels had done by the time it ended, for
/// the answer to an error it met (PROTOCOL.md §6.3, §6.7).
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Done {
    /// The launches it told, in the loaded net and the nets inside it, a
    /// later try's and one it found due among them.
    launches: usize,
    /// The firings it reserved itself.
    reservations: usize,
    /// Whether it cancelled the firing it was asked to.
    cancelled: bool,
    /// Whether it launched, reserved or cancelled a firing itself, beside
    /// what it found to land or to try.
    own: bool,
}

impl Done {
    /// What a call that told `launches` had done, `own` the firings of its
    /// own part ([`Net::take_own_change`]), the one it was to cancel where it
    /// `cancels`.
    pub(super) fn of(launches: usize, own: &[Firing], cancels: bool) -> Done {
        let cancelled = cancels && own.iter().any(|firing| firing.outcome().is_some());
        let reservations = own.iter().filter(|firing| firing.is_reserved()).count();
        Done {
            launches,
            reservations: if cancels { 0 } else { reservations },
            cancelled,
            own: cancelled || !(cancels || own.is_empty()),
        }
    }

    /// `launches` alone, none of them its own.
    fn found(launches: usize) -> Done {
        Done {
            launches,
            ..Done::default()
        }
    }

    /// Whether the request is applied though it met an error of the code
    /// `code` ([`RpcError::applied`]): after its own change whatever the
    /// code, and with `net_function_failed` after any launch.
    fn applies(self, code: &ErrorCode) -> bool {
        self.own || self.launches > 0 && *code == ErrorCode::NetFunctionFailed
    }

    /// When the error was met, as its answer says it.
    fn when(self) -> String {
        let counted = |count: usize, word: &str, ending: &str| match count {
            0 => None,
            1 => Some(format!("1 {word}")),
            many => Some(format!("{many} {word}{ending}")),
        };
        let done: Vec<String> = [
            counted(self.launches, "launch", "es"),
            counted(self.reservations, "reservation", "s"),
            self.cancelled.then(|| "the cancel".to_owned()),
        ]
        .into_iter()
        .flatten()
        .collect();
        if done.is_empty() {
            "before any launch".to_owned()
        } else {
            format!("after {}", done.join(" and "))
        }
    }
}

/// What a call that may launch came to: what it gave, its refusal, or the
/// panic of the net's own code, a key's failure among them.
type Called<R, E = NetError> = std::thread::Result<Result<R, E>>;

/// Whether a call that came to `called` failed of its own, rather than of a
/// key alone.
fn failed_of_its_own<R>(called: &Called<R>) -> bool {
    match called {
        Ok(Ok(_)) => false,
        Ok(Err(_)) => true,
        Err(panic) => !panic.is::<petritype::KeyRefused>(),
    }
}

/// How every launch on the loaded net is made: no thread limit stated, so
/// that it is judged against the one in force in the net's tree, which
/// `load` stated as it installed the net, and never waited for here.
pub(super) const LAUNCH: Launch = Launch {
    threads: None,
    wait: false,
};

impl Owner {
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
                let Some(transition) = self.loaded_ref().net.transition_named(name) else {
                    return Err(self.names_no_transition(&act, name, out));
                };
                let called = self.call(out, |net| net.fire_with(transition, LAUNCH));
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
        let called = self.call(out, |net| net.step_with(LAUNCH));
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
        let (reservation, found, act) =
            self.reservation_named(args, (Method::Launch, &value), out)?;
        let Some(found) = found else {
            let called = self.call(out, |net| net.launch_with(reservation, value, LAUNCH));
            let fired = self.launched(&act, called)?;
            self.answer(id, vec![fired], wait, out);
            return Ok(());
        };
        let mut ended = Vec::new();
        let (answered, keys) = self.as_one_call(|owner| {
            owner.catch_up_first(&act, &mut ended, out)?;
            owner.launch_inside(&found, (reservation, value), &act, &mut ended, out)
        });
        self.answer_inside(id, (answered, &keys), (&found, &ended), out)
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
        let no_value = petritype::control::Value::None;
        let (reservation, found, act) =
            self.reservation_named(args, (Method::Cancel, &no_value), out)?;
        let Some(found) = found else {
            let called = self.call_with(out, true, |net| net.cancel(reservation));
            let cancelled = self.launched(&act, called)?;
            self.answer(id, vec![cancelled], false, out);
            return Ok(());
        };
        let mut ended = Vec::new();
        let (answered, keys) = self.as_one_call(|owner| {
            owner.catch_up_first(&act, &mut ended, out)?;
            owner.cancel_inside(&found, reservation, &act, &mut ended, out)
        });
        self.answer_inside(id, (answered, &keys), (&found, &ended), out)
    }

    /// `work`, several calls of the library that one request makes, as one
    /// ([`Net::begin_one_call`]): each key is asked once, as it ends, and
    /// those that failed are given beside what `work` came to.
    pub(super) fn as_one_call<R>(
        &mut self,
        work: impl FnOnce(&mut Owner) -> R,
    ) -> (R, Vec<FailedKey>) {
        self.loaded_mut().net.begin_one_call();
        let done = work(self);
        (done, self.loaded_mut().net.end_one_call())
    }

    /// The reservation a `launch` or a `cancel` names, `method` being
    /// which, with the net inside it is addressed to, `None` for the loaded
    /// net, and the act a refusal names. Exactly one of `transition` and
    /// `firing`, or `invalid_params`; an address that names no live net is
    /// refused as an `inject`'s is, and `held_by_firing` while a firing
    /// holds that net, unless `given`, a launch's value, has no transition
    /// function to go to there; a transition that net does not have is
    /// `unknown_transition`, once the call has done what every one does
    /// first ([`names_no_transition`](Owner::names_no_transition)). A firing
    /// named is looked for by the library.
    fn reservation_named(
        &mut self,
        args: &Args,
        (method, given): (Method, &petritype::control::Value),
        out: &mut Vec<Outgoing>,
    ) -> Result<(Reservation, Option<Found>, String), RpcError> {
        let verb = if method == Method::Cancel {
            "cancelling"
        } else {
            "launching"
        };
        let named = optional_string(args, "transition")?;
        let number = firing_arg(args)?;
        if named.is_some() == number.is_some() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{} names a \"transition\" or a \"firing\", exactly one",
                    method.name()
                ),
            ));
        }
        let (target, held) = self.target_and_hold(args, method)?;
        let found = match target {
            Target::Outer => None,
            Target::Inner(found) => Some(found),
        };
        let loaded = self.loaded_ref();
        let levels = found.as_ref().map_or(&[][..], |found| &found.levels);
        let net = descend(&loaded.net, levels);
        if let Some(held) = held {
            // Of a `launch`, `invalid_params` alone leads (PROTOCOL.md §12.3).
            let handed = net.and_then(|net| handed_to_no_function(net, (named, number), given));
            return Err(handed.map_or(held, |(act, error)| {
                self.refusal(&act, levels, (&error, Done::default())).answer
            }));
        }
        let net = net.ok_or_else(|| {
            let path = found.as_ref().map_or(&[][..], |found| &found.path);
            RpcError::new(
                ErrorCode::UnknownNet,
                format!("no live inner net at {}", path_text(path)),
            )
        })?;
        let (reservation, act) = match (named, number) {
            (Some(name), _) => {
                let act = format!("{verb} {name:?}");
                let Some(transition) = net.transition_named(name) else {
                    return Err(self.names_no_transition(&act, name, out));
                };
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
    /// within the request, which is answered once it has ended. The answer
    /// is about that net, as an `inject`'s is: its stamp, `path` and
    /// `nested_id`, the firing listed with its end. The thread limit and
    /// its count are the loaded tree's, as for every call the library
    /// takes on a net a scope lends: the launch, the tries due there it
    /// launches first, and those its wait launches as its firing lands,
    /// are judged against the calls on threads anywhere in the tree, and a
    /// launch that does not fit is refused as a named `fire` is, the
    /// reservation standing. What has returned lands, and the tries due
    /// launch, in every net of the loaded tree first
    /// ([`catch_up_first`](Owner::catch_up_first)): a net a scope lends
    /// reaches no net around it.
    fn launch_inside(
        &mut self,
        found: &Found,
        (reservation, value): (Reservation, petritype::control::Value),
        act: &str,
        ended: &mut Vec<(NetId, FiringId)>,
        out: &mut Vec<Outgoing>,
    ) -> Result<Firings, RpcError> {
        self.mirror_running();
        let began = self.loaded_ref().net.real_time().elapsed();
        let net = &mut self.loaded_mut().net;
        let called = catch_unwind(AssertUnwindSafe(|| {
            descend_mut(net, &found.levels, |inner| {
                inner.launch_with(reservation, value, LAUNCH)
            })
        }));
        let no_net = || {
            RpcError::new(
                ErrorCode::UnknownNet,
                format!("no live inner net at {}", path_text(&found.path)),
            )
        };
        self.loaded_mut().let_go |= matches!(called, Ok(Some(Ok(_))));
        let firing = match called {
            Ok(Some(Ok(firing))) => firing,
            Ok(Some(Err(error))) => {
                let done = self.done_inside(found, false, ended, out);
                return Err(self.refusal(act, &found.levels, (&error, done)).answer);
            }
            Ok(None) => {
                self.tell_part(None, None, ended, out);
                return Err(no_net());
            }
            Err(panic) => {
                let done = self.done_inside(found, false, ended, out);
                return Err(panicked(self.loaded_ref(), act, (panic.as_ref(), done)).answer);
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
                ..
            } = self.loaded.as_ref().expect("a launch needs a net");
            let room = Room::of(net);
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
                let launches = self.tell_part(after.as_ref(), Some((key, began)), ended, out);
                let done = Done::of(launches, std::slice::from_ref(&firing), false);
                let met = (panic.as_ref(), done);
                return Err(panicked(self.loaded_ref(), act, met).answer);
            }
        }
        self.tell_part(after.as_ref(), Some((key, began)), ended, out);
        let loaded = self.loaded_ref();
        let name = loaded.inner.get(&firing.net()).map_or_else(
            || firing.transition().to_string(),
            |record| record.names.transition(firing.transition()),
        );
        Ok(Firings {
            firings: vec![loaded.fired(key, &name)],
            reserved: None,
            marking_stamp: loaded
                .inner
                .get(&found.nested_id)
                .map_or(0, |inner| inner.marking_stamp),
            running: loaded.running.is,
            running_stamp: loaded.running.stamp,
            path: Some(found.path.clone()),
            nested_id: Some(found.nested_id.to_string()),
        })
    }

    /// A `cancel` in the net inside `found` names, reached through the
    /// library's scopes as a `launch` there is (PROTOCOL.md §12.3): the
    /// firing's `failed` told inside `nested` lines, and the answer about
    /// that net, as a `launch`'s there is, the firing listed with its end.
    /// What has returned lands, and the tries due launch, in every net of
    /// the loaded tree first, as for a `launch` there.
    fn cancel_inside(
        &mut self,
        found: &Found,
        reservation: Reservation,
        act: &str,
        ended: &mut Vec<(NetId, FiringId)>,
        out: &mut Vec<Outgoing>,
    ) -> Result<Firings, RpcError> {
        let net = &mut self.loaded_mut().net;
        let called = catch_unwind(AssertUnwindSafe(|| {
            descend_mut(net, &found.levels, |inner| inner.cancel(reservation))
        }));
        self.loaded_mut().let_go |= matches!(called, Ok(Some(Ok(_))));
        let done = self.done_inside(found, true, ended, out);
        let firing = match called {
            Ok(Some(Ok(firing))) => firing,
            Ok(Some(Err(error))) => {
                return Err(self.refusal(act, &found.levels, (&error, done)).answer);
            }
            Ok(None) => {
                return Err(RpcError::new(
                    ErrorCode::UnknownNet,
                    format!("no live inner net at {}", path_text(&found.path)),
                ));
            }
            Err(panic) => {
                return Err(panicked(self.loaded_ref(), act, (panic.as_ref(), done)).answer);
            }
        };
        let loaded = self.loaded_ref();
        let name = loaded.inner.get(&firing.net()).map_or_else(
            || firing.transition().to_string(),
            |record| record.names.transition(firing.transition()),
        );
        Ok(Firings {
            firings: vec![loaded.fired((firing.net(), firing.id()), &name)],
            reserved: None,
            marking_stamp: loaded
                .inner
                .get(&found.nested_id)
                .map_or(0, |inner| inner.marking_stamp),
            running: loaded.running.is,
            running_stamp: loaded.running.stamp,
            path: Some(found.path.clone()),
            nested_id: Some(found.nested_id.to_string()),
        })
    }

    /// Tells what a call on the net inside that `found` names did, and gives
    /// what it had done, `cancels` as [`Done::of`] has it.
    fn done_inside(
        &mut self,
        found: &Found,
        cancels: bool,
        ended: &mut Vec<(NetId, FiringId)>,
        out: &mut Vec<Outgoing>,
    ) -> Done {
        let net = &mut self.loaded_mut().net;
        let own = descend_mut(net, &found.levels, Net::take_own_change).unwrap_or_default();
        Done::of(self.tell_part(None, None, ended, out), &own, cancels)
    }

    /// Tells what one of the calls a request made as one did, the firings it
    /// ended added to `ended`: the answers wait until the keys that failed in
    /// them all are known ([`answer_inside`](Owner::answer_inside)). Gives
    /// how many launches it told.
    fn tell_part(
        &mut self,
        after: Option<&AfterLaunch>,
        started: InnerStart,
        ended: &mut Vec<(NetId, FiringId)>,
        out: &mut Vec<Outgoing>,
    ) -> usize {
        let flushed = self.tell_change(after, started, out);
        ended.extend(flushed.ended(self.loaded_ref().net.id()));
        flushed.launches()
    }

    /// Answers request `id`, a `launch` or a `cancel` in the net inside that
    /// `found` names, which came to `answered` having `ended` firings, its
    /// own among them, and failed `keys`. A key that failed in a net further
    /// inside as a firing another answer waits for ended, while the request
    /// waited for its own, is that answer's alone.
    fn answer_inside(
        &mut self,
        id: &str,
        (answered, keys): (Result<Firings, RpcError>, &[FailedKey]),
        (found, ended): (&Found, &[(NetId, FiringId)]),
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let made = answered.is_ok();
        let own = self.tell_keys_of(
            keys,
            ended,
            |loaded, key, waited_for| {
                made && key.own
                    && (!waited_for || super::carries(&loaded.net, &key.refused, found.nested_id))
            },
            out,
        );
        self.answer_waits(out);
        let answer = answered?;
        match own {
            Some(own) => Err(self.loaded_ref().key_failed(&own)),
            None => {
                respond(out, id, answer);
                Ok(())
            }
        }
    }

    /// Lands what has returned, and launches the tries due, in every net of
    /// the loaded tree ([`Net::catch_up_deep`]), as a call on the loaded
    /// net does first, for a request that then reaches a net inside: a panic
    /// of the net's own code is its answer, after what it told, and so is a
    /// try due that the system refuses a thread. A key that fails there is
    /// told as the request ends ([`answer_inside`](Owner::answer_inside)).
    fn catch_up_first(
        &mut self,
        act: &str,
        ended: &mut Vec<(NetId, FiringId)>,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let net = &mut self.loaded_mut().net;
        let caught = catch_unwind(AssertUnwindSafe(|| net.catch_up_deep().map(drop)));
        if matches!(caught, Ok(Ok(()))) {
            return Ok(());
        }
        let launches = self.tell_part(None, None, ended, out);
        self.launched(act, (caught, Done::found(launches)))
    }

    /// The refusal of `act`, a `fire`, `launch` or `cancel` naming a
    /// transition its net does not have, `name`. It is met after what every
    /// such call does first, as the library's calls meet it: what has
    /// returned lands and the tries due launch, in every net of the loaded
    /// tree (`rules/firing.md` 2), and what they changed is told. An error
    /// met there is the answer in its place.
    fn names_no_transition(&mut self, act: &str, name: &str, out: &mut Vec<Outgoing>) -> RpcError {
        let called = self.call(out, |net| net.catch_up_deep().map(drop));
        match self.launched(act, called) {
            Err(refused) => refused,
            Ok(()) => RpcError::new(
                ErrorCode::UnknownTransition,
                format!("{act} is refused: the net has no transition {name:?}"),
            ),
        }
    }

    /// Calls the loaded net with `call`, a call that may launch, and tells
    /// what it did, what it landed first included, whatever it came to. A
    /// panic of the net's own code is caught and handed back, and beside
    /// what the call came to, what it had done.
    fn call<R>(
        &mut self,
        out: &mut Vec<Outgoing>,
        call: impl FnOnce(&mut Net) -> Result<R, NetError>,
    ) -> (Called<R>, Done) {
        self.call_with(out, false, call)
    }

    /// [`call`](Owner::call), of a cancel where it `cancels`.
    fn call_with<R>(
        &mut self,
        out: &mut Vec<Outgoing>,
        cancels: bool,
        call: impl FnOnce(&mut Net) -> Result<R, NetError>,
    ) -> (Called<R>, Done) {
        let (called, keys) = self.as_one_call(|owner| {
            let net = &mut owner.loaded_mut().net;
            catch_unwind(AssertUnwindSafe(|| call(net)))
        });
        let loaded = self.loaded_mut();
        loaded.let_go |= matches!(called, Ok(Ok(_)));
        let own = loaded.net.take_own_change();
        let (called, flushed) = self.tell_requested((called, &keys), (None, None), out);
        (called, Done::of(flushed.launches(), &own, cancels))
    }

    /// Tells what a request's call on the loaded net did, `after` and
    /// `started` as in [`tell_now`](Owner::tell_now), the keys that failed in
    /// it, `keys`, and the answers it completes. What it came to: `called`, or,
    /// where the call did not fail and its own change failed a key, that key's
    /// failure in its place.
    pub(super) fn tell_requested<R, E>(
        &mut self,
        (called, keys): (Called<R, E>, &[FailedKey]),
        (after, started): (Option<&AfterLaunch>, InnerStart),
        out: &mut Vec<Outgoing>,
    ) -> (Called<R, E>, Flushed) {
        let flushed = self.tell_change(after, started, out);
        let ended = flushed.ended(self.loaded_ref().net.id());
        let made = matches!(called, Ok(Ok(_)));
        let own = self.tell_keys_of(keys, &ended, |_, key, _| made && key.own, out);
        self.answer_waits(out);
        let called = match own {
            Some(own) => Err(Box::new(own) as Box<dyn std::any::Any + Send>),
            None => called,
        };
        (called, flushed)
    }

    /// Who tells each of `keys`, which failed in a request's calls that
    /// `ended` firings (PROTOCOL.md §13.1): the answer that waits for one of
    /// those whose end changed a net the key's token carries, whatever call
    /// landed it; the request's own answer where `own` says so, handed whether
    /// another answer tells it, which gives those together; and else a
    /// notification, told here, after the change's own lines. A running net
    /// stops, once the answers are written, on those that what the request
    /// found to land failed, which then no notification tells, unless a
    /// firing that failed stops it ([`drive`](Owner::drive)).
    fn tell_keys_of(
        &mut self,
        keys: &[FailedKey],
        ended: &[(NetId, FiringId)],
        own: impl Fn(&Loaded, &FailedKey, bool) -> bool,
        out: &mut Vec<Outgoing>,
    ) -> Option<petritype::KeyRefused> {
        let loaded = self.loaded_mut();
        let stops = loaded.running.is && loaded.failed_while_running.is_none();
        let (mut mine, mut landed, mut untold) = (Vec::new(), Vec::new(), Vec::new());
        for key in keys {
            let waited_for = loaded.key_to_an_answer(&key.refused, ended);
            let is_own = own(loaded, key, waited_for);
            if is_own {
                mine.push(key.refused.clone());
            }
            if stops && key.landed {
                landed.push(key.refused.clone());
            } else if !(waited_for || is_own) {
                untold.push(key.refused.clone());
            }
        }
        loaded.key_landed = super::keys_together(landed);
        if let Some(untold) = super::keys_together(untold) {
            self.tell_key_failed(&untold, out);
        }
        super::keys_together(mine)
    }

    /// What a launching call came to, with what it had done, as a request is
    /// answered: what it launched, or the refusal, `act` naming what was
    /// refused.
    fn launched<R>(&self, act: &str, called: (Called<R>, Done)) -> Result<R, RpcError> {
        self.came_to(act, called).map_err(|refusal| refusal.answer)
    }

    /// The answer to a launch `act` that the net `levels` lead to refused
    /// with `error` (PROTOCOL.md §6.3): its code, and the library's words
    /// after what was refused, each net inside named as the wire names it
    /// ([`said`](Loaded::said)); a failure of the net's own code is
    /// `net_function_failed`, saying what the request or the turn had `done`
    /// by then. The request may be applied all the same
    /// ([`Done::applies`]). A try due that did not launch goes with it, for the requests that wait for its firing
    /// ([`refused`](Owner::refused)).
    pub(super) fn refusal(
        &self,
        act: &str,
        levels: &[Level],
        (error, done): (&NetError, Done),
    ) -> Refusal {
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
            other => (self.loaded_ref().said(levels, other), "error"),
        };
        let message = if code == ErrorCode::NetFunctionFailed {
            met_an_error(act, done, &text)
        } else {
            format!("{act} is refused: {text}")
        };
        let unlaunched = self.loaded_ref().unlaunched(levels, error).map(Box::new);
        Refusal {
            answer: RpcError {
                applied: done.applies(&code),
                unlaunched,
                ..RpcError::new(code, message)
            },
            error_type,
        }
    }

    /// An unnamed `fire` of the loaded net, one deep step (PROTOCOL.md
    /// §12.3), `act` naming it in a refusal: the firing launched, or `None`
    /// when nothing could launch, once what it did is told.
    pub(super) fn fire_choice(
        &mut self,
        act: &str,
        out: &mut Vec<Outgoing>,
    ) -> Result<Option<Firing>, Refusal> {
        let ((called, after, started), keys) = self.as_one_call(|owner| owner.choose(None));
        let own = self.loaded_mut().net.take_own_change();
        let (called, flushed) =
            self.tell_requested((called, &keys), (after.as_ref(), started), out);
        self.came_to(act, (called, Done::of(flushed.launches(), &own, false)))
    }

    /// The choice of a run's turn, an unnamed `fire` as
    /// [`fire_choice`](Owner::fire_choice) makes, whose change no request
    /// made: a key that fails in it is told as
    /// [`tell_unasked`](Owner::tell_unasked) says, and is the turn's
    /// refusal, `key_failed`, where the call met nothing else. Nothing
    /// launches after a failure it lands that stops the run
    /// ([`Net::fire_turn_with`]), nor past the run's `until`, unless the turn
    /// is its `last`. `before` is
    /// how many launches the turn made before it.
    fn turn_choice(
        &mut self,
        act: &str,
        (before, last): (usize, bool),
        out: &mut Vec<Outgoing>,
    ) -> Result<Option<Firing>, Refusal> {
        let (called, after, started) = self.choose(Some(last));
        let own = self.loaded_mut().net.take_own_change();
        let keys = self.keys_of(&called);
        let stopped = failed_of_its_own(&called);
        // A try due that did not launch stops the run, once each answer
        // that waits for its firing has said so.
        if let Ok(Err(error)) = &called
            && let Some(unlaunched) = self.loaded_ref().unlaunched(&[], error)
        {
            self.loaded_mut().tell_waits(&unlaunched);
        }
        let met = (keys.as_ref(), stopped);
        let (key, launches) = self.tell_unasked((after.as_ref(), started), met, None, out);
        if !stopped {
            self.may_have_held_back(key);
        }
        self.came_to(act, (called, Done::of(before + launches, &own, false)))
    }

    /// The call of an unnamed `fire`, with what is told of it. Where the
    /// turn falls to a net inside, the sets the launch left are taken just
    /// before that transition function runs, to be told after its
    /// `launched`, unless it lands at launch, and the heartbeat reads the tree as
    /// that launch left it while the function runs within the call. A run's
    /// turn says whether it is its last, `turn`.
    fn choose(
        &mut self,
        turn: Option<bool>,
    ) -> (Called<Option<Firing>>, Option<AfterLaunch>, InnerStart) {
        self.mirror_running();
        let status = &self.status;
        let Loaded {
            net,
            names,
            inner,
            seats,
            until,
            ..
        } = self.loaded.as_mut().expect("a firing needs a net");
        let mut after = None;
        let mut started: InnerStart = None;
        let mut past = (false, false);
        let called = {
            let hook = |firing: &Firing, outer: &Net| {
                let key = (firing.net(), firing.id());
                // The library's count as the launch left it, before the
                // function runs within the call. One that lands at launch
                // does so before anything is told, as in the Python runner's
                // call.
                let known = inner.get(&firing.net()).map(|each| &each.last_path[..]);
                if !lands_at_launch(outer, firing, known) {
                    let room = Room::of(outer);
                    after = Some(AfterLaunch::take(
                        outer,
                        names,
                        seats,
                        inner,
                        Some((firing.net(), firing.id())),
                        &room,
                    ));
                }
                *lock(status) = in_flight_now(outer, names, inner);
                started = Some((key, outer.real_time().elapsed()));
            };
            match (turn, *until) {
                (Some(last), Some(until)) => {
                    let (called, was) =
                        net.in_a_run_until(until, last, |net| net.fire_turn_with(LAUNCH, hook));
                    past = was;
                    called
                }
                (Some(_), None) => {
                    catch_unwind(AssertUnwindSafe(|| net.fire_turn_with(LAUNCH, hook)))
                }
                (None, _) => catch_unwind(AssertUnwindSafe(|| net.fire_choice_with(LAUNCH, hook))),
            }
        };
        let loaded = self.loaded_mut();
        loaded.keep_past(past);
        loaded.let_go |= matches!(called, Ok(Ok(Some(_))));
        (called, after, started)
    }

    /// What a call that had `done` that came to, its refusal naming `act`.
    fn came_to<R>(&self, act: &str, (called, done): (Called<R>, Done)) -> Result<R, Refusal> {
        match called {
            Ok(Ok(made)) => Ok(made),
            Ok(Err(error)) => Err(self.refusal(act, &[], (&error, done))),
            Err(panic) => Err(panicked(self.loaded_ref(), act, (panic.as_ref(), done))),
        }
    }

    /// The keys that failed in a call of the loaded net's that came to
    /// `called`: what the call went on with, or, where it failed of its own,
    /// what the library kept beside that failure.
    fn keys_of<R>(&mut self, called: &Called<R>) -> Option<petritype::KeyRefused> {
        match called {
            Err(panic) if panic.is::<petritype::KeyRefused>() => panic.downcast_ref().cloned(),
            _ => self.loaded_mut().net.take_keys_failed_beside(),
        }
    }

    /// Tells, before the answer of a request answered with an error of its
    /// own, the keys that failed in its change beside that error: a
    /// `key_failed` notification (PROTOCOL.md §13.1).
    pub(super) fn tell_keys_beside(&mut self, out: &mut Vec<Outgoing>) {
        if let Some(refused) = self.loaded_mut().net.take_keys_failed_beside() {
            self.tell_key_failed(&refused, out);
        }
    }

    /// Answers request `id` with an error of its own: the keys that failed
    /// in its change first ([`tell_keys_beside`](Owner::tell_keys_beside)),
    /// the error, and, where that is a try due it could not launch, each
    /// request that waits for that try's firing, answered with it too
    /// (PROTOCOL.md §6.3). A running net runs on: the call that would launch
    /// the try is the request's.
    pub(super) fn refused(&mut self, id: &str, mut error: RpcError, out: &mut Vec<Outgoing>) {
        self.tell_keys_beside(out);
        let unlaunched = error.unlaunched.take();
        respond_error(out, id, error);
        if let Some(unlaunched) = unlaunched {
            self.loaded_mut().tell_waits(&unlaunched);
            self.answer_waits(out);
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
            keys_failed: Vec::new(),
            unlaunched: None,
        });
        self.answer_waits(out);
    }

    /// Writes the answer of each request that waits and whose firings have
    /// all ended, in arrival order, that of each that does not wait, and the
    /// error of each that waits for a firing whose try due did not launch.
    pub(super) fn answer_waits(&mut self, out: &mut Vec<Outgoing>) {
        let marking_stamp = self.marking_stamp;
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        // A firing between tries is waited for through its tries on a clock
        // that moves, and answered as it stands on one that stands still,
        // unless its try is due and waits for a thread a firing in flight
        // may give back (`firing.md` 27, PROTOCOL.md §6.3).
        let net = &loaded.net;
        let still = net.clock_rate() == Some(0.0);
        let between = |key: &(NetId, petritype::FiringId)| {
            let inner = if key.0 == net.id() {
                Some(net)
            } else {
                super::address::find(net, |each| each.id() == key.0).map(|(_, inner)| inner)
            };
            inner.and_then(|inner| {
                let firing = inner
                    .firings_between_tries()
                    .into_iter()
                    .find(|each| each.firing == key.1)?;
                Some((inner, firing))
            })
        };
        let ended = |key: &(NetId, petritype::FiringId)| {
            loaded.ends.contains_key(key)
                || (still
                    && between(key).is_some_and(|(inner, firing)| {
                        !try_waits_for_a_thread(net, inner, &firing)
                    }))
        };
        let mut ready = Vec::new();
        for each in std::mem::take(&mut loaded.waits) {
            if !each.wait
                || each.unlaunched.is_some()
                || each.firings.iter().all(|(key, _)| ended(key))
            {
                ready.push(each);
            } else {
                loaded.waits.push(each);
            }
        }
        self.respond_ready(ready, marking_stamp, out);
    }

    /// Answers each of `ready`, as [`answer_waits`](Owner::answer_waits)
    /// found it.
    fn respond_ready(
        &mut self,
        ready: Vec<super::Waiting>,
        marking_stamp: u64,
        out: &mut Vec<Outgoing>,
    ) {
        for each in ready {
            if let Some((code, message)) = each.unlaunched {
                // A key that failed as another of its firings ended.
                if let Some(refused) = super::keys_together(each.keys_failed) {
                    self.tell_key_failed(&refused, out);
                }
                respond_error(out, &each.id, RpcError::new(code, message));
                continue;
            }
            let loaded = self.loaded_ref();
            // A key failed as one of its firings ended (PROTOCOL.md §13.1).
            if let Some(refused) = super::keys_together(each.keys_failed) {
                respond_error(out, &each.id, loaded.key_failed(&refused));
                continue;
            }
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
                    marking_stamp,
                    running: loaded.running.is,
                    running_stamp: loaded.running.stamp,
                    path: None,
                    nested_id: None,
                },
            );
        }
    }

    /// Lands every firing whose transition function has returned and fails
    /// every one whose time is up, in the loaded net and in every net inside
    /// it with a firing in flight or between tries, then launches the tries
    /// due there, on whatever those gave back, and tells what that changed
    /// ([`Net::catch_up_deep`]): a function the engine abandoned that
    /// returned among it. A try due that the system refuses a thread, or no
    /// executor takes, its firing between tries still, is the answer of each
    /// request that waits for that firing, and stops a running net, as it
    /// ends the library's run; where neither tells it, a notification does
    /// ([`tell_unasked`](Owner::tell_unasked)). A running net past its
    /// `until` launches none, and holds back those due (`rules/time.md` 21):
    /// its last turn's own fire launches those due by it. Nor does a running
    /// net launch one after a failure that ends its run
    /// ([`Net::catch_up_of_a_run`]): that waits for the next call that lands once
    /// the net has stopped ([`may_have_held_back`](Owner::may_have_held_back)).
    /// Gives how many tries it launched.
    pub(super) fn catch_up(&mut self, out: &mut Vec<Outgoing>) -> usize {
        if self.hosted || self.loaded.is_none() {
            return 0;
        }
        let runs = self.loaded_ref().running.is;
        let act = |net: &mut Net| match runs {
            true => net.catch_up_of_a_run(),
            false => net.catch_up_deep(),
        };
        let loaded = self.loaded_mut();
        loaded.tried_at = loaded.net.now();
        loaded.let_go = false;
        let net = &mut loaded.net;
        let caught = match loaded.until.filter(|_| loaded.running.is) {
            Some(until) => {
                let (caught, past) = net.in_a_run_until(until, false, act);
                loaded.keep_past(past);
                caught
            }
            None => catch_unwind(AssertUnwindSafe(|| act(net))),
        };
        // Keys that failed as what landed changed a net a token carries: they
        // stop a running net, or are told (PROTOCOL.md §13.1). A panic of the
        // net's own code stops one before them, and a try refused a thread
        // after them.
        let keys = self.keys_of(&caught);
        let own_panic = matches!(&caught, Err(panic) if !panic.is::<petritype::KeyRefused>());
        let refused = match &caught {
            Ok(Err(refused)) => Some(refused),
            _ => None,
        };
        // A call that met an error is the turn's last.
        self.loaded_mut().turn_goes_on &= matches!(caught, Ok(Ok(_)));
        let unlaunched = refused.and_then(|refused| self.loaded_ref().unlaunched(&[], refused));
        let met = (keys.as_ref(), own_panic);
        let (stops, launches) = self.tell_unasked((None, None), met, unlaunched.as_ref(), out);
        self.may_have_held_back(stops);
        if let Some(refused) = refused {
            let loaded = self.loaded_ref();
            if loaded.running.is && !stops && loaded.failed_while_running.is_none() {
                let done = Done::found(launches);
                let refusal = self.refusal("the run's next firing", &[], (refused, done));
                self.stop_refused(refusal, out);
            }
        }
        if let Err(panic) = caught {
            eprintln!(
                "petritype-runner: the net's own code panicked landing a firing: {}",
                panic_message(panic.as_ref())
            );
            if own_panic && self.loaded_ref().running.is {
                self.stop_on(
                    "panic",
                    self.loaded_ref().read_out(&format!(
                        "the net's own code panicked landing a firing: {}",
                        panic_message(panic.as_ref())
                    )),
                    out,
                );
            }
        }
        if stops && let Some(refused) = keys {
            self.stop_on_key(&refused, out);
        }
        launches
    }

    /// Stops a running net on a key that failed as a landing changed a net a
    /// token carries (PROTOCOL.md §13.1), naming the innermost
    /// ([`innermost_first`](super::innermost_first)).
    pub(super) fn stop_on_key(&mut self, refused: &petritype::KeyRefused, out: &mut Vec<Outgoing>) {
        let refused = super::innermost_first(refused);
        let data = self.loaded_ref().key_failure(&refused);
        let words = self.loaded_ref().read_out(&refused.to_string());
        self.stop_failing("key_failed", (super::KEY_FAILED, words), Some(data), out);
    }

    /// Notes, once a call of a running net's own is told, whether it met a
    /// failure that ends the run, a firing's or, where `key`, a key's: the
    /// tries due that it then left are free to launch once the net has
    /// stopped, as in any net not running, which on a clock that moves the
    /// owner wakes for at once ([`wake_in`](Owner::wake_in), PROTOCOL.md
    /// §6.3).
    fn may_have_held_back(&mut self, key: bool) {
        let loaded = self.loaded_mut();
        loaded.let_go |= loaded.running.is && (key || loaded.failed_while_running.is_some());
    }

    /// Keeps a running net going (PROTOCOL.md §6.3): once the run's own
    /// last firing has ended, the next turn, an unnamed `fire`. The run
    /// stops on the failure of any firing in its tree told while it runs, a
    /// cancel excepted, whoever launched it, the first told
    /// ([`stop_on_told`](Owner::stop_on_told)); on a refusal or a failing
    /// choice it meets itself; on a clock that moves, once the turn that
    /// begins as the clock reads its `until` has ended, or at once where
    /// that turn fires nothing or waits for an abandoned function's return
    /// ([`ends_at_until`](Owner::ends_at_until)); and, with nothing it could launch and
    /// nothing in flight in its tree, as [`at_rest`](Owner::at_rest) says,
    /// unless a turn more would launch what a hold its choice ended kept
    /// back, when it takes that turn, once ([`a_turn_more`](Owner::a_turn_more)).
    /// With nothing to launch and something in flight anywhere in the
    /// tree, a passive place's net included, it waits for a landing. What the
    /// tries due that a turn launches first change is told with what its own
    /// firing changes, one `enabled` for each net after the turn's last
    /// change (PROTOCOL.md §7.2). A turn that ended within its call, inline
    /// or inside, or an advance of the clock, asks for a tick before the next
    /// ([`wants_tick`](Owner::wants_tick)).
    pub(super) fn drive(&mut self, out: &mut Vec<Outgoing>) {
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        // A hosted net is the host program's to fire, running or not.
        if self.hosted || !loaded.running.is {
            return;
        }
        loaded.recheck_at = None;
        if let Some(refused) = loaded.key_landed.take() {
            self.stop_on_key(&refused, out);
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
        // On a clock that moves, the turn that begins once the clock reads
        // `until` is the run's last, as the library's round at `until` is:
        // the run stops once it has ended, or at once where it fires
        // nothing or waits for an abandoned function's return. A run a
        // firing held past `until` takes none.
        if self.until_reached()
            && let Some(turn) = self.loaded_ref().until_turn
        {
            self.ends_at_until(turn, out);
            return;
        }
        if self.loaded_ref().over {
            self.ends_past_until(out);
            return;
        }
        // A turn launches the tries due in every net of the tree first, as
        // a wake does, whatever place holds the net and whether a step
        // enters it.
        let mut launches = 0;
        if self.loaded_ref().net.in_flight_summary().between_tries > 0 {
            self.loaded_mut().turn_goes_on = true;
            launches = self.catch_up(out);
            self.loaded_mut().turn_goes_on = false;
            // A key that failed in it stopped the run, or a firing does.
            if !self.loaded_ref().running.is || self.stop_on_told(None, out) {
                return;
            }
            // An inline try ran as `until` passed.
            if self.loaded_ref().over {
                self.turn_told(out);
                self.ends_past_until(out);
                return;
            }
        }
        let at_until = self.until_reached();
        if self.loaded_ref().net.function_still_running().is_some() {
            // It launches nothing (below).
            self.turn_told(out);
        }
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        let net = &loaded.net;
        let continuous = self.nets[loaded.entry].hosting == Hosting::Continuous;
        // One piece of work for the turn: its choice and, where it fires
        // nothing, what the run says it waits for ask each designer's
        // function once.
        let _work = loaded.net.piece_of_work();
        let work = loaded.net.last_piece_of_work();
        // A function the engine abandoned keeps the tree from launching: the
        // run stops on one whose transition is not switched off when its
        // firing fails, naming it, and waits for the return of each that
        // is, which wakes the runner.
        if let Some(refused) = net.function_ending_runs() {
            let refusal = self.refusal(
                "the run's next firing",
                &[],
                (
                    &NetError::FunctionStillRunning(refused),
                    Done::found(launches),
                ),
            );
            self.stop_refused(refusal, out);
            return;
        }
        if net.function_still_running().is_some() {
            if at_until {
                self.ends_at_until(work, out);
            }
            return;
        }
        let chosen = self.turn_choice("the run's next firing", (launches, at_until), out);
        // A failure that its fire landed stops the run, nothing launched
        // after it.
        if matches!(chosen, Ok(None)) && self.stop_on_told(None, out) {
            return;
        }
        // Whether the last turn went on to this one with nothing fired: if
        // so, this one does not go on so again ([`a_turn_more`]).
        //
        // [`a_turn_more`]: Owner::a_turn_more
        let went_on = std::mem::take(&mut self.loaded_mut().went_on);
        if matches!(chosen, Ok(None)) {
            // One due by the turn's reading was not asked by it, and would
            // not be by the next.
            let loaded = self.loaded_mut();
            let looked_at = loaded.looked_at;
            loaded.recheck_at = loaded.net.recheck_kept().filter(|at| *at > looked_at);
        }
        match chosen {
            Ok(Some(firing)) => {
                let loaded = self.loaded_mut();
                loaded.idle = false;
                loaded.until_turn = at_until.then_some(work);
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
                if self.loaded_ref().running.is {
                    self.stop_on_told(Some(&firing), out);
                }
            }
            Ok(None) if at_until => self.ends_at_until(work, out),
            Ok(None) if self.loaded_ref().over => self.ends_past_until(out),
            Ok(None) => {
                // A firing in flight anywhere in the tree, a passive place's
                // net included, lands before the net is at rest, as the
                // library's run waits for every firing in flight in its
                // tree; its return wakes the runner. A firing between tries
                // is in flight no longer.
                if self.loaded_ref().net.in_flight_summary().in_flight > 0 {
                    return;
                }
                match self.a_turn_more(went_on) {
                    Ok(true) => {
                        self.loaded_mut().went_on = true;
                        self.poke = true;
                    }
                    Ok(false) => self.at_rest(continuous, out),
                    Err(refusal) => self.stop_refused(refusal, out),
                }
            }
            // A firing that failed in the call that failed a key stops the
            // run, the key told first ([`tell_unasked`]).
            //
            // [`tell_unasked`]: Owner::tell_unasked
            Err(refusal) => {
                let key = refusal.answer.code == ErrorCode::KeyFailed;
                if !(key && self.stop_on_told(None, out)) {
                    self.stop_refused(refusal, out);
                }
            }
        }
    }

    /// Stops a running net whose landing told a failure that ends its run
    /// ([`stop_on_told`](Owner::stop_on_told)), before what comes next is
    /// served.
    pub(super) fn stop_if_failed(&mut self, out: &mut Vec<Outgoing>) {
        if !self.hosted && self.loaded.as_ref().is_some_and(|each| each.running.is) {
            self.stop_on_told(None, out);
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
        self.stop_failing("transition_failed", (error_type, message), None, out);
    }

    /// Stops a run on what its turn was refused with: `key_failed`, with
    /// the key as its `data`, for a key that failed as the turn changed a
    /// net a token carries (PROTOCOL.md §13.1), and else as
    /// [`stop_on`](Owner::stop_on) says.
    pub(super) fn stop_refused(&mut self, refusal: Refusal, out: &mut Vec<Outgoing>) {
        let (
            error_type,
            RpcError {
                code,
                message,
                data,
                ..
            },
        ) = (refusal.error_type, refusal.answer);
        let data = data.and_then(|data| match *data {
            ErrorData::Key(key) => Some(key),
            ErrorData::Overtaken { .. } | ErrorData::Refused(_) => None,
        });
        if code != ErrorCode::KeyFailed {
            self.stop_failing("transition_failed", (error_type, message), data, out);
            return;
        }
        // The error's words, its type said apart.
        let words = message
            .strip_prefix(&format!("{error_type}: "))
            .map_or_else(|| message.clone(), str::to_owned);
        self.stop_failing("key_failed", (error_type, words), data, out);
    }

    /// Tells a key that failed as a net a token carries changed where no
    /// request is answered with it (PROTOCOL.md §13.1): `key_failed`, after
    /// the change's own notifications, naming the innermost
    /// ([`innermost_first`](super::innermost_first)).
    pub(super) fn tell_key_failed(
        &mut self,
        refused: &petritype::KeyRefused,
        out: &mut Vec<Outgoing>,
    ) {
        let refused = super::innermost_first(refused);
        let data = self.loaded_ref().key_failure(&refused);
        let message = self.loaded_ref().read_out(&refused.to_string());
        push(
            out,
            Notification::KeyFailed {
                data,
                error_type: super::KEY_FAILED.to_owned(),
                message,
                marking_stamp: self.marking_stamp,
                running: self.loaded_ref().running.is,
                running_stamp: self.loaded_ref().running.stamp,
            },
        );
    }

    /// Tells a try due that a call of the runner's own could not launch,
    /// where neither an answer nor a stop tells it, after the change's own
    /// notifications: `thread_unavailable`, or `no_spawner` for one that no
    /// executor takes.
    pub(super) fn tell_unlaunched(
        &mut self,
        unlaunched: &super::Unlaunched,
        out: &mut Vec<Outgoing>,
    ) {
        let (path, nested_id) = unlaunched.address.clone();
        let message = unlaunched.message.clone();
        let firing = unlaunched.firing.1.get();
        let transition = unlaunched.transition.clone();
        let marking_stamp = self.marking_stamp;
        let running = self.loaded_ref().running;
        let told = if unlaunched.code == ErrorCode::NoSpawner {
            Notification::NoSpawner {
                error_type: super::NO_SPAWNER.to_owned(),
                message,
                firing,
                transition,
                path,
                nested_id,
                marking_stamp,
                running: running.is,
                running_stamp: running.stamp,
            }
        } else {
            Notification::ThreadUnavailable {
                error_type: super::THREAD_UNAVAILABLE.to_owned(),
                message,
                firing,
                transition,
                path,
                nested_id,
                marking_stamp,
                running: running.is,
                running_stamp: running.stamp,
            }
        };
        push(out, told);
    }

    /// Stops a run that could not go on, with `execution_stopped`,
    /// `reason`, and the error's type and words, and its `data`.
    fn stop_failing(
        &mut self,
        reason: &str,
        (error_type, message): (&str, String),
        data: Option<protocol::KeyFailure>,
        out: &mut Vec<Outgoing>,
    ) {
        self.halt();
        let running = self.running();
        push(
            out,
            Notification::ExecutionStopped {
                reason: reason.into(),
                error_type: Some(error_type.into()),
                message: Some(message),
                data,
                next_due: None,
                waiting: None,
                ended_because: None,
                reasons: None,
                waits_for: None,
                marking_stamp: self.marking_stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
        );
    }

    /// Stops a run that did not fail, `why` it ended, every reason and
    /// everything it waits for (PROTOCOL.md §6.3): `execution_stopped`, its
    /// `reason` by the first; and `waiting`, the one answer of what the loaded
    /// net waits for, with `next_due` where that is the clock.
    fn stop_for(
        &mut self,
        (reasons, waits_for): (Vec<petritype::EndReason>, Vec<petritype::WaitedFor>),
        waiting: Option<&petritype::Waiting>,
        out: &mut Vec<Outgoing>,
    ) {
        let net = &self.loaded_ref().net;
        let loaded = (net.id(), self.loaded_ref().name);
        let next_due = match waiting {
            Some(petritype::Waiting::Clock(_)) => next_due_of(net),
            _ => None,
        };
        let said = waiting.map(|waiting| super::waiting::wire(net, &[], None, loaded, waiting));
        let named: Vec<protocol::WaitedFor> = waits_for
            .iter()
            .map(|each| super::waiting::waited_for(net, loaded, each))
            .collect();
        let primary = reasons.first().copied();
        self.halt();
        let running = self.running();
        push(
            out,
            Notification::ExecutionStopped {
                reason: match primary {
                    Some(petritype::EndReason::InstantReached) => "until_reached",
                    Some(petritype::EndReason::Waiting) => "waiting",
                    _ => "no_enabled_transitions",
                }
                .into(),
                error_type: None,
                message: None,
                data: None,
                next_due,
                waiting: said,
                ended_because: primary.map(super::waiting::end_reason),
                reasons: Some(
                    reasons
                        .into_iter()
                        .map(super::waiting::end_reason)
                        .collect(),
                ),
                waits_for: (!named.is_empty()).then_some(named),
                marking_stamp: self.marking_stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
        );
    }

    /// Why a run of the loaded net, given `until`, that found nothing to do ends
    /// ([`Net::why_a_run_ends`]), `waiting` the one answer of what the net waits
    /// for. Where a guard, a filter or a priority panics as that is read, only
    /// what that answer says is known.
    fn why_at_rest(
        &self,
        until: Option<petritype::SystemTime>,
        waiting: Option<&petritype::Waiting>,
    ) -> (Vec<petritype::EndReason>, Vec<petritype::WaitedFor>) {
        let net = &self.loaded_ref().net;
        let why = catch_unwind(AssertUnwindSafe(|| net.why_a_run_ends(until)));
        why.unwrap_or_else(|_| {
            let reason = match waiting {
                Some(_) => petritype::EndReason::Waiting,
                None => petritype::EndReason::AtRest,
            };
            (vec![reason], Vec::new())
        })
    }

    /// Whether a running net given `until`, on a clock that moves, has come
    /// to it: the clock reads it or later.
    fn until_reached(&self) -> bool {
        self.run_clock().is_some_and(|(until, now)| now >= until)
    }

    /// A running net's `until` and its clock's reading, on a clock that
    /// moves.
    fn run_clock(&self) -> Option<(petritype::SystemTime, petritype::SystemTime)> {
        let loaded = self.loaded.as_ref().filter(|loaded| loaded.running.is)?;
        let until = loaded.until?;
        (loaded.net.clock_rate() != Some(0.0)).then(|| (until, loaded.net.now()))
    }

    /// As an input begins, before anything lands: a run whose clock has
    /// passed its `until` with its own firing in flight launches nothing
    /// more, as the library's run does that a firing held past its instant
    /// (`rules/time.md` 21). Any other in flight then says so as it lands
    /// ([`Net::in_a_run_until`]).
    pub(super) fn look_at_until(&mut self) {
        let passed = self.run_clock().is_some_and(|(until, now)| now > until);
        let loaded = self.loaded.as_mut().filter(|_| passed);
        if let Some(loaded) = loaded
            && let Some(turn) = &loaded.turn
        {
            loaded.over |= turn.outcome().is_none() && !turn.is_between_tries();
        }
    }

    /// [`ends_at_until`](Owner::ends_at_until) for a run a firing held past
    /// its `until`, which took no turn there: read in a piece of work of its
    /// own.
    fn ends_past_until(&mut self, out: &mut Vec<Outgoing>) {
        let _work = self.loaded_ref().net.piece_of_work();
        let work = self.loaded_ref().net.last_piece_of_work();
        self.ends_at_until(work, out);
    }

    /// A run on a clock that moves stops as its turn at `until` has ended,
    /// or once its own firing, in flight as `until` passed, has (PROTOCOL.md
    /// §6.3), naming, as the library's run does there, the first thing due
    /// by then that did not launch ([`Net::waiting_left_due`]), with what it
    /// waits for and `next_due`, as on a clock that stands still, and why it
    /// ended ([`Net::why_a_run_ends_at`]). It does not wait for a firing in
    /// flight that the run did not launch, and is not at rest beside one.
    /// Read on the answers of the turn's piece of work,
    /// `turn`, and what was asked since, asking none of it again; a choice
    /// that cannot be made there, or a guard, a filter or a priority that
    /// panics, stops it as one of a turn's does.
    fn ends_at_until(&mut self, turn: u64, out: &mut Vec<Outgoing>) {
        let loaded = self.loaded_ref();
        let net = &loaded.net;
        let until = loaded.until.unwrap_or_else(|| net.now());
        let act = "the run's next firing";
        let read = || {
            let left = net.waiting_left_due(until, turn)?;
            Ok((left, net.why_a_run_ends_at(until, turn)?))
        };
        let refusal = match catch_unwind(AssertUnwindSafe(read)) {
            Ok(Ok((left, why))) => {
                self.stop_for(why, left.as_ref(), out);
                return;
            }
            // A reading, which launches nothing.
            Ok(Err(failed)) => self.refusal(
                act,
                &[],
                (&NetError::SelectionFailed(failed), Done::default()),
            ),
            Err(panic) => panicked(self.loaded_ref(), act, (panic.as_ref(), Done::default())),
        };
        self.stop_refused(refusal, out);
    }

    /// Whether a running net whose turn fired nothing, with nothing in
    /// flight in its tree, takes a turn more before it is at rest, as the
    /// library's run takes a round more: where a turn more would launch, or
    /// reserve, something ([`Net::would_launch`]), as where the turn's
    /// choice ended a hold (`rules/nets-inside-nets.md` 21) that kept a net
    /// from launching, or where a timed transition or a try came due after
    /// the choice read the clock, as its questions were asked, so that the
    /// run stops only once nothing it can launch remains (`rules/firing.md`
    /// 4). Read in the turn's piece of work, asking nothing again: where
    /// the loaded net holds nets, since only a net that holds nets holds
    /// one still; and in a net that holds none where its clock moves and
    /// one of its transitions declares a timing or more than one try
    /// (`comes_due`), since only then can something come due as a turn
    /// looks. Never where the turn before went on so (`went_on`): a reading
    /// the next choice did not bear out ends the run rather than spins.
    ///
    /// # Errors
    ///
    /// What the next turn's choice would meet, and stop the run with: a
    /// choice that cannot be made, or a guard, a filter or a priority that
    /// panics.
    fn a_turn_more(&self, went_on: bool) -> Result<bool, Refusal> {
        let loaded = self.loaded_ref();
        let net = &loaded.net;
        let reads =
            !loaded.holding.is_empty() || (loaded.comes_due && net.clock_rate() != Some(0.0));
        if went_on || !reads {
            return Ok(false);
        }
        let act = "the run's next firing";
        match catch_unwind(AssertUnwindSafe(|| net.would_launch())) {
            Ok(Ok(launches)) => Ok(launches),
            // A reading, which launches nothing.
            Ok(Err(failed)) => Err(self.refusal(
                act,
                &[],
                (&NetError::SelectionFailed(failed), Done::default()),
            )),
            Err(panic) => Err(panicked(
                self.loaded_ref(),
                act,
                (panic.as_ref(), Done::default()),
            )),
        }
    }

    /// The loaded net no longer runs, and its run's `until` and a failure
    /// it had yet to stop on go with it.
    pub(super) fn halt(&mut self) {
        let loaded = self.loaded_mut();
        loaded.running.set(false);
        loaded.until = None;
        loaded.until_turn = None;
        loaded.over = false;
        loaded.failed_while_running = None;
        loaded.key_landed = None;
    }

    /// A running net found nothing to launch and nothing in flight: at
    /// rest, it says what it waits for as the library's run that ends there
    /// does ([`Net::waiting_at_rest`](petritype::Net::waiting_at_rest)).
    ///
    /// Given `until`, on a clock that stands still, the run advances the
    /// clock, as the library's run does: to the next thing due, where that
    /// is at or before `until`, and goes on with a tick, or else to `until`,
    /// and stops, `until_reached`; an advance refused, for something due
    /// that it cannot bring about, stops it `waiting` for the clock for
    /// that, beside a reservation where there is one. Each advance is told
    /// by its `clock` and `enabled` first. On a clock that moves, short of
    /// `until`, the run goes on, its timer set for the next thing due or
    /// `until` ([`wake_in`](Owner::wake_in)), a `"24/7"` net idling meanwhile
    /// unless it waits for the clock.
    ///
    /// Without `until`, a net that waits for the clock, beside a
    /// reservation or not, on a clock that moves, goes on and does not
    /// idle, as the library's run sleeps and does what is due there.
    /// Otherwise a `"24/7"` net idles, `idle` carrying `next_due` and what it
    /// waits for, and any other stops ([`stop_for`](Owner::stop_for)).
    fn at_rest(&mut self, continuous: bool, out: &mut Vec<Outgoing>) {
        let loaded = self.loaded_ref();
        let net = &loaded.net;
        let still = net.clock_rate() == Some(0.0);
        let next_due = catch_unwind(AssertUnwindSafe(|| net.next_due()))
            .ok()
            .flatten();
        // What the net waits for, worked out once, where it is needed, in
        // the turn's piece of work.
        let waiting = || {
            catch_unwind(AssertUnwindSafe(|| net.waiting()))
                .ok()
                .flatten()
        };
        // Something due later, whatever the net says it waits for: what is
        // due already in a net a firing holds goes before it there.
        let sleeps = !still
            && catch_unwind(AssertUnwindSafe(|| net.due_later())).is_ok_and(|due| due.is_some());
        if sleeps {
            return;
        }
        if let Some(until) = loaded.until {
            if !still {
                if continuous {
                    let waiting = waiting();
                    self.idle(next_due, waiting, out);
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
                        let why = self.why_at_rest(Some(until), None);
                        self.stop_for(why, None, out);
                    }
                }
                Err(_) => {
                    let net = &self.loaded_ref().net;
                    let stuck = catch_unwind(AssertUnwindSafe(|| net.waiting_at_rest(Some(until))))
                        .ok()
                        .flatten();
                    let why = self.why_at_rest(Some(until), stuck.as_ref());
                    self.stop_for(why, stuck.as_ref(), out);
                }
            }
            return;
        }
        let waiting = waiting();
        if continuous {
            self.idle(next_due, waiting, out);
            return;
        }
        let why = self.why_at_rest(None, waiting.as_ref());
        self.stop_for(why, waiting.as_ref(), out);
    }

    /// `idle`, once per idle spell, with the next time anything is due and
    /// what the net waits for, `waiting`.
    fn idle(
        &mut self,
        next_due: Option<petritype::SystemTime>,
        waiting: Option<petritype::Waiting>,
        out: &mut Vec<Outgoing>,
    ) {
        if self.loaded_ref().idle {
            return;
        }
        let loaded = self.loaded_mut();
        loaded.idle = true;
        let now = loaded.net.now();
        let (named, running) = ((loaded.net.id(), loaded.name), loaded.running);
        let waiting =
            waiting.map(|waiting| super::waiting::wire(&loaded.net, &[], None, named, &waiting));
        push(
            out,
            Notification::Idle {
                idle_since: iso8601(now),
                next_due: next_due.map(iso8601),
                waiting,
                marking_stamp: self.marking_stamp,
                running: running.is,
                running_stamp: running.stamp,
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

/// Whether the try of `firing`, between tries in `inner`, a net of the tree
/// of the loaded net `outer`, is due and waits for a thread alone, which a
/// firing in flight in the tree may give back: its transition is switched
/// on and runs on a thread, `inner` is held still by nothing around it, and
/// the call does not fit what is left of the limit in force in the tree, or
/// a thread was refused.
fn try_waits_for_a_thread(
    outer: &Net,
    inner: &Net,
    firing: &petritype::FiringBetweenTries,
) -> bool {
    if firing.next_try_at > inner.now() || !inner.is_switched_on(firing.transition) {
        return false;
    }
    let Some((_, info)) = inner.transitions().find(|(id, _)| *id == firing.transition) else {
        return false;
    };
    let held = inner.id() != outer.id() && !outer.net_held_by(inner.id()).is_empty();
    info.runs == petritype::Runs::Thread
        && !held
        && Room::of(outer).waits(false, info.per_thread, true, 1)
        && outer.in_flight_summary().in_flight > 0
}

/// The act and the refusal of a launch in `net`, which a firing holds, of the
/// transition or the reserved firing `named`, where it hands the value
/// `given` to a transition with no transition function, as the library
/// refuses it in a net it may reach. `None` for a launch that names neither
/// or hands nothing: the hold alone refuses that.
fn handed_to_no_function(
    net: &Net,
    named: (Option<&str>, Option<u64>),
    given: &petritype::control::Value,
) -> Option<(String, NetError)> {
    if given.is_none() {
        return None;
    }
    let (transition, firing, what) = match named {
        (Some(name), _) => (net.transition_named(name)?, None, format!("{name:?}")),
        (None, number) => {
            let firing = FiringId::new(number?);
            let reserved = net.firings_reserved();
            let found = reserved.iter().find(|each| each.firing == firing)?;
            (found.transition, Some(firing), format!("firing {firing}"))
        }
    };
    let (_, info) = net.transitions().find(|(id, _)| *id == transition)?;
    (info.runs == petritype::Runs::None).then(|| {
        let error = NetError::LaunchValueForNoFunction {
            transition,
            name: info.name.to_owned(),
            firing,
        };
        (format!("launching {what}"), error)
    })
}

/// Whether `firing`, just launched in a net inside `outer`, last found at
/// `known`, lands within its launch: its transition function runs inline, or
/// it has none (PROTOCOL.md §5.1).
fn lands_at_launch(
    outer: &Net,
    firing: &Firing,
    known: Option<&[crate::protocol::PathStep]>,
) -> bool {
    use petritype::Runs;
    super::address::locate(outer, firing.net(), known).is_some_and(|(_, net)| {
        net.transitions().any(|(id, info)| {
            id == firing.transition() && matches!(info.runs, Runs::Inline | Runs::None)
        })
    })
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
            cancel_asked: longest.cancel_asked,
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
                amounts: Vec::new(),
                note: None,
                kind: None,
                error: None,
                // Every cancel of all under way here is a `reset`'s or a
                // `load`'s, which ends each firing it asks before any answer
                // is written.
                cancel_asked: false,
            };
        };
        let (status, produced, amounts, note, kind, error) = match &end.how {
            Ok((produced, amounts, note)) => (
                FiringStatus::Landed,
                Some(produced.clone()),
                amounts.clone(),
                note.clone(),
                None,
                None,
            ),
            Err((kind, error)) => (
                FiringStatus::Failed,
                None,
                Vec::new(),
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
            amounts,
            note,
            kind,
            error,
            cancel_asked: false,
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

/// The words of an error of the net's own code, `text`, that `act` met
/// (PROTOCOL.md §6.3), saying what it had `done` by then ([`Done::when`]).
fn met_an_error(act: &str, done: Done, text: &str) -> String {
    format!("{act} met an error {}: {text}", done.when())
}

/// The refusal of a launch `act` whose net's own code panicked: a guard, a
/// filter, a priority, a selector, a token's copy or an observer, after
/// what it had `done`, the request applied where that stands
/// ([`Done::applies`]); or, for a key that failed as the change was made,
/// [`Refusal::key_failed`].
pub(super) fn panicked(
    loaded: &Loaded,
    act: &str,
    (payload, done): (&(dyn std::any::Any + Send), Done),
) -> Refusal {
    if let Some(refused) = payload.downcast_ref::<petritype::KeyRefused>() {
        return Refusal::key_failed(loaded, refused);
    }
    Refusal {
        answer: RpcError {
            applied: done.applies(&ErrorCode::NetFunctionFailed),
            ..RpcError::new(
                ErrorCode::NetFunctionFailed,
                met_an_error(
                    act,
                    done,
                    &loaded.read_out(&format!(
                        "the net's own code panicked: {}",
                        panic_message(payload)
                    )),
                ),
            )
        },
        error_type: "panic",
    }
}

#[cfg(test)]
mod tests {
    use super::super::Input;
    use super::*;
    use crate::protocol::Request;
    use crate::registry::{NetEntry, Params};
    use petritype::{NetBuilder, Stepping};
    use serde_json::{Value, json};

    /// An owner with a place of tanks loaded, each a net with a `Level`,
    /// keyed by its sum, a key function that panics below empty.
    fn loaded() -> Owner {
        let tanks = |_: &Params| {
            let mut inner = NetBuilder::new();
            let level = inner.place::<i64>("Level");
            inner.port(level);
            inner.seed(level, [1]);
            let tank = inner.build().expect("a tank");
            let mut b = NetBuilder::new();
            b.exposed();
            let tanks = b.place_nested::<Net>("Tanks");
            b.stepping(tanks, Stepping::Passive);
            b.key(tanks, "level", move |tank: &Net| {
                let total: i64 = tank
                    .tokens(level.id())
                    .map(|(id, _)| *tank.token::<i64>(level.id(), id).expect("an amount"))
                    .sum();
                assert!(total >= 0, "a tank below empty");
                total
            });
            b.seed(tanks, [tank]);
            let mut net = b.build().expect("tanks");
            net.check_kept_answers(false);
            Ok(net)
        };
        let mut owner = Owner::new(
            vec![NetEntry::new("tanks", tanks)],
            Default::default(),
            Duration::from_secs(30),
        );
        owner.handle(Input::Request(Request {
            id: "1".into(),
            method: "load".into(),
            params: json!({"net": "tanks"}),
        }));
        owner
    }

    /// The key a change of the tank's net fails, made on the loaded net.
    fn failed_key(owner: &mut Owner) -> petritype::KeyRefused {
        let net = &mut owner.loaded_mut().net;
        let tanks = net.place_named("Tanks").expect("Tanks");
        let (tank, _) = net.tokens(tanks).next().expect("a tank");
        let caught = catch_unwind(AssertUnwindSafe(|| {
            net.nested_scope(tanks, tank, |nets| {
                let level = nets[0].1.place_ref::<i64>("Level").expect("Level");
                nets[0].1.put(level, -10);
            })
        }));
        *caught
            .expect_err("the key fails")
            .downcast::<petritype::KeyRefused>()
            .expect("a key's failure")
    }

    fn lines(out: Vec<Outgoing>) -> Vec<Value> {
        out.into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    /// An answer that waits for two firings, one whose end failed a key and
    /// one whose next try could not launch, is that refusal, and the key is
    /// told before it by a `key_failed` notification.
    #[test]
    fn a_key_held_for_an_answer_that_a_refused_try_gives_is_told_beside_it() {
        let mut owner = loaded();
        let refused = failed_key(&mut owner);
        owner.loaded_mut().waits.push(Waiting {
            id: "7".into(),
            firings: Vec::new(),
            reserved: Vec::new(),
            wait: true,
            keys_failed: vec![refused],
            unlaunched: Some((ErrorCode::ThreadUnavailable, "no thread".into())),
        });
        let mut out = Vec::new();
        owner.answer_waits(&mut out);
        let lines = lines(out);
        assert_eq!(lines.len(), 2, "{lines:#?}");
        assert_eq!(lines[0]["method"], "key_failed");
        assert_eq!(
            lines[1],
            json!({"id": "7", "error": {"message": "no thread", "code": "thread_unavailable"}})
        );
    }

    thread_local! {
        /// How many threads the net of the test on this thread still gets.
        static THREADS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// A try due that a call on a net inside could not launch is that
    /// net's firing, named as its answer names it: by the levels to the net
    /// asked, then the refusal's own way.
    #[test]
    fn a_try_refused_a_thread_in_a_call_on_a_net_inside_is_that_net_s() {
        fn starter(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
            if THREADS.replace(THREADS.get().saturating_sub(1)) == 0 {
                return Err(std::io::Error::other("no threads here"));
            }
            std::thread::spawn(work);
            Ok(())
        }
        THREADS.set(1);
        let mut till = NetBuilder::new();
        let orders = till.place::<u32>("Orders");
        till.seed(orders, [7]);
        let charge = till
            .transition(
                "Charge",
                (petritype::TakeArc::new(orders).named("order"),),
                (),
                |_: petritype::Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
            )
            .tries(2)
            .wait_between_tries(petritype::Timing::after(Duration::ZERO))
            .id();
        let mut b = NetBuilder::new();
        let place = b.subnet_place("Till", till.build().unwrap());
        let mut net = b.build().unwrap();
        let error = net
            .subnet_scope(place.id(), |till| {
                till.set_thread_starter(starter);
                till.fire_with(charge, Launch::WAIT)
            })
            .expect("the subnet")
            .expect_err("its second try gets no thread");
        let id = net.subnet(place.id()).unwrap().id();

        let mut owner = loaded();
        owner.install(0, Params::default(), None, net);
        let levels = [Level::Subnet { place: place.id() }];
        let unlaunched = owner.loaded_ref().unlaunched(&levels, &error).unwrap();
        assert_eq!(unlaunched.firing, (id, FiringId::new(1)));
        assert_eq!(unlaunched.transition, "Charge");
        let path = serde_json::to_value(unlaunched.address.0).unwrap();
        assert_eq!(path, json!([{"place": "Till"}]));
        assert_eq!(unlaunched.address.1, Some(id.to_string()));
        assert_eq!(unlaunched.code, ErrorCode::ThreadUnavailable);
    }
}
