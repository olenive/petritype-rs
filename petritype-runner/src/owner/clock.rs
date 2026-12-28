//! The loaded net's clock on the wire: the `clock` a `load` names, the
//! clock a state tells, and the requests that move it, `advance` and
//! `set_clock_rate`, each followed by a `clock` notification.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use petritype::{Clock, Net, NetError, SystemTime};
use serde_json::Value;

use crate::errors::CoreError;
use crate::protocol::{self, ClockKind, ErrorCode, Notification, Rate};
use crate::time::{iso8601, parse_iso8601};

use super::args::{Args, optional};
use super::{Outgoing, Owner, RpcError, push};

/// The clock a request names: the core's, and the rate as it was given where
/// that was a whole number, since the core's rate is an `f64`.
#[derive(Debug, Clone)]
pub(super) struct Named {
    pub(super) clock: Clock,
    pub(super) whole_rate: Option<i64>,
}

impl From<Clock> for Named {
    /// A clock whose rate, if it has one, is the core's alone.
    fn from(clock: Clock) -> Named {
        Named {
            clock,
            whole_rate: None,
        }
    }
}

/// The clock `net` goes by, as a state tells it, with `next_due`, the
/// loaded net's ([`next_due_of`]), and its rate as the whole number
/// `whole_rate` where a request gave it as one.
pub(super) fn clock_of(
    net: &Net,
    next_due: Option<String>,
    whole_rate: Option<i64>,
) -> protocol::Clock {
    let now = iso8601(net.now());
    match net.clock_rate() {
        None => protocol::Clock {
            kind: ClockKind::Real,
            now,
            rate: None,
            next_due,
        },
        Some(rate) => protocol::Clock {
            kind: ClockKind::Simulated,
            now,
            rate: Some(Rate::given_as(rate, whole_rate)),
            next_due,
        },
    }
}

/// The earliest instant anything is due in the tree of `net`, the loaded
/// net, as the wire writes it ([`Net::next_due`]): `None` when nothing is,
/// and when the net's own code panicked as it was asked, as a guard that
/// panics leaves its transition not enabled.
pub(super) fn next_due_of(net: &Net) -> Option<String> {
    catch_unwind(AssertUnwindSafe(|| net.next_due()))
        .ok()
        .flatten()
        .map(iso8601)
}

/// The real time until `net`'s clock reads `at`: on the real clock the time
/// of day's, on a simulated one that moves the clock's divided by its rate,
/// and zero once it reads `at`, on any clock; `None` before then on a
/// clock that stands still, which no real time moves. Counted from the reading, a whole millisecond taken
/// down, so never short.
pub(super) fn real_time_until(net: &Net, at: SystemTime) -> Option<Duration> {
    let left = at.duration_since(net.now()).unwrap_or_default();
    if left.is_zero() {
        return Some(Duration::ZERO);
    }
    match net.clock_rate() {
        None => Some(left),
        Some(rate) if rate > 0.0 => Duration::try_from_secs_f64(left.as_secs_f64() / rate).ok(),
        Some(_) => None,
    }
}

/// The clock a `load` names in its `"clock"`: `{"kind": "real"}`, or
/// `{"kind": "simulated", "start", "rate"?}`, the rate 0 when it is absent;
/// the real clock when there is none. As everywhere on the wire
/// (PROTOCOL.md §2), a key it does not know is ignored and a `null` is an
/// absent key. Anything else is `invalid_params`.
pub(super) fn clock_arg(args: &Args) -> Result<Named, RpcError> {
    let Some(given) = optional(args, "clock") else {
        return Ok(Clock::real().into());
    };
    let invalid = |why: &str| RpcError::new(ErrorCode::InvalidParams, format!("\"clock\" {why}"));
    let Value::Object(given) = given else {
        return Err(invalid("must be an object"));
    };
    let field = |key: &str| given.get(key).filter(|value| !value.is_null());
    match field("kind").and_then(Value::as_str) {
        Some("real") => {
            if field("start").is_some() || field("rate").is_some() {
                return Err(invalid("of kind \"real\" has no start and no rate"));
            }
            Ok(Clock::real().into())
        }
        Some("simulated") => {
            let start = field("start")
                .and_then(Value::as_str)
                .and_then(parse_iso8601)
                .ok_or_else(|| {
                    invalid(
                        "of kind \"simulated\" needs a \"start\", an instant written \
                         YYYY-MM-DDTHH:MM:SS.mmmZ",
                    )
                })?;
            let clock = Clock::simulated(start);
            match field("rate") {
                None => Ok(clock.into()),
                Some(given) => {
                    let rate = rate_of(given).ok_or_else(|| {
                        invalid("has a \"rate\" that is not a finite number, 0 or more")
                    })?;
                    Ok(Named {
                        clock: clock.rate(rate),
                        whole_rate: given.as_i64(),
                    })
                }
            }
        }
        _ => Err(invalid("needs a \"kind\", \"real\" or \"simulated\"")),
    }
}

