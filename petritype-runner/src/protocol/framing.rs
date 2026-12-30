//! Framing: the request and response lines, and the error codes.

use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One request line: `{"id": string, "method": string, "params": object}`.
///
/// `params` is kept as the raw value: a missing or `null` one reads as `{}`,
/// and a value that is not an object is the method's to reject with
/// `invalid_params`, so that the error carries the request's id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Chosen by the host, echoed in the response.
    pub id: String,
    /// The method name, for example `"get_state"`.
    pub method: String,
    /// The method's parameters; `{}` when the line had none.
    #[serde(default = "empty_object")]
    pub params: Value,
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

/// A line that could not be read as a request: the `id` if one could be read
/// (else `""`) and what was wrong, for an `invalid_params` response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Malformed {
    /// The line's `id`, or `""` when it had none that was a string.
    pub id: String,
    /// What was wrong with the line.
    pub message: String,
}

impl Request {
    /// Parses one line of stdin.
    ///
    /// # Errors
    ///
    /// [`Malformed`] for a line that is not a JSON object, or whose `id` or
    /// `method` is missing or not a string.
    pub fn parse(line: &str) -> Result<Request, Malformed> {
        let value = petritype::json_from_text(line).map_err(|error| {
            // JSON may say what no `Value` holds: a list too many deep, a
            // number out of range, half a character. The line still has its
            // `id`.
            match serde_json::from_str(line) {
                Ok(IdAlone(id)) => Malformed {
                    id,
                    message: format!("a request that cannot be read: {error}"),
                },
                // One with no such `id` is JSON all the same.
                Err(_) => {
                    let what = match serde_json::from_str::<IgnoredAny>(line) {
                        Ok(_) => "a request that cannot be read",
                        Err(_) => "not a JSON line",
                    };
                    Malformed {
                        id: String::new(),
                        message: format!("{what}: {error}"),
                    }
                }
            }
        })?;
        let Value::Object(mut object) = value else {
            return Err(Malformed {
                id: String::new(),
                message: "a request must be a JSON object".into(),
            });
        };
        let id = match object.remove("id") {
            Some(Value::String(id)) => id,
            _ => {
                return Err(Malformed {
                    id: String::new(),
                    message: "a request needs a string \"id\"".into(),
                });
            }
        };
        let method = match object.remove("method") {
            Some(Value::String(method)) => method,
            _ => {
                return Err(Malformed {
                    id,
                    message: "a request needs a string \"method\"".into(),
                });
            }
        };
        let params = match object.remove("params") {
            None | Some(Value::Null) => empty_object(),
            Some(params) => params,
        };
        Ok(Request { id, method, params })
    }
}

/// The `id` of a line that is a JSON object, `""` where it has none, and
/// nothing else of it: what it holds beside is passed over, whatever its
/// depth, its numbers and its text.
struct IdAlone(String);

impl<'de> Deserialize<'de> for IdAlone {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<IdAlone, D::Error> {
        struct Line;

        impl<'de> Visitor<'de> for Line {
            type Value = IdAlone;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut line: A) -> Result<IdAlone, A::Error> {
                let mut id = String::new();
                while let Some(key) = line.next_key::<String>()? {
                    if key == "id" {
                        id = line.next_value()?;
                    } else {
                        line.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(IdAlone(id))
            }
        }

        deserializer.deserialize_map(Line)
    }
}

/// A response line: `{"id", "result"}` or `{"id", "error"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// The request's id.
    pub id: String,
    /// The answer.
    #[serde(flatten)]
    pub outcome: Outcome,
}

/// The two kinds of answer a request gets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The method's result object.
    Result(Value),
    /// Why it failed.
    Error(ErrorBody),
}

/// `{"message", "code", "data"?}` of an error response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    /// Free text for a human.
    pub message: String,
    /// One of the closed set, for a program.
    pub code: ErrorCode,
    /// What a program reads of the error beyond its code, written only
    /// where the code has it: for `key_failed`, the key that failed
    /// ([`KeyFailure`](super::KeyFailure)); for `overtaken`, an object of
    /// `last_applied`, `running` and `running_stamp` (§6.7); for `due_first`,
    /// the other things due that the advance would pass, and, whatever the
    /// code, for a write refused for several reasons, the others
    /// ([`RefusedWrite`], §3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// The `data` of the error that answers a write refused for several reasons
