//! The requests that change the net: `load`, `reset`, `inject`, `press`,
//! and the switches and parameters.

use std::collections::{HashMap, VecDeque};
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};

use petritype::control::Pressed;
use petritype::{
    AmountAct, Clock, Command, CommandError, Event, JsonCommand, Net, NetError, NetId, PlaceId,
    PressError,
};
use serde_json::{Value, json};

use crate::errors::{CoreError, Named, code_of, of_nets_not_loaded, renamed};
use crate::protocol::{self, ErrorCode, Notification};
use crate::registry::Params;
use crate::translate::{self, Names};

use super::address::{Found, Target, descend_mut};
use super::args::{Args, optional, port_arg, string_arg, threads_arg};
use super::clock::{self, clock_arg};
use super::dispatch::Method;
use super::events::enablings;
use super::firing::{Done, LAUNCH, panicked};
use super::lifted::Lifted;
use super::placed::{self, Watched};
use super::reads::resolve_place;
use super::refused::{Reason, encapsulated_around, write_refused};
use super::room::Room;
use super::{
    Carried, Loaded, Outgoing, Owner, ProgressKept, RpcError, comes_due, holding, panic_message,
    path_text, push, respond, seats_of,
};

/// How a refusal names an `inject`.
const ACT: &str = "an inject";