/// `value` as a clock's rate: a number, finite, 0 or more.
fn rate_of(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|rate| rate.is_finite() && *rate >= 0.0)
}

impl Owner {
    /// `advance {to?, by?}`: the loaded net's clock moved forward to the
    /// instant `to`, by `by` seconds, or, with neither, to the next time
    /// anything in the tree is due. It fires nothing and logs no event: a
    /// `clock` notification follows, then the `enabled` of each net whose
    /// entries it changed, a timed transition come due among them, then
    /// the answer, its reading.
    pub(super) fn advance(
        &mut self,
        id: &str,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let invalid = |why: &str| RpcError::new(ErrorCode::InvalidParams, why.to_owned());
        let advanced = match (optional(args, "to"), optional(args, "by")) {
            (Some(_), Some(_)) => {
                return Err(invalid("advance takes \"to\" or \"by\", not both"));
            }
            (Some(to), None) => {
                let to = to.as_str().and_then(parse_iso8601).ok_or_else(|| {
                    invalid("\"to\" is an instant written YYYY-MM-DDTHH:MM:SS.mmmZ")
                })?;
                self.loaded_mut().net.advance_to(to)
            }
            (None, Some(by)) => {
                let by = by
                    .as_f64()
                    .filter(|by| *by >= 0.0)
                    .and_then(|by| Duration::try_from_secs_f64(by).ok())
                    .ok_or_else(|| invalid("\"by\" is a number of seconds, 0 or more"))?;
                self.loaded_mut().net.advance_by(by)
            }
            (None, None) => self.loaded_mut().net.advance(),
        };
        let reading = advanced.map_err(|error| self.loaded_ref().refused(&[], &error))?;
        self.tell_advanced(out);
        self.respond_with_run(out, id, serde_json::json!({ "now": iso8601(reading) }));
        Ok(())
    }

    /// `set_clock_rate {rate}`: the rate of the loaded net's simulated
    /// clock, its reading the same just before and just after. It is told
    /// as an advance is ([`tell_advanced`](Owner::tell_advanced)), then
    /// answered with the reading and the rate.
    pub(super) fn set_clock_rate(
        &mut self,
        id: &str,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let given = optional(args, "rate");
        let rate = given.and_then(Value::as_f64).ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                "set_clock_rate needs a \"rate\", a number",
            )
        })?;
        let loaded = self.loaded_mut();
        loaded
            .net
            .set_clock_rate(rate)
            .map_err(|error| clock_refused(&error))?;
        loaded.whole_rate = given.and_then(Value::as_i64);
        // One reading for the line and the answer, which on a clock that
        // moves would otherwise each read their own.
        let clock = self.tell_advanced(out);
        self.respond_with_run(
            out,
            id,
            serde_json::json!({ "now": clock.now, "rate": clock.rate }),
        );
        Ok(())
    }

    /// The `clock` notification: the loaded net's clock as it now reads,
    /// and the next time anything in its tree is due. Hands back the clock
    /// it told.
    fn tell_clock(&self, out: &mut Vec<Outgoing>) -> protocol::Clock {
        let loaded = self.loaded_ref();
        let next_due = next_due_of(&loaded.net);
        let clock = clock_of(&loaded.net, next_due, loaded.whole_rate);
        if let Some(rate) = clock.rate {
            push(
                out,
                Notification::Clock {
                    now: clock.now.clone(),
                    rate,
                    next_due: clock.next_due.clone(),
                    marking_stamp: self.marking_stamp,
                    running: loaded.running.is,
                    running_stamp: loaded.running.stamp,
                },
            );
        }
        clock
    }

    /// What a change of the loaded net's clock is told by, the request's
    /// (`advance`, `set_clock_rate`) or a run's own advance: the net is
    /// looked at once, as a reading looks, in every tree, which asks again
    /// what reads external state, so that a recheck the clock came to
    /// happens now; then its `clock`, `next_due` as it stands after that
    /// look; then the `enabled` of each net whose entries changed, before
    /// anything follows from it. Hands back the clock it told.
    pub(super) fn tell_advanced(&mut self, out: &mut Vec<Outgoing>) -> protocol::Clock {
        let mut enabled = Vec::new();
        self.tell_enabled(&mut enabled);
        let clock = self.tell_clock(out);
        out.extend(enabled);
        clock
    }
}

/// A refusal to move the clock, as the wire answers it.
fn clock_refused(error: &NetError) -> RpcError {
    RpcError::core(CoreError::Net(error))
}