/// at once, an `inject` or a press (PROTOCOL.md §3), and of the one that
/// answers an `advance` that would pass several things due, each a reason of
/// code `due_first`. The error's code is the first reason's, and its message
/// says every reason, of one kind the first three and how many more. Absent
/// where there is one reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedWrite {
    /// Every reason but the first, in their order.
    pub also: Vec<OtherReason>,
}

/// One reason more that a write, or an `advance`, was refused for
/// ([`RefusedWrite`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtherReason {
    /// The code it would be answered with alone. A code this version does
    /// not know is kept as written.
    pub code: ErrorCode,
    /// The reason, for a person, naming no act.
    pub message: String,
}

/// The error codes of PROTOCOL.md §3.
///
/// Read tolerantly: a code this version does not know is kept as
/// [`Other`](ErrorCode::Other), its name as written, and the rest of the
/// answer is read, so that a client meets a later runner's new code as a
/// failed request with that code (§3). A client built on 0.2.x fails to read
/// such an answer at all. No longer `Copy`, since `Other` holds its name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// No such method.
    UnknownMethod,
    /// Params missing or of the wrong shape.
    InvalidParams,
    /// The method needs a loaded net.
    NotLoaded,
    /// `load` named a net this process does not carry.
    UnknownNet,
    /// The factory failed, panicked, or the net did not build.
    LoadFailed,
    /// A place name that does not exist.
    UnknownPlace,
    /// A transition name that does not exist.
    UnknownTransition,
    /// A token id that does not exist now.
    UnknownToken,
    /// The place has no JSON form.
    NotSerializable,
    /// The JSON did not decode to the place's type.
    InvalidToken,
    /// An act on tokens at a quantitative place, which holds a number (§3, §5.1): an
    /// `inject` of a token, a press's command, or a request for tokens that names it
    /// (§13.3). Told alone.
    QuantitativePlace,
    /// An amount added or removed is no more than its place's absolute tolerance,
    /// or too small to change its number, and so nothing there (§6.4).
    WithinTolerance,
    /// A write would leave a quantitative place less than a firing reads there, or
    /// set its number while one reads it (§6.4); or a `fire` or press of a transition
    /// whose take waits for such a read to end (§5.2).
    AmountBeingRead,
    /// This runtime cannot do this.
    Unsupported,
    /// `press` named a control the net does not declare.
    UnknownControl,
    /// `inject` named a place of an encapsulated net that is not one of its ports
    /// (§3, §6.4): the net does not declare itself exposed. Every net is
    /// encapsulated unless it does. Also any place, a port included, of a net
    /// inside an encapsulated net, addressed by `path` or by `nested_id`. An
    /// older client sees a code it does not know, which §3 tells it to treat as
    /// a failed request.
    EncapsulatedNet,
    /// `fire`, `step`, `start` or a `press` that fires, while a function
    /// the engine abandoned has not returned, in the net or in any net
    /// inside it (§6.3). A `reset` does not lift it.
    FunctionStillRunning,
    /// A launch whose transition function's thread the system refused with
    /// nothing in flight. Nothing was taken.
    ThreadUnavailable,
    /// A launch of an async transition function that no executor took: the
    /// runtime has none, or its executor refused the task. Nothing was
    /// taken.
    NoSpawner,
    /// A request that would wait for an async transition function whose
    /// executor runs tasks only on the runner's own thread, which the wait
    /// would block. The wait changed nothing.
    WaitWouldBlock,
    /// A launch in a net held still (§12.3); no request
    /// reaches one yet.
    NetHeld,
    /// A `fire` or a press of a transition that is not enabled, the message
    /// saying why where one reason is plain.
    NotEnabled,
    /// A `fire` or a press of a timed transition that is enabled and not
    /// yet due: the message names the transition, its net and the instant
    /// it is due. Nothing changed.
    NotDue,
    /// A `fire` or a press of a transition that is enabled and held back by
    /// one of higher priority in its net, firable or with a firing in
    /// flight. Nothing changed.
    Outranked,
    /// A `fire` or a press of a transition that waits for a free token: one
    /// a firing in flight reads.
    TokensBeingRead,
    /// A `fire` or a press of a transition that waits for a free token: one
    /// carrying a net with a firing in flight.
    CarrierBusy,
    /// A `fire` or a press of a transition whose function does
    /// not fit the thread limit.
    WaitingForThread,
    /// A request that would change a net, addressed into a net a firing
    /// holds (§12.3): an `inject` by its `nested_id`, or by a path through a
    /// token a firing reads or an abandoned function keeps. The message
    /// names each firing that holds it. Nothing changed.
    HeldByFiring,
    /// A guard, filter, binding function, priority, timing or selector, or a
    /// copy of a token, failed: the message says before any launch, or after
    /// how many, each told before the answer.
    NetFunctionFailed,
    /// A `launch`, or a press of a launch control, that named nothing
    /// reserved: a transition with no firing reserved, one that does not
    /// wait for its launch, or a firing that is not reserved. Nothing
    /// changed.
    NotReserved,
    /// An `advance` or a `set_clock_rate` of the real clock, which follows
    /// the time of day: only a simulated clock is advanced or given a rate.
    /// Nothing changed.
    ClockNotSimulated,
    /// An `advance` of a clock that stands still while something is due
    /// and has not happened, or past the next time something is due: the
    /// message names what is due and when. Nothing changed.
    DueFirst,
    /// A request's write that would take a place over its capacity,
    /// counted over the firings reserved, in flight or between tries: an `inject`, a
    /// control's, a `load`'s, or any other that puts or replaces tokens.
    /// Nothing changed.
    PlaceFull,
    /// A request's write that would leave fewer tokens present in a place
    /// than before and fewer than its minimum. Nothing changed.
    BelowMinimum,
    /// The request's change was made, and told, but a key of a token whose
    /// net it changed could not be worked out again, and the token rests
    /// without keys (PROTOCOL.md §13.1): `data` names it
    /// ([`KeyFailure`](super::KeyFailure)).
    KeyFailed,
    /// A driving request from a viewer that has had one of the same or a
    /// higher number applied (§6.7): `data` says which, `last_applied`, and
    /// whether the net runs. Nothing changed.
    Overtaken,
    /// Anything else.
    Internal,
    /// A code this version does not know, by the name it was written with,
    /// written back unchanged. A runner never sends one of its own.
    #[serde(untagged)]
    Other(String),
}

