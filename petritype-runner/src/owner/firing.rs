//! The firing cycle (PROTOCOL.md §6.3): `fire`, `step` and a press that
//! fires launch through the library's own calls and are answered at
//! launch, or, with `wait`, once what they launched has ended; a body's
//! return lands its firing; a running net fires one transition at a time.

use std::num::{NonZeroU32, NonZeroUsize};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Instant;

use petritype::{
    BodyPanicked, Firing, FiringId, Launch, Net, NetError, NetId, Outcome, SystemTime,
};

use crate::errors::{CoreError, code_of};
use crate::protocol::{ErrorCode, Fired, FiringStatus, Firings, Notification};
use crate::registry::Hosting;
use crate::time::iso8601;

use super::address::inner_address;
use super::args::{Args, flag, optional_string};
use super::events::AfterLaunch;
use super::room::{Room, share};
use super::{Loaded, Outgoing, Owner, RpcError, Waiting, lock, panic_message, push, respond};

/// A launching call that launched nothing: the answer that says why, and,
/// for a run that meets it, the word its `execution_stopped` gives.
pub(super) struct Refusal {
    pub(super) answer: RpcError,
    error_type: &'static str,
}

/// A firing inside a net within the loaded one that an unnamed `fire`
/// launched, and when: how long it took is counted from here.
pub(super) type InnerStart = Option<((NetId, FiringId), Instant)>;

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
        now: SystemTime,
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
                let called = self.call(now, out, |net| net.fire_with(transition, launch));
                self.launched(&act, called)?
            }
            None => self
                .fire_choice("a firing", now, out)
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
        now: SystemTime,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let wait = flag(args, "wait")?;
        let launch = self.launch();
        let called = self.call(now, out, |net| net.step_with(launch));
        let firings = self.launched("a step", called)?;
        self.answer(id, firings, wait, out);
        Ok(())
    }

    /// Calls the loaded net with `call`, a call that may launch, and tells
    /// what it did, what it landed first included, whatever it came to. A
    /// panic of the net's own code is caught and handed back.
    pub(super) fn call<R>(
        &mut self,
        now: SystemTime,
        out: &mut Vec<Outgoing>,
        call: impl FnOnce(&mut Net) -> R,
    ) -> std::thread::Result<R> {
        let net = &mut self.loaded_mut().net;
        let called = catch_unwind(AssertUnwindSafe(|| call(net)));
        self.tell_now(now, None, None, out);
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
    /// sets the launch left are taken just before that body runs, to be told
    /// after its `launched`, and the heartbeat reads the tree as that launch
    /// left it while the body runs within the call.
    pub(super) fn fire_choice(
        &mut self,
        act: &str,
        now: SystemTime,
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
                    Some(firing.net()),
                    &room,
                ));
                *lock(status) = in_flight_now(outer, names, inner);
                started = Some((key, Instant::now()));
            })
        }));
        self.tell_now(now, after.as_ref(), started, out);
        match called {
            Ok(Ok(fired)) => Ok(fired),
            Ok(Err(error)) => Err(self.refusal(act, &error)),
            Err(panic) => Err(panicked(act, panic.as_ref())),
        }
    }

    /// Answers request `id`, which launched `firings`, in launch order: at
    /// once, or with `wait` once each has ended, when it has not yet.
    pub(super) fn answer(
        &mut self,
        id: &str,
        firings: Vec<Firing>,
        wait: bool,
        out: &mut Vec<Outgoing>,
    ) {
        let loaded = self.loaded_mut();
        let firings: Vec<_> = firings
            .iter()
            .map(|firing| {
                let key = (firing.net(), firing.id());
                let name = if firing.net() == loaded.net.id() {
                    loaded.names.transition(firing.transition())
                } else {
                    loaded.inner.get(&firing.net()).map_or_else(
                        || firing.transition().to_string(),
                        |record| record.names.transition(firing.transition()),
                    )
                };
                (key, name)
            })
            .collect();
        loaded.waits.push(Waiting {
            id: id.to_owned(),
            firings,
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
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut loaded.waits)
            .into_iter()
            .partition(|each| {
                !each.wait
                    || each
                        .firings
                        .iter()
                        .all(|(key, _)| loaded.ends.contains_key(key))
            });
        loaded.waits = waiting;
        for each in ready {
            let firings = each
                .firings
                .iter()
                .map(|(key, name)| loaded.fired(*key, name))
                .collect();
            respond(
                out,
                &each.id,
                Firings {
                    firings,
                    marking_version,
                    running: loaded.running,
                },
            );
        }
    }

    /// Lands every firing of the loaded net whose body has returned, fails
    /// every one whose time is up, and tells what that changed
    /// ([`Net::catch_up`]): a function the engine abandoned that returned
    /// among it.
    pub(super) fn catch_up(&mut self, now: SystemTime, out: &mut Vec<Outgoing>) {
        if self.hosted || self.loaded.is_none() {
            return;
        }
        let net = &mut self.loaded_mut().net;
        let caught = catch_unwind(AssertUnwindSafe(|| net.catch_up()));
        self.tell_now(now, None, None, out);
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
    /// stops on its own firing's failure, on a refusal or a failing choice
    /// it meets itself, and when nothing could launch with nothing in
    /// flight: `idle` once per spell for a `"24/7"` net, which keeps
    /// running, and `execution_stopped` for any other. With nothing to
    /// launch and something in flight, it waits for a landing. A turn that
    /// ended within its call, inline or inside, asks for a tick before the
    /// next ([`wants_tick`](Owner::wants_tick)).
    pub(super) fn drive(&mut self, now: SystemTime, out: &mut Vec<Outgoing>) {
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        // A hosted net is the host program's to fire, running or not.
        if self.hosted || !loaded.running {
            return;
        }
        if let Some(turn) = &loaded.turn {
            let Some(outcome) = turn.outcome().cloned() else {
                return;
            };
            loaded.turn = None;
            if let Outcome::Failed(failed) = outcome {
                self.stop_on_failure(&failed, out);
                return;
            }
        }
        if self.poke {
            return;
        }
        let continuous = self.nets[loaded.entry].hosting == Hosting::Continuous;
        match self.fire_choice("the run's next firing", now, out) {
            Ok(Some(firing)) => {
                self.loaded_mut().idle = false;
                match firing.outcome() {
                    None => self.loaded_mut().turn = Some(firing),
                    Some(Outcome::Failed(failed)) => {
                        let failed = failed.clone();
                        self.stop_on_failure(&failed, out);
                    }
                    Some(_) => self.poke = true,
                }
            }
            Ok(None) => {
                if self.loaded_ref().flights.is_empty() {
                    self.quiescent(continuous, now, out);
                }
            }
            Err(refusal) => self.stop_on(refusal.error_type, refusal.answer.message, out),
        }
    }

    /// Stops a run whose own firing failed, saying how, in the words its
    /// `failed` was told with.
    fn stop_on_failure(&mut self, failed: &petritype::FiringFailed, out: &mut Vec<Outgoing>) {
        let panicked = failed.error.downcast_ref::<BodyPanicked>().is_some();
        let key = (failed_net(failed, self.loaded_ref()), failed.firing);
        let message = match self.loaded_ref().ends.get(&key).map(|end| &end.how) {
            Some(Err((_, error))) => error.clone(),
            _ => failed.error.to_string(),
        };
        self.stop_on(if panicked { "panic" } else { "error" }, message, out);
    }

    /// Stops a run that could not go on, with `execution_stopped`, reason
    /// `transition_failed`, and `error_type` and `message` saying why.
    pub(super) fn stop_on(&mut self, error_type: &str, message: String, out: &mut Vec<Outgoing>) {
        self.loaded_mut().running = false;
        push(
            out,
            Notification::ExecutionStopped {
                reason: "transition_failed".into(),
                error_type: Some(error_type.into()),
                message: Some(message),
                marking_version: self.marking_version,
                running: false,
            },
        );
    }

    /// A running net found nothing to launch and nothing in flight: `idle`
    /// once per spell for a `"24/7"` net, which keeps running, and
    /// `execution_stopped` for any other, which stops.
    fn quiescent(&mut self, continuous: bool, now: SystemTime, out: &mut Vec<Outgoing>) {
        if continuous {
            if !self.loaded_ref().idle {
                self.loaded_mut().idle = true;
                push(
                    out,
                    Notification::Idle {
                        idle_since: iso8601(now),
                        marking_version: self.marking_version,
                        running: true,
                    },
                );
            }
            return;
        }
        self.loaded_mut().running = false;
        push(
            out,
            Notification::ExecutionStopped {
                reason: "no_enabled_transitions".into(),
                error_type: None,
                message: None,
                marking_version: self.marking_version,
                running: false,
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
        in_flight: summary.in_flight,
        abandoned: summary.abandoned,
        longest,
    }
}

impl Loaded {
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
                kind: None,
                error: None,
            };
        };
        let (status, produced, kind, error) = match &end.how {
            Ok(produced) => (FiringStatus::Landed, Some(produced.clone()), None, None),
            Err((kind, error)) => (
                FiringStatus::Failed,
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

/// The room as an inner launch left it, read at that launch: the bodies of
/// the loaded net `outer` still in flight, as the lines have told them,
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