impl Owner {
    /// `inject {place, port?, token, path?, nested_id?}`: the token decoded
    /// into the named net's place and appended (PROTOCOL.md §6.4, §12.3), or
    /// into the port `port` of its subnet place `place` (§12.7), which the
    /// net that holds the subnet place tells of. Into an inner net it goes
    /// through `nested_scope` or `subnet_scope` at every level, so its
    /// `added` comes out `nested`, and the answer carries that net's stamp
    /// and its address, `path` and `nested_id`. The scopes shield a net
    /// inside an encapsulated net, so such an inject answers
    /// `encapsulated_net`. A refused inject tells every reason, the first
    /// leading ([`Owner::put_json`]).
    ///
    /// With no `token`, into a net that has a quantitative place, it is of an amount
    /// ([`Owner::write_amount`]).
    pub(super) fn inject(
        &mut self,
        id: &str,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let place = string_arg(args, "place")?.to_owned();
        let port = port_arg(args)?.map(str::to_owned);
        if args.get("token").is_none() && self.addresses_an_amount(args) {
            return self.write_amount(id, args, Method::Inject, out);
        }
        let token = args
            .get("token")
            .cloned()
            .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "inject needs a \"token\""))?;
        let no_event = || RpcError {
            applied: true,
            ..RpcError::new(ErrorCode::Internal, "the token was added without an event")
        };
        let (target, held) = self.target_and_hold(args, Method::Inject)?;
        let held = held.is_some();
        match target {
            Target::Outer => {
                let put = catch_unwind(AssertUnwindSafe(|| {
                    self.put_json((None, false), (&place, port.as_deref()), token)
                }));
                self.injected(put, (None, ACT), out)??;
                let flushed = self.tell_now(out);
                let added = added_to(None, &flushed.events).ok_or_else(no_event)?;
                self.respond_with_run(
                    out,
                    id,
                    json!({"status": "injected", "id": added, "marking_stamp": self.marking_stamp}),
                );
            }
            Target::Inner(found) => {
                let put = catch_unwind(AssertUnwindSafe(|| {
                    self.put_json((Some(&found), held), (&place, port.as_deref()), token)
                }));
                self.injected(put, (Some(found.nested_id), ACT), out)??;
                let flushed = self.tell_now(out);
                let added =
                    added_to(Some(found.nested_id), &flushed.events).ok_or_else(no_event)?;
                let stamp = self
                    .loaded_ref()
                    .inner
                    .get(&found.nested_id)
                    .map_or(0, |inner| inner.marking_stamp);
                // A result about an inner net carries its address
                // (PROTOCOL.md §12.3, §12.5).
                self.respond_with_run(
                    out,
                    id,
                    json!({"status": "injected", "id": added, "marking_stamp": stamp,
                           "path": found.path, "nested_id": found.nested_id.to_string()}),
                );
            }
        }
        Ok(())
    }

    /// Whether the net `args` address has a quantitative place, its own or a port of
    /// one of its subnets, so that an `inject` with no token may be of an amount.
    fn addresses_an_amount(&mut self, args: &Args) -> bool {
        let Ok((target, _)) = self.target_and_hold(args, Method::Inject) else {
            return false;
        };
        let levels = match &target {
            Target::Outer => &[][..],
            Target::Inner(found) => &found.levels,
        };
        let net = super::address::descend(&self.loaded_ref().net, levels);
        net.is_some_and(|net| {
            net.places()
                .any(|(place, _)| net.any_level(place).is_some())
        })
    }

    /// Writes the number of a quantitative place from outside every net (PROTOCOL.md
    /// §6.4), at the places where `inject` puts a token and no other: an `inject
    /// {place, port?, amount}` adds the amount, a `remove_amount` takes it away and a
    /// `set_amount` makes what is present that number. Done whole or refused whole,
    /// every reason told; a place of tokens and no `amount` are `invalid_params`.
    pub(super) fn write_amount(
        &mut self,
        id: &str,
        args: &Args,
        method: Method,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let place = string_arg(args, "place")?.to_owned();
        let port = port_arg(args)?.map(str::to_owned);
        let (act, status) = match method {
            Method::RemoveAmount => (AmountAct::Remove, "removed"),
            Method::SetAmount => (AmountAct::Set, "set"),
            _ => (AmountAct::Add, "injected"),
        };
        let (target, held) = self.target_and_hold(args, method)?;
        let found = match target {
            Target::Outer => None,
            Target::Inner(found) => Some(found),
        };
        let within = found.as_ref().map(|found| found.nested_id);
        let write = (method.act(), act, args.get("amount"));
        let written = catch_unwind(AssertUnwindSafe(|| {
            let into = (found.as_ref(), held.is_some());
            self.put_amount(into, (&place, port.as_deref()), write)
        }));
        self.injected(written, (within, method.act()), out)??;
        self.tell_now(out);
        let mut answer = json!({"status": status});
        self.address_answer(&mut answer, found.as_ref());
        self.respond_with_run(out, id, answer);
        Ok(())
    }

    /// Adds to `answer`, of a write into the net `found` names, the loaded net for
    /// none, that net's stamp, and its address where it is a net inside (PROTOCOL.md
    /// §12.3).
    fn address_answer(&self, answer: &mut Value, found: Option<&Found>) {
        let Some(found) = found else {
            answer["marking_stamp"] = json!(self.marking_stamp);
            return;
        };
        let record = self.loaded_ref().inner.get(&found.nested_id);
        answer["marking_stamp"] = json!(record.map_or(0, |inner| inner.marking_stamp));
        answer["path"] = json!(found.path);
        answer["nested_id"] = json!(found.nested_id.to_string());
    }

    /// The write `act`, which `named` names, of what is `given` for an amount at
    /// `place` of the net `found` names, or at the port `port` of its subnet place
    /// `place`, as [`put_json`](Owner::put_json) puts a token there.
    fn put_amount(
        &mut self,
        (found, held): (Option<&Found>, bool),
        (place, port): (&str, Option<&str>),
        (named, act, given): (&'static str, AmountAct, Option<&Value>),
    ) -> Result<(), RpcError> {
        let levels = found.map_or(&[][..], |found| &found.levels);
        let lost = || lost(found);
        let loaded = self.loaded_ref();
        let way = loaded.way(levels).ok_or_else(lost)?;
        let net = way[way.len() - 1];
        let at = resolve_place(net, place, port)?;
        let said = match port {
            None => format!("place {place:?}"),
            Some(port) => format!("port {port:?} of subnet place {place:?}"),
        };
        if net.any_level(at).is_none() {
            let needs = match act {
                AmountAct::Add => ", and an inject there needs a \"token\"",
                _ => "",
            };
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{named} at {said} is refused: {said} holds tokens and is no quantitative \
                     place{needs}"
                ),
            ));
        }
        let given = given.ok_or_else(|| {
            let needs = format!("{named} at {said} needs an \"amount\"");
            RpcError::new(ErrorCode::InvalidParams, needs)
        })?;
        if held {
            let around = encapsulated_around(&way);
            let refused = net.reasons_against_amount(at, act, given, &around);
            let subnet = port.and_then(|_| net.place_named(place));
            return Err(self.refused_and_held(
                named,
                (found, held, subnet),
                (Vec::new(), &refused),
            ));
        }
        let net = &mut self.loaded_mut().net;
        let write = descend_mut(net, levels, |net| net.write_amount_given(at, act, given));
        write.ok_or_else(lost)?.map_err(|refused| {
            let reasons = refused.reasons();
            write_refused(self.loaded_ref().core_reasons(named, levels, reasons))
        })
    }

    /// The refusal of `act`, a write into the net `found` names, for `reasons`, for
    /// what the library `refused` it for, and, where it is `held`, for each firing
    /// that holds that net, or `subnet`, the subnet place whose port is written at,
    /// in the one order of holders. Those come before a read of an amount, the last
    /// the library tells of.
    fn refused_and_held(
        &self,
        act: &str,
        (found, held, subnet): (Option<&Found>, bool, Option<PlaceId>),
        (mut reasons, refused): (Vec<Reason>, &[NetError]),
    ) -> RpcError {
        let levels = found.map_or(&[][..], |found| &found.levels);
        let loaded = self.loaded_ref();
        let at = refused
            .iter()
            .position(|reason| {
                matches!(
                    reason,
                    NetError::SubnetHeld { .. } | NetError::AmountBeingRead { .. }
                )
            })
            .unwrap_or(refused.len());
        let (before, after) = refused.split_at(at);
        reasons.extend(loaded.core_reasons(act, levels, before));
        let found = found.filter(|_| held);
        if let Some(found) = found {
            reasons.extend(loaded.holding_reasons(act, found, subnet));
        }
        // Those that hold the port's subnet are told among the holders.
        let after = after
            .iter()
            .filter(|reason| found.is_none() || !matches!(reason, NetError::SubnetHeld { .. }));
        reasons.extend(loaded.core_reasons(act, levels, after));
        write_refused(reasons)
    }

    /// Appends one token, as JSON, to `place` of the net `found` names, the
    /// loaded net for none, or to the port `port` of its subnet place `place`
    /// (PROTOCOL.md §6.4, §12.7), so that the net tells of it, a port's under
    /// the subnet's id. Where a firing holds the net, `held`, a subnet held at
    /// a port or a net inside one included, no scope of the library's lends
    /// it, so it is read, and refuses the put. A put that is refused changes
    /// nothing, and tells every reason (§3).
    fn put_json(
        &mut self,
        (found, held): (Option<&Found>, bool),
        (place, port): (&str, Option<&str>),
        token: Value,
    ) -> Result<(), RpcError> {
        let levels = found.map_or(&[][..], |found| &found.levels);
        let lost = || lost(found);
        let loaded = self.loaded_ref();
        let way = loaded.way(levels).ok_or_else(lost)?;
        let net = way[way.len() - 1];
        let id = resolve_place(net, place, port)?;
        // Told alone, whatever else is given (§3).
        if net.any_level(id).is_some() {
            let refused = NetError::QuantitativePlace {
                place: id,
                name: port.unwrap_or(place).to_owned(),
                subnet: port.map(|_| place.to_owned()),
                act: "an inject at",
            };
            return Err(RpcError::core(CoreError::Net(&refused)));
        }
        let mut reasons = Vec::new();
        let tokens = match decoded(net, (place, port), token) {
            Ok(tokens) => Some(tokens),
            Err(unread @ CommandError::Net(NetError::InvalidToken { .. })) => {
                reasons.push(Reason::unread(unread.message_naming(None, None)));
                None
            }
            Err(refused) => return Err(RpcError::core(CoreError::Command(&refused))),
        };
        match tokens {
            Some(tokens) if !held => {
                let net = &mut self.loaded_mut().net;
                let put = descend_mut(net, levels, |net| {
                    let command = Command::Extend {
                        place: id,
                        tokens,
                        net: Some(net.id()),
                    };
                    net.apply(command).map(drop)
                });
                match put.ok_or_else(lost)? {
                    Ok(()) => Ok(()),
                    Err(CommandError::Net(refused)) => Err(write_refused(
                        self.loaded_ref()
                            .core_reasons(ACT, levels, refused.reasons()),
                    )),
                    Err(refused) => Err(RpcError::core(CoreError::Command(&refused))),
                }
            }
            tokens => {
                let refused = net.reasons_against_extend(id, tokens, &encapsulated_around(&way));
                let subnet = port.and_then(|_| net.place_named(place));
                Err(self.refused_and_held(ACT, (found, held, subnet), (reasons, &refused)))
            }
        }
    }

    /// What an inject's put into the net `within`, `None` for the loaded
    /// net, came to, after what the unwinding left in the log is told: a key
    /// of a token whose net the put changed that failed answered
    /// `key_failed`, the put standing (PROTOCOL.md §13.1), and any other
    /// panic of the net's own code `internal`, naming it. A scope that
    /// panics has indexed and lifted what it did. An observer that panics as
    /// it is told of the token leaves it in, and the request applied; a
    /// token that panics as it is read never went in.
    fn injected<R>(
        &mut self,
        put: std::thread::Result<R>,
        (within, act): (Option<NetId>, &str),
        out: &mut Vec<Outgoing>,
    ) -> Result<R, RpcError> {
        put.map_err(|payload| {
            let flushed = self.tell_now(out);
            // The token went in, and a key of a token whose net it changed
            // failed: the change stands (PROTOCOL.md §13.1).
            if let Some(refused) = payload.downcast_ref::<petritype::KeyRefused>() {
                return self.loaded_ref().key_failed(refused);
            }
            let stands = wrote_in(within, &flushed.events);
            broke(self.loaded_ref(), act, (payload.as_ref(), stands))
        })
    }

    /// `press {control, value?}` (PROTOCOL.md §6.6): the value read as the
    /// core's ([`translate::press_value`]), the control asked for its command
    /// by `Net::press_asked`, which checks the value against its kind, the
    /// command applied by `Net::press_applied`, as `Net::press_with` does,
    /// and its events told as `inject`'s are. A fire is judged against the
    /// thread limit: answered at launch, `pressed` with its firing, or
    /// refused as a named `fire` is, the press named as what was refused; a
    /// launch or a cancel likewise, as a `launch` or a `cancel`, a panic of
    /// the net's own code they meet included, `net_function_failed`. Any
    /// other command answers `pressed`, or is refused by the refusal's own
    /// code, and no command `nothing` with its reason. An unknown control is
    /// `unknown_control`, a value its kind cannot take `invalid_params`, and
    /// a function that refuses or panics `internal`, as does a panic while
    /// a command that launches nothing is applied. Outer-level only, as
    /// `Method::is_outer_only` has it.
    pub(super) fn press(
        &mut self,
        id: &str,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let control = string_arg(args, "control")?.to_owned();
        let value = translate::press_value(optional(args, "value"))
            .map_err(|message| RpcError::new(ErrorCode::InvalidParams, message))?;
        let net = &mut self.loaded_mut().net;
        // The control asked, then its command applied, each caught apart, so
        // that a panic of the control's own function is told apart from one
        // of the net's own code that its fire, launch or cancel meets. The
        // refusal boxed: it carries a net's, more than a closure's result
        // should hold.
        let asked = catch_unwind(AssertUnwindSafe(|| {
            net.press_asked(&control, value).map_err(Box::new)
        }));
        // A switch may let go of a try that came due while it was off, and a
        // parameter its wait names have one due in the past.
        let makes_due = matches!(
            &asked,
            Ok(Ok(Some(
                Command::SwitchOn { .. } | Command::SetParam { .. }
            )))
        );
        let cancels = matches!(&asked, Ok(Ok(Some(Command::Cancel { .. }))));
        let mut keys = Vec::new();
        let (pressed, launches) = match asked {
            Ok(Ok(command)) => {
                let launches = matches!(
                    command,
                    Some(Command::Fire { .. } | Command::Launch { .. } | Command::Cancel { .. })
                );
                let (applied, failed) = self.as_one_call(|owner| {
                    let net = &mut owner.loaded_mut().net;
                    catch_unwind(AssertUnwindSafe(|| {
                        net.press_applied(&control, command, LAUNCH)
                            .map_err(Box::new)
                    }))
                });
                keys = failed;
                (applied, launches)
            }
            Ok(Err(error)) => (Ok(Err(error)), false),
            Err(panic) => (Err(panic), false),
        };
        // A command's every change of a token is in the log, so the nets a
        // token it wrote carries are found as an inject's are.
        let own = self.loaded_mut().net.take_own_change();
        let (pressed, flushed) = self.tell_requested((pressed, &keys), out);
        let wrote = flushed.wrote();
        let done = Done::of(flushed.launches(), &own, cancels);
        let act = format!("a press of {control:?}");
        let pressed = match pressed {
            Ok(Ok(pressed)) => pressed,
            Ok(Err(error)) => match *error {
                // A fire control is refused as a named `fire` is, a launch
                // control as a `launch` is and a cancel control as a
                // `cancel` is, each naming the press.
                PressError::Fire(error) | PressError::Launch(error) | PressError::Cancel(error) => {
                    return Err(self.refusal(&act, &[], (&error, done)).answer);
                }
                // A write by every reason that holds, as an `inject` is.
                PressError::Write(refused) => {
                    let loaded = self.loaded_ref();
                    return Err(write_refused(loaded.core_reasons(
                        &act,
                        &[],
                        refused.reasons(),
                    )));
                }
                // Any other refusal by its own code, a function's in its own
                // words.
                error => {
                    let message = match &error {
                        PressError::Switch(refused) | PressError::SetParam(refused) => {
                            self.loaded_ref().said(&[], refused)
                        }
                        error => self.loaded_ref().read_out(&error.to_string()),
                    };
                    return Err(RpcError::new(code_of(CoreError::Press(&error)), message));
                }
            },
            // The net's own code its fire, launch or cancel met, as the
            // request's would be answered, naming the press.
            Err(panic) if launches || panic.is::<petritype::KeyRefused>() => {
                return Err(panicked(self.loaded_ref(), &act, (panic.as_ref(), done)).answer);
            }
            Err(panic) => {
                // The command's change stands where an observer panicked as
                // it was told of it.
                self.loaded_mut().let_go |= makes_due && wrote;
                return Err(RpcError {
                    applied: wrote,
                    ..RpcError::new(
                        ErrorCode::Internal,
                        self.loaded_ref().read_out(&format!(
                            "control {control:?} panicked: {}",
                            panic_message(panic.as_ref())
                        )),
                    )
                });
            }
        };
        self.loaded_mut().let_go |= makes_due;
        let running = self.running();
        let answer = match pressed {
            Pressed::Nothing(reason) => protocol::Pressed {
                status: "nothing".into(),
                reason: Some(reason),
                firings: None,
                reserved: None,
                marking_stamp: self.marking_stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
            // A fire control on a transition that waits for its launch
            // reserves, as a `fire` does, and its answer lists the firing
            // under `reserved`, as a `fire`'s does. A cancel control's
            // firing has failed, and is listed with its end, as a
            // `cancel`'s is.
            Pressed::Fired(firing) | Pressed::Launched(firing) | Pressed::Cancelled(firing) => {
                self.loaded_mut().let_go = true;
                let loaded = self.loaded_ref();
                let name = loaded.names.transition(firing.transition());
                let fired = loaded.fired((firing.net(), firing.id()), &name);
                let (firings, reserved) = if firing.is_reserved() {
                    (Vec::new(), Some(vec![fired]))
                } else {
                    (vec![fired], None)
                };
                protocol::Pressed {
                    status: "pressed".into(),
                    reason: None,
                    firings: Some(firings),
                    reserved,
                    marking_stamp: self.marking_stamp,
                    running: running.is,
                    running_stamp: running.stamp,
                }
            }
            _ => protocol::Pressed {
                status: "pressed".into(),
                reason: None,
                firings: None,
                reserved: None,
                marking_stamp: self.marking_stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
        };
        respond(out, id, answer);
        Ok(())
    }

    /// Applies `command`, a switch's or a parameter's, which `act` names,
    /// and tells what it did. A panic of the net's own code is `internal`,
    /// as an inject's is: an observer's as it was told of the change, which
    /// stands, or that of reading the parameter's value, which changed
    /// nothing.
    pub(super) fn apply(
        &mut self,
        act: &str,
        command: JsonCommand,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        // A switch may let go of a try that came due while it was off, and a
        // parameter its wait names have one due in the past.
        let makes_due = matches!(
            command,
            JsonCommand::SwitchOn { .. } | JsonCommand::SetParam { .. }
        );
        let net = &mut self.loaded_mut().net;
        let applied = catch_unwind(AssertUnwindSafe(|| net.apply_json(command)));
        if let Ok(Err(error)) = &applied {
            return Err(RpcError::core(CoreError::Command(error)));
        }
        let wrote = self.tell_now(out).wrote();
        self.loaded_mut().let_go |= makes_due && (applied.is_ok() || wrote);
        applied
            .map(drop)
            .map_err(|payload| broke(self.loaded_ref(), act, (payload.as_ref(), wrote)))
    }

    pub(super) fn load(
        &mut self,
        id: &str,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let invalid = |why: &str| RpcError::new(ErrorCode::InvalidParams, why);
        if optional(args, "net").is_none()
            && ["module", "function", "factory_params"]
                .iter()
                .any(|key| optional(args, key).is_some())
        {
            return Err(invalid(
                "the {module, function} form of load is Python's; a Rust runner loads {net, params, threads}",
            ));
        }
        let name = match args.get("net") {
            Some(Value::String(name)) => name.clone(),
            _ => return Err(invalid("load needs a string \"net\"")),
        };
        let entry = self
            .nets
            .iter()
            .position(|e| e.name == name)
            .ok_or_else(|| {
                RpcError::new(ErrorCode::UnknownNet, format!("no net named {name:?}"))
            })?;
        let given = match optional(args, "params") {
            None => Params::new(),
            Some(Value::Object(params)) => params.clone(),
            Some(_) => return Err(invalid("\"params\" must be an object")),
        };
        let threads = threads_arg(args)?;
        let clock = clock_arg(args)?;
        let params = self.nets[entry]
            .complete(given)
            .map_err(|message| RpcError::new(ErrorCode::InvalidParams, message))?;
        let running = self.running();
        push(
            out,
            Notification::LoadProgress {
                step: "build".into(),
                message: format!("building {name}"),
                marking_stamp: self.marking_stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
        );
        self.build(entry, params, (threads, clock), "load", out)?;
        self.respond_with_run(
            out,
            id,
            json!({"status": "loaded", "generation": self.generation, "marking_stamp": self.marking_stamp}),
        );
        Ok(())
    }

    pub(super) fn reset(&mut self, id: &str, out: &mut Vec<Outgoing>) -> Result<(), RpcError> {
        let loaded = self.loaded_ref();
        let (entry, params) = (loaded.entry, loaded.params.clone());
        // The thread limit `load` stated is stated again, where it stated one.
        let threads = loaded.threads;
        // The clock made again as it was loaded: a simulated one back at
        // its start, at the rate it was loaded with.
        let clock = loaded.clock.clone();
        self.build(entry, params, (threads, clock), "reset", out)?;
        self.respond_with_run(
            out,
            id,
            json!({"status": "reset", "generation": self.generation, "marking_stamp": self.marking_stamp}),
        );
        Ok(())
    }

    /// Runs the factory and, if it gives a net, gives it the clock `load`
    /// named, installs it as the next generation and writes `reloaded`. A
    /// failure leaves the previous net as it was.
    ///
    /// The net it replaces is done with at once, whatever is in flight
    /// (PROTOCOL.md §6.3): its run ends, what has returned lands, and every
    /// firing still in flight is cancelled and told `failed`, kind
    /// `cancelled`, with its `put_back`, then the `enabled` that changed, the
    /// answers of the requests that waited for those firings, and the reads
    /// that waited for a landing. A function of such a firing that has not
    /// returned is abandoned, and the new net launches nothing until it
    /// returns, which is told by `function_returned` with the old generation.
    ///
    /// Every inner net goes with the old marking (PROTOCOL.md §12.6): the
    /// new generation's are walked and recorded afresh, at stamp 0, its
    /// subnets among them (§12.7).
    ///
    /// At a `reset` the new net goes on with the old one's firing ids, so
    /// that no id is used twice in the net a reader knows by its name; a
    /// `load` builds a new net, which counts from 1. The nets inside it are
    /// new either way, and count from 1.
    fn build(
        &mut self,
        entry: usize,
        params: Params,
        (threads, clock): (Option<NonZeroUsize>, clock::Named),
        reason: &str,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let factory = &self.nets[entry].factory;
        let mut net = catch_unwind(AssertUnwindSafe(|| factory(&params)))
            .map_err(|payload| {
                RpcError::new(
                    ErrorCode::LoadFailed,
                    of_nets_not_loaded(&format!(
                        "the factory panicked: {}",
                        panic_message(payload.as_ref())
                    )),
                )
            })?
            .map_err(|error| RpcError::core(CoreError::Load(&error)))?;
        net.set_clock(clock.clock.clone())
            .map_err(|error| match error {
                // A net the factory hands back with a firing reserved or in
                // flight cannot be given the clock the request names. The nets
                // inside it are named as nets that are not loaded.
                NetError::InFlight { .. } => {
                    let nets: Vec<(&str, Named)> = super::naming::said_nets(&net, &net, &error)
                        .into_iter()
                        .map(|(lead, inner)| (lead, Named::not_loaded(inner)))
                        .collect();
                    let said = renamed(&error.message_naming(None, None), &nets);
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        format!(
                            "a firing of the net is reserved, in flight or between tries ({said}), \
                         and a clock is given only to a net at rest"
                        ),
                    )
                }
                _ => RpcError::core(CoreError::Net(&error)),
            })?;
        let mut carried = Vec::new();
        if self.loaded.is_some() {
            self.done_with(out);
            let before = self.loaded_ref();
            if reason == "reset" {
                net.continue_firing_ids(&before.net);
            }
            // Neither a reset nor a load lifts the refusal to launch while
            // a function the engine abandoned has not returned (§6.3). Each
            // is listed, under its old transition's name and its generation,
            // whether or not the new net has a transition of that name.
            net.continue_abandoned(&before.net);
            carried = before
                .net
                .abandoned()
                .into_iter()
                .filter_map(|each| {
                    if each.net == before.net.id() {
                        return Some(Carried {
                            net: each.net,
                            firing: each.firing,
                            name: before.names.transition(each.transition),
                            generation: Some(self.generation),
                        });
                    }
                    before
                        .carried
                        .iter()
                        .find(|carried| carried.net == each.net && carried.firing == each.firing)
                        .cloned()
                })
                .collect();
        }
        self.install(entry, params, threads, net);
        let loaded = self.loaded_mut();
        // Of those the net took on here, this says the generation too.
        loaded.carried.retain(|own| {
            let mut known = carried.iter();
            !known.any(|each| (each.net, each.firing) == (own.net, own.firing))
        });
        loaded.carried.extend(carried);
        loaded.whole_rate = clock.whole_rate;
        loaded.clock = clock;
        let running = loaded.running;
        push(
            out,
            Notification::Reloaded {
                generation: self.generation,
                reason: reason.to_owned(),
                marking_stamp: self.marking_stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
        );
        Ok(())
    }

    /// Done with the loaded net, about to be replaced: its run ends first,
    /// so that every line from here on says it no longer runs and no
    /// failure told stops it again; what has returned lands, no try due
    /// launching, and every firing still in flight is cancelled
    /// (`Net::cancel_in_flight`), each told as it ends, the requests that
    /// waited for them answered and the reads that waited served. One the
    /// cancel left in a net an abandoned function keeps ends here too
    /// (`Net::end_left`), since no call lands in this net again. A key that
    /// fails as they end is told as one at a landing is
    /// ([`tell_unasked`](Owner::tell_unasked)).
    fn done_with(&mut self, out: &mut Vec<Outgoing>) {
        self.halt();
        let ((cancelled, left), keys) = self.as_one_call(|owner| {
            let net = &mut owner.loaded_mut().net;
            let cancelled = catch_unwind(AssertUnwindSafe(|| drop(net.cancel_in_flight())));
            (cancelled, catch_unwind(AssertUnwindSafe(|| net.end_left())))
        });
        let keys = super::keys_together(keys.into_iter().map(|key| key.refused).collect());
        self.tell_unasked((keys.as_ref(), false), None, out);
        for panic in [cancelled, left].into_iter().filter_map(Result::err) {
            eprintln!(
                "petritype-runner: the net's own code panicked cancelling its firings: {}",
                panic_message(panic.as_ref())
            );
        }
        self.loaded_mut().turn = None;
        self.loaded_mut().turns_inside.clear();
    }

    /// Installs `net` as the next generation of the entry at `entry`, with
    /// nothing running and every inner net recorded afresh; how often
    /// `running` has changed goes on. `threads`, where given, is stated as
    /// the thread limit of its tree ([`Net::set_thread_limit`]), so that it
    /// is in force before anything launches; where none is given, the limit
    /// in force there stands, 16 unless the net's own program stated
    /// another.
    pub(super) fn install(
        &mut self,
        entry: usize,
        params: Params,
        threads: Option<NonZeroUsize>,
        mut net: Net,
    ) {
        if let Some(threads) = threads {
            net.set_thread_limit(threads);
        }
        // A new generation starts from its built marking; whatever the
        // factory did to it on the way is part of that. Every connection
        // hears every event of it from here on, so the net keeps its record
        // of them, and of the nets inside it, for this runner to send.
        net.drain_events().for_each(drop);
        net.record_events(true);
        // Each token a line tells is read as its event happens: the lines
        // are written once the call that logged them has returned.
        let watched = Watched::shared(self.listening);
        placed::observe(&mut net, &watched);
        if !self.hosted
            && let Some(wake) = &self.wake
        {
            let wake = std::sync::Arc::clone(wake);
            net.wake_on_return(move || wake());
        }
        if !self.hosted
            && let Some(spawner) = &self.spawner
        {
            // A net a factory built is the outermost of its tree.
            let _ = net.set_spawner(spawner.clone());
        }
        let topology = net.topology();
        let names = Names::new(&topology);
        // What the net has in use from the start: a function abandoned in
        // the net it replaces, taken on, until its return is told.
        let room = Room::of(&net);
        let last_enabled = enablings((&net, &[]), &names, &room);
        let seats = seats_of(&net);
        self.generation += 1;
        let mut running = self.running();
        running.set(false);
        let now = net.now();
        let mut loaded = Loaded {
            holding: holding(&topology),
            comes_due: comes_due(&net),
            seats,
            entry,
            name: self.nets[entry].name,
            params,
            net,
            clock: Clock::real().into(),
            whole_rate: None,
            topology,
            names,
            running,
            threads,
            last_in_use: room.in_use(),
            last_refused: room.refused(),
            flights: Vec::new(),
            reserved: Vec::new(),
            inner_flights: HashMap::new(),
            room_held: HashMap::new(),
            reading: HashMap::new(),
            ends: HashMap::new(),
            waits: Vec::new(),
            turn: None,
            turns_inside: Vec::new(),
            failed_while_running: None,
            carried: Vec::new(),
            key_landed: None,
            last_enabled,
            turn_goes_on: false,
            enabled_owed: false,
            log: VecDeque::new(),
            log_seq: 0,
            progress: ProgressKept::default(),
            idle: false,
            until: None,
            until_turn: None,
            over: false,
            tries_held: false,
            tried_at: now,
            looked_at: now,
            let_go: false,
            recheck_at: None,
            went_on: false,
            inner: HashMap::new(),
            roster: Default::default(),
            touched: Default::default(),
            projection: None,
            left_out: Default::default(),
            watched,
        };
        loaded.know_new();
        // A function that returned before the net had this runner's wake to
        // call is told at the next input, which only a wake brings.
        let returned = loaded.take_on_under_way();
        placed::look(&loaded.watched).knows(loaded.inner.keys().copied());
        if let Some(wake) = self.wake.as_ref().filter(|_| returned && !self.hosted) {
            wake();
        }
        self.loaded = Some(loaded);
        self.read_in_flight();
    }
}

/// The refusal of a request into the net `found` names, which is there no more.
fn lost(found: Option<&Found>) -> RpcError {
    let path = found.map_or_else(String::new, |found| path_text(&found.path));
    let message = format!("no live inner net at {path}");
    RpcError::new(ErrorCode::UnknownNet, message)
}

/// Whether `events` tell a write from outside a firing in the net `within`, as
/// [`added_to`] has it: of a token, or of an amount.
fn wrote_in(within: Option<NetId>, events: &[Event]) -> bool {
    events.iter().any(|event| {
        let lifted = Lifted::of(event);
        let net = lifted.as_ref().map(Lifted::nested_id);
        let wrote = matches!(
            lifted.map_or(event, |lifted| lifted.event),
            Event::Added { .. } | Event::AmountAdded { .. } | Event::AmountRemoved { .. }
        );
        wrote && net == within
    })
}

/// The token `events` tell was added to the net `within`, a net inside the
/// loaded one by its id, or, for `None`, to the loaded net.
fn added_to(within: Option<NetId>, events: &[Event]) -> Option<String> {
    events.iter().find_map(|event| {
        let lifted = Lifted::of(event);
        let net = lifted.as_ref().map(Lifted::nested_id);
        match lifted.map_or(event, |lifted| lifted.event) {
            Event::Added { token, .. } if net == within => Some(token.to_string()),
            _ => None,
        }
    })
}

/// The answer to a request, `act`, that launches nothing and met the panic
/// `payload` of the net's own code: `internal`. Where its change was made,
/// `stands`, the request is applied ([`RpcError::applied`]): sent again, it
/// would be applied twice.
fn broke(
    loaded: &Loaded,
    act: &str,
    (payload, stands): (&(dyn std::any::Any + Send), bool),
) -> RpcError {
    RpcError {
        applied: stands,
        ..RpcError::new(
            ErrorCode::Internal,
            loaded.read_out(&format!(
                "the net's own code panicked during {act}: {}",
                panic_message(payload)
            )),
        )
    }
}

/// `token` decoded for `place` of `net`, or for the port `port` of its subnet
/// place `place`, as the subnet's port decodes it, both of which are there.
#[allow(clippy::type_complexity)]
fn decoded(
    net: &Net,
    (place, port): (&str, Option<&str>),
    token: Value,
) -> Result<Vec<Box<dyn std::any::Any + Send + Sync>>, CommandError> {
    let (holder, place) = match port {
        None => (net, place),
        Some(port) => {
            let subnet = net.place_named(place).and_then(|place| net.subnet(place));
            (subnet.expect("resolve_place found the subnet place"), port)
        }
    };
    let decoded = Command::from_json(
        holder,
        JsonCommand::Extend {
            place: place.to_owned(),
            tokens: vec![token],
        },
    )?;
    let Command::Extend { tokens, .. } = decoded else {
        unreachable!("an extend decodes to an extend")
    };
    Ok(tokens)
}