impl ErrorCode {
    /// The code as it appears on the wire, for example `"unknown_place"`.
    pub fn as_str(&self) -> &str {
        match self {
            ErrorCode::UnknownMethod => "unknown_method",
            ErrorCode::InvalidParams => "invalid_params",
            ErrorCode::NotLoaded => "not_loaded",
            ErrorCode::UnknownNet => "unknown_net",
            ErrorCode::LoadFailed => "load_failed",
            ErrorCode::UnknownPlace => "unknown_place",
            ErrorCode::UnknownTransition => "unknown_transition",
            ErrorCode::UnknownToken => "unknown_token",
            ErrorCode::NotSerializable => "not_serializable",
            ErrorCode::InvalidToken => "invalid_token",
            ErrorCode::QuantitativePlace => "quantitative_place",
            ErrorCode::WithinTolerance => "within_tolerance",
            ErrorCode::AmountBeingRead => "amount_being_read",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::UnknownControl => "unknown_control",
            ErrorCode::EncapsulatedNet => "encapsulated_net",
            ErrorCode::FunctionStillRunning => "function_still_running",
            ErrorCode::ThreadUnavailable => "thread_unavailable",
            ErrorCode::NoSpawner => "no_spawner",
            ErrorCode::WaitWouldBlock => "wait_would_block",
            ErrorCode::NetHeld => "net_held",
            ErrorCode::NotEnabled => "not_enabled",
            ErrorCode::NotDue => "not_due",
            ErrorCode::Outranked => "outranked",
            ErrorCode::TokensBeingRead => "tokens_being_read",
            ErrorCode::CarrierBusy => "carrier_busy",
            ErrorCode::WaitingForThread => "waiting_for_thread",
            ErrorCode::HeldByFiring => "held_by_firing",
            ErrorCode::NetFunctionFailed => "net_function_failed",
            ErrorCode::NotReserved => "not_reserved",
            ErrorCode::ClockNotSimulated => "clock_not_simulated",
            ErrorCode::DueFirst => "due_first",
            ErrorCode::PlaceFull => "place_full",
            ErrorCode::BelowMinimum => "below_minimum",
            ErrorCode::KeyFailed => "key_failed",
            ErrorCode::Overtaken => "overtaken",
            ErrorCode::Internal => "internal",
            ErrorCode::Other(code) => code,
        }
    }
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Response {
    /// A success line.
    ///
    /// # Errors
    ///
    /// What `serde_json` says when `result` cannot be written as JSON: its
    /// own `Serialize` refused, or it is a map whose keys are not strings.
    /// The runner answers the request with an `internal` error instead and
    /// says on stderr what was lost, as the Python runner does.
    pub fn result(
        id: impl Into<String>,
        result: impl Serialize,
    ) -> Result<Response, serde_json::Error> {
        Ok(Response {
            id: id.into(),
            outcome: Outcome::Result(serde_json::to_value(result)?),
        })
    }

    /// An error line.
    pub fn error(id: impl Into<String>, code: ErrorCode, message: impl Into<String>) -> Response {
        Response {
            id: id.into(),
            outcome: Outcome::Error(ErrorBody {
                message: message.into(),
                code,
                data: None,
            }),
        }
    }

    /// The response as one line of JSON, without the newline.
    ///
    /// # Errors
    ///
    /// What `serde_json` says when the response cannot be written. A
    /// response holds JSON values and strings only, which always write,
    /// so this is for completeness.
    pub fn to_line(&self) -> Result<String, serde_json::Error> {
        to_line(self)
    }
}

/// Why a heartbeat line is always written: it holds strings, integers and
/// booleans only, which JSON always writes.
pub(crate) const HEARTBEAT_WRITES: &str =
    "a heartbeat holds strings, integers and booleans only, which JSON always writes";

/// A protocol value as JSON, or what `serde_json` said: a value whose own
/// `Serialize` refused, or a map whose keys are not strings. A `NaN` or an
/// infinity is written as `null`; the owner keeps them off its lines.
#[cfg(test)]
pub(crate) fn to_value(value: impl Serialize) -> Value {
    serde_json::to_value(value).expect("the test's shapes serialise")
}

/// A protocol value as one line of JSON, without the newline, or what
/// `serde_json` said, as for [`Response::result`].
pub(crate) fn to_line(value: impl Serialize) -> Result<String, serde_json::Error> {
    serde_json::to_string(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::protocol::Notification;

    #[test]
    fn a_request_line_parses_and_params_default_to_an_object() {
        let r = Request::parse(r#"{"id":"7","method":"step"}"#).unwrap();
        assert_eq!((r.id.as_str(), r.method.as_str()), ("7", "step"));
        assert_eq!(r.params, json!({}));
        let r = Request::parse(r#"{"id":"7","method":"step","params":null}"#).unwrap();
        assert_eq!(r.params, json!({}));
        let r = Request::parse(r#"{"id":"7","method":"step","params":[1]}"#).unwrap();
        assert_eq!(r.params, json!([1]), "kept for the method to reject");
    }

    /// PROTOCOL.md §2: however it is spelt.
    #[test]
    fn a_real_is_the_nearest_to_its_text() {
        for (text, real) in [
            ("1.7546217903306627", 1.754_621_790_330_662_7),
            ("1e-07", 1e-7),
            ("123456789012345680000", 1.234_567_890_123_456_8e20),
        ] {
            let line = format!(r#"{{"id":"7","method":"inject","params":{{"amount":{text}}}}}"#);
            let read = Request::parse(&line).unwrap();
            assert_eq!(read.params["amount"], json!(real), "{text}");
        }
    }

    #[test]
    fn a_malformed_line_keeps_the_id_it_could_read() {
        assert_eq!(Request::parse("nonsense").unwrap_err().id, "");
        assert_eq!(Request::parse("[1]").unwrap_err().id, "");
        // JSON that a `Value` cannot hold.
        let deep = format!("{}{}", "[".repeat(127), "]".repeat(127));
        for params in [r#"{"by":1e999}"#, r#"{"id":"\ud83d"}"#, &deep] {
            let line =
                |end: &str| format!(r#"{{"id":"a","method":"advance","params":{params}{end}"#);
            let refused = Request::parse(&line("}")).unwrap_err();
            assert_eq!(refused.id, "a", "{}", refused.message);
            assert!(
                refused
                    .message
                    .starts_with("a request that cannot be read: ")
            );
            let refused = Request::parse(&line("")).unwrap_err();
            assert_eq!(refused.id, "", "cut short, it is no JSON");
            assert!(refused.message.starts_with("not a JSON line: "));
        }
        // A number too long to read is told as that wherever it stands, under the
        // id where the line gives one.
        let long = "9".repeat(5000);
        let inject = |id: &str, token: &str| {
            format!(r#"{{"id":{id},"method":"inject","params":{{"token":{token}}}}}"#)
        };
        for (line, id) in [
            (inject(r#""7""#, &long), "7"),
            (inject(r#""7""#, &format!("-{long}")), "7"),
            (inject(r#""7""#, &format!("[1,{long},{long}]")), "7"),
            (
                format!(r#"{{"params":{long},"id":"7","method":"inject"}}"#),
                "7",
            ),
            (inject(&long, "1"), ""),
            (inject("7", &long), ""),
            (long.clone(), ""),
        ] {
            let refused = Request::parse(&line).unwrap_err();
            assert_eq!(refused.id, id);
            assert!(
                (refused.message).starts_with("a request that cannot be read: number out of range"),
                "{}",
                refused.message
            );
            let refused = Request::parse(&format!("{line}}}")).unwrap_err();
            assert_eq!(refused.id, "", "more after it, it is no JSON");
            assert!(refused.message.starts_with("not a JSON line: "));
        }
        assert_eq!(
            Request::parse(r#"{"id":3,"method":"x"}"#).unwrap_err().id,
            ""
        );
        assert_eq!(Request::parse(r#"{"id":"9"}"#).unwrap_err().id, "9");
    }

    #[test]
    fn responses_and_notifications_have_the_wire_shape() {
        let ok = Response::result("1", json!({"a": 1})).unwrap();
        assert_eq!(to_value(&ok), json!({"id": "1", "result": {"a": 1}}));
        let err = Response::error("2", ErrorCode::UnknownPlace, "no");
        assert_eq!(
            to_value(&err),
            json!({"id": "2", "error": {"message": "no", "code": "unknown_place"}})
        );
        let n = Notification::Switched {
            transition: "T".into(),
            switched_on: false,
            marking_stamp: 3,
            running: false,
            running_stamp: 0,
        };
        assert!(n.is_state());
        assert_eq!(
            to_value(&n),
            json!({"method": "switched", "params": {
                "transition": "T", "switched_on": false, "marking_stamp": 3, "running": false, "running_stamp": 0}})
        );
        let back: Notification = serde_json::from_value(to_value(&n)).unwrap();
        assert_eq!(back, n);
    }

    #[test]
    fn every_error_code_spells_as_its_serde_name() {
        for code in [
            ErrorCode::UnknownMethod,
            ErrorCode::InvalidParams,
            ErrorCode::NotLoaded,
            ErrorCode::UnknownNet,
            ErrorCode::LoadFailed,
            ErrorCode::UnknownPlace,
            ErrorCode::UnknownTransition,
            ErrorCode::UnknownToken,
            ErrorCode::NotSerializable,
            ErrorCode::InvalidToken,
            ErrorCode::QuantitativePlace,
            ErrorCode::WithinTolerance,
            ErrorCode::AmountBeingRead,
            ErrorCode::Unsupported,
            ErrorCode::UnknownControl,
            ErrorCode::EncapsulatedNet,
            ErrorCode::FunctionStillRunning,
            ErrorCode::ThreadUnavailable,
            ErrorCode::NoSpawner,
            ErrorCode::WaitWouldBlock,
            ErrorCode::NetHeld,
            ErrorCode::NotEnabled,
            ErrorCode::NotDue,
            ErrorCode::Outranked,
            ErrorCode::TokensBeingRead,
            ErrorCode::CarrierBusy,
            ErrorCode::WaitingForThread,
            ErrorCode::HeldByFiring,
            ErrorCode::NetFunctionFailed,
            ErrorCode::NotReserved,
            ErrorCode::ClockNotSimulated,
            ErrorCode::DueFirst,
            ErrorCode::PlaceFull,
            ErrorCode::BelowMinimum,
            ErrorCode::KeyFailed,
            ErrorCode::Overtaken,
            ErrorCode::Internal,
        ] {
            assert_eq!(to_value(&code), json!(code.as_str()));
        }
    }

    /// A key that failed is told in one shape in three places (PROTOCOL.md
    /// §13.1): the `data` of a `key_failed` answer, of a running net's
    /// `execution_stopped` and of the `key_failed` notification, each read
    /// back as it was written.
    #[test]
    fn a_key_that_failed_is_one_shape_in_an_answer_a_stop_and_a_notification() {
        let data = json!({"key": "crates", "place": "Bays", "token": "3",
                          "path": [{"place": "Yards", "token": "1", "net": ""}], "nested_id": "7"});
        let line = json!({"id": "4", "error": {"message": "KeyRefused: words",
                          "code": "key_failed", "data": data}});
        let answer: Response = serde_json::from_value(line.clone()).unwrap();
        assert_eq!(to_value(&answer), line);
        let failure: super::super::KeyFailure = serde_json::from_value(data.clone()).unwrap();
        for notification in [
            Notification::ExecutionStopped {
                reason: "key_failed".into(),
                error_type: Some("KeyRefused".into()),
                message: Some("words".into()),
                data: Some(failure.clone()),
                next_due: None,
                waiting: None,
                ended_because: None,
                reasons: None,
                waits_for: None,
                marking_stamp: 5,
                running: false,
                running_stamp: 0,
            },
            Notification::KeyFailed {
                data: failure.clone(),
                error_type: "KeyRefused".into(),
                message: "words".into(),
                marking_stamp: 5,
                running: false,
                running_stamp: 0,
            },
        ] {
            let written = to_value(&notification);
            assert_eq!(written["params"]["data"], data, "{written}");
            let back: Notification = serde_json::from_value(written).unwrap();
            assert_eq!(back, notification);
        }
        assert_eq!(
            Notification::KeyFailed {
                data: failure,
                error_type: "KeyRefused".into(),
                message: "words".into(),
                marking_stamp: 5,
                running: false,
                running_stamp: 0,
            }
            .method(),
            "key_failed"
        );
    }

    /// An answer carrying a code this version does not know is read whole:
    /// the code is kept by its name and written back unchanged, and a known
    /// code still reads as itself.
    #[test]
    fn an_unknown_error_code_is_kept_and_the_answer_read() {
        let line = r#"{"id":"7","error":{"code":"teapot_full","message":"no room"}}"#;
        let answer: Response = serde_json::from_str(line).unwrap();
        assert_eq!(answer.id, "7");
        let Outcome::Error(error) = &answer.outcome else {
            panic!("an error answer: {answer:?}");
        };
        assert_eq!(error.code, ErrorCode::Other("teapot_full".into()));
        assert_eq!(error.code.as_str(), "teapot_full");
        assert_eq!(error.message, "no room");
        assert_eq!(
            to_value(&answer),
            json!({"id": "7", "error": {"code": "teapot_full", "message": "no room"}})
        );
        let known: ErrorCode = serde_json::from_value(json!("encapsulated_net")).unwrap();
        assert_eq!(known, ErrorCode::EncapsulatedNet);
    }
}
