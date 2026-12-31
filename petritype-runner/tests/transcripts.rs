//! The protocol transcripts in `tests/protocol/*.json`, run through `Owner`
//! with no process (DESIGN §19.3.8).
//!
//! # The transcript format
//!
//! ```json
//! {
//!   "net": "parcel-distribution",
//!   "params": {},
//!   "exchanges": [
//!     {"send": {"method": "fire", "params": {"wait": true}},
//!      "expect": [{"method": "launched", "params": {...}}, {"method": "landed", "params": {...}},
//!                 {"id": "2", "result": {...}}]}
//!   ]
//! }
//! ```
//!
//! - `net` and `params` say which net the transcript is about; the
//!   exchanges load it themselves, so that `load` is tested too.
//! - Each `send` is a request without its `id`: the harness numbers them
//!   `"1"`, `"2"`, ... in order, and a missing `params` is `{}`.
//! - `expect` is every line the request causes, in order: its notifications
//!   and its response, and the lines that follow it while a firing it
//!   launched is in flight. A transition function's return is told by the
//!   owner's wake and fed back, or, once the earliest limit is up, a tick
//!   lets the owner fail the firing, and a run that asks for a tick gets
//!   one, so the lines of the whole firing belong to the exchange that
//!   caused it. The one exception is a firing that the lines expected so far
//!   leave in flight, whose function a later request lets go: it is awaited
//!   only while the exchange still lacks lines it expects, and its landing
//!   belongs to the exchange that expects it. An abandoned function's return
//!   comes after what the request that ended its firing caused: an exchange
//!   whose lines are fewer than it expects awaits it (PROTOCOL.md §11).
//! - Masks may stand for any value in any position: `"<label>"`, `"<time>"`
//!   and `"<id>"` match any string, `"<ms>"` and `"<stamp>"` any number (a
//!   boolean is not a number), `"<any>"` any value at all. `"<id:NAME>"`
//!   matches any string and binds it to `NAME` for the rest of the
//!   transcript: a later `"<id:NAME>"` in an `expect` must be that string,
//!   and one anywhere in a `send`'s params is replaced by it whole, a token
//!   id in a step of a path included
//!   (`{"place": "Depot", "token": "<id:bus>", "net": "cabin"}`); one no
//!   line has bound yet is a mismatch naming the transcript, the exchange
//!   and the capture, and that exchange is not sent. A line that fails to
//!   match binds nothing, and neither does an exchange that fails.
//!   (Until protocol version 2 a path was text, masked whole as `"<path>"`,
//!   and a capture was substituted inside a longer string to spell one.)
//!   Numbers compare by value (`0` matches `0.0`); objects must have exactly
//!   the expected keys; arrays the expected length, element by element, a
//!   topology's `arcs` among them, which stand in the order PROTOCOL.md §5.1
//!   states. These are PROTOCOL.md §11's rules, and the Python harness's
//!   (`petritype/tests/test_protocol_transcripts.py`). A shared transcript
//!   masks a failure's `error`, in a `failed` and in a log entry, as
//!   `"<label>"`, since each runtime words it its own way (§11); the string
//!   masks match it, so both harnesses compare it with the rules above and
//!   nothing more. Every firing is compared as it is told, `launched` and
//!   then `landed` or `failed`, each line on its own: nothing is folded. A
//!   firing's id is a number compared as it is, never masked, since both
//!   runtimes count a net's firings from 1.
//!
//! `tests/protocol/` holds verbatim copies of the shared transcripts of
//! PROTOCOL.md §11, which the Python repository records over the
//! conformance nets `parcel-distribution`, `transit`, `wildlife`, `shop`,
//! `traffic-light`, `turns`, `levels`, `groups`, `workshop`,
//! `cellar`, `harbour`, `odd-names`, `couriers`, `roll-call`, `trays`,
//! `post-office`, `ballroom`, `kitchen`, `depot`, `crew`, `bakery`, `kiln` and
//! `scrapyard`; they are copied again whenever Python records them. `the_shared_transcripts_hold` replays the Python
//! repository's own set from a sibling checkout too.
//! Each transcript is replayed against a runner carrying its net alone
//! (§11), so that it may pin `describe` in full; one over any other net is a
//! mismatch. `the_shared_transcripts_hold_over_real_pipes` replays them over
//! real pipes too, against the example binary started with `--net`, with
//! the same rules: a host replaying the shared set against this binary gets
//! the same answers.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use petritype_runner::protocol::Request;
use petritype_runner::{Input, Outgoing, Owner};
use serde_json::{Value, json};

#[path = "../examples/parcel_runner/nets.rs"]
#[allow(dead_code)]
mod nets;

mod common;

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

/// An owner replayed against with no process, and the channel the returns
/// of its functions are told on.
struct Replayer {
    owner: Owner,
    returns: Receiver<()>,
    patience: Duration,
}

/// How long past the earliest real-time limit the owner is ticked to fail
/// a firing out of time: so that a transition function returning at the
/// edge of its time comes home, for the core to judge, rather than racing
/// the tick.
const GRACE: Duration = Duration::from_millis(20);

/// How long a replay waits for a function's return, or a line from a process,
/// before it gives up: longer than any real-time limit here, so that only a line
/// that never comes ends the wait.
const PATIENCE: Duration = Duration::from_secs(60);

impl Replayer {
    fn new(mut owner: Owner) -> Replayer {
        let (tell, returns) = mpsc::channel();
        owner.wake_on_return(move || {
            let _ = tell.send(());
        });
        Replayer {
            owner,
            returns,
            patience: PATIENCE,
        }
    }

    /// Every line of one exchange, `expected` told ahead: those its request
    /// causes, and those of what follows while a firing of the loaded net is in
    /// flight, each transition function's return as it is told, the earliest
    /// limit when its time comes first, and the ticks a running net asks for.
    /// Where the transcript leaves a firing in flight, that goes on only while
    /// lines are lacking. While they are, and a function the engine abandoned
    /// still runs, its return follows too (PROTOCOL.md §11).
    ///
    /// A return that does not come within this replayer's patience ends the
    /// exchange, short of the lines it lacks.
    ///
    /// # Panics
    ///
    /// Where every line came and such a function still runs: no line tells
    /// of it.
    fn exchange(&mut self, request: Request, expected: &Expected) -> Vec<Value> {
        let mut lines = Vec::new();
        let mut next = Some(Input::Request(request));
        while let Some(input) = next.take() {
            for outgoing in self.owner.handle(input) {
                if let Outgoing::Line(line) = outgoing {
                    gate::no_core_id(&line);
                    lines.push(serde_json::from_str(&line).expect("every line is JSON"));
                }
            }
            if self.owner.wants_tick() {
                next = Some(Input::Tick);
                continue;
            }
            let lacking = lines.len() < expected.lines.len();
            if !lacking && expected.leaves_in_flight {
                break;
            }
            let limit = self.owner.wake_in().map(|left| left + GRACE);
            if limit.is_none() && !(lacking && self.owner.functions_running()) {
                break;
            }
            let wait = limit.map_or(self.patience, |limit| limit.min(self.patience));
            next = match self.returns.recv_timeout(wait) {
                Ok(()) => Some(Input::Returned),
                Err(_) if limit == Some(wait) => Some(Input::Tick),
                Err(_) => {
                    assert!(lacking, "every line came, and a function still runs");
                    None
                }
            };
        }
        lines
    }
}

/// What a transcript expects of one exchange.
struct Expected<'t> {
    lines: &'t [Value],
    /// Whether a firing is in flight once these lines have come, by them and
    /// those before them.
    leaves_in_flight: bool,
}

/// Firings in flight, each by the nested id of its net, as a transcript writes
/// it and none for the loaded net, and its number.
type InFlight = BTreeSet<(Option<String>, u64)>;

/// The firings in flight after `lines`, those of `before` in flight ahead of
/// them: a try launched waits for its end, and a try that failed waits between
/// tries, its next piece told when that try comes due. A `load` or a `reset` ends
/// them all.
fn in_flight(lines: &[Value], before: InFlight) -> InFlight {
    let mut flying = before;
    for line in lines {
        let (event, net) = if line["method"] == "nested" {
            let net = line["params"]["nested_id"].as_str();
            (&line["params"]["event"], net.map(str::to_owned))
        } else {
            (line, None)
        };
        let firing = || {
            let firing = event["params"]["firing"].as_u64();
            (net.clone(), firing.expect("a firing's number"))
        };
        match event["method"].as_str() {
            Some("launched" | "try_launched") => {
                flying.insert(firing());
            }
            Some("landed" | "failed" | "try_failed") => {
                flying.remove(&firing());
            }
            Some("reloaded") => flying.clear(),
            _ => {}
        }
    }
    flying
}

/// What `<id:NAME>` masks have bound so far in one transcript.
type Bindings = BTreeMap<String, String>;

const STRING_MASKS: [&str; 3] = ["<label>", "<time>", "<id>"];
const NUMBER_MASKS: [&str; 2] = ["<ms>", "<stamp>"];
const ANY: &str = "<any>";

/// The `NAME` of a `"<id:NAME>"` mask, if `value` is one.
fn capture_name(value: &str) -> Option<&str> {
    value
        .strip_prefix("<id:")
        .and_then(|rest| rest.strip_suffix('>'))
        .filter(|name| !name.is_empty())
}

/// Whether `actual` matches `expected` with its masks. Binds the captures it
/// meets into `bindings`, which are left as they were when the match fails.
fn matches(expected: &Value, actual: &Value, bindings: &mut Bindings) -> bool {
    let mut trial = bindings.clone();
    let matched = match_value(expected, actual, &mut trial);
    if matched {
        *bindings = trial;
    }
    matched
}

fn match_value(expected: &Value, actual: &Value, bindings: &mut Bindings) -> bool {
    match expected {
        Value::String(mask) if mask == ANY => true,
        Value::String(mask) if STRING_MASKS.contains(&mask.as_str()) => actual.is_string(),
        // `is_number` is false for a boolean: a boolean is not a number.
        Value::String(mask) if NUMBER_MASKS.contains(&mask.as_str()) => actual.is_number(),
        Value::String(mask) if capture_name(mask).is_some() => {
            let name = capture_name(mask).unwrap();
            let Some(actual) = actual.as_str() else {
                return false;
            };
            bindings
                .entry(name.to_owned())
                .or_insert_with(|| actual.to_owned())
                == actual
        }
        Value::Number(e) => actual.is_number() && actual.as_f64() == e.as_f64(),
        Value::Array(e) => actual.as_array().is_some_and(|a| {
            a.len() == e.len() && e.iter().zip(a).all(|(e, a)| match_value(e, a, bindings))
        }),
        Value::Object(e) => actual.as_object().is_some_and(|a| {
            a.len() == e.len()
                && e.iter()
                    .all(|(key, e)| a.get(key).is_some_and(|a| match_value(e, a, bindings)))
        }),
        other => other == actual,
    }
}

/// `value` with every string that is an `"<id:NAME>"` replaced by its
/// binding. A capture is substituted whole: text around one is left as it
/// is (PROTOCOL.md §11). A capture no line has bound is a mismatch that
/// names `where_` and the capture.
fn substitute(value: &Value, bindings: &Bindings, where_: &str) -> Result<Value, Mismatch> {
    Ok(match value {
        Value::String(mask) if capture_name(mask).is_some() => {
            let name = capture_name(mask).unwrap();
            let bound = bindings.get(name).ok_or_else(|| Mismatch {
                message: format!("{where_}: sends the capture {mask}, which no line has bound"),
            })?;
            Value::String(bound.clone())
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| substitute(item, bindings, where_))
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| Ok((k.clone(), substitute(v, bindings, where_)?)))
                .collect::<Result<_, _>>()?,
        ),
        other => other.clone(),
    })
}

/// One way a replay went wrong, with the file and exchange in the message.
struct Mismatch {
    message: String,
}

/// The registry that carries a conformance net of PROTOCOL.md §11 alone, so
/// that its transcripts may pin `describe` in full, or `None` for any other
/// net.
fn conformance_registry(
    net: &str,
    steps: &nets::executor::Steps,
) -> Option<Vec<petritype_runner::NetEntry>> {
    Some(match net {
        "parcel-distribution" => nets::parcel_distribution_registry(),
        "transit" => nets::transit_registry(),
        "wildlife" => nets::wildlife_registry(),
        "shop" => nets::shop_registry(),
        "traffic-light" => nets::traffic_light_registry(),
        "turns" => nets::turns_registry(),
        "levels" => nets::levels_registry(),
        "groups" => nets::groups_registry(),
        "workshop" => nets::workshop_registry(steps),
        "cellar" => nets::cellar_registry(),
        "harbour" => nets::harbour_registry(),
        "odd-names" => nets::odd_names_registry(),
        "couriers" => nets::couriers_registry(),
        "roll-call" => nets::roll_call_registry(),
        "trays" => nets::trays_registry(),
        "post-office" => nets::post_office_registry(),
        "ballroom" => nets::ballroom_registry(),
        "kitchen" => nets::kitchen_registry(),
        "depot" => nets::depot_registry(),
        "crew" => nets::crew_registry(),
        "bakery" => nets::bakery_registry(),
        "kiln" => nets::kiln_registry(),
        "scrapyard" => nets::scrapyard_registry(),
        _ => return None,
    })
}

/// One transcript file, read and checked to be over a conformance net and
/// to load it.
struct Transcript {
    file: String,
    net: String,
    exchanges: Vec<Value>,
}

impl Transcript {
    fn read(path: &Path) -> Result<Transcript, Mismatch> {
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        let whole = |message: String| Mismatch { message };
        let text =
            std::fs::read_to_string(path).map_err(|e| whole(format!("{file}: unreadable: {e}")))?;
        let transcript: Value = serde_json::from_str(&text)
            .map_err(|e| whole(format!("{file}: not a transcript: {e}")))?;
        let net = transcript["net"].as_str().expect("a net name").to_owned();
        let exchanges = transcript["exchanges"]
            .as_array()
            .expect("exchanges")
            .clone();
        if !exchanges
            .iter()
            .any(|x| x["send"]["method"] == "load" && x["send"]["params"]["net"] == net)
        {
            return Err(whole(format!("{file}: never loads its own net {net:?}")));
        }
        if conformance_registry(&net, &nets::executor::Steps::default()).is_none() {
            return Err(whole(format!(
                "{file}: {net:?} is no conformance net of PROTOCOL.md §11"
            )));
        }
        Ok(Transcript {
            file,
            net,
            exchanges,
        })
    }
}

/// Replays one transcript through a fresh `Owner` carrying its net alone
/// ([`conformance_registry`]) and returns every mismatch ([`compare`]).
fn replay(path: &Path) -> Vec<Mismatch> {
    replay_carrying(path, |net, steps| {
        conformance_registry(net, steps).expect("checked when read")
    })
}

/// Replays one transcript as [`replay`] does, through an `Owner` carrying
/// what `registry` gives for the transcript's net, told by the steps of the
/// pool the owner hands the tasks of async functions to, as the example
/// binary does.
fn replay_carrying(
    path: &Path,
    registry: impl FnOnce(&str, &nets::executor::Steps) -> Vec<petritype_runner::NetEntry>,
) -> Vec<Mismatch> {
    let transcript = match Transcript::read(path) {
        Ok(transcript) => transcript,
        Err(mismatch) => return vec![mismatch],
    };
    let pool = nets::executor::Pool::new(2);
    let mut owner = Owner::new(
        registry(&transcript.net, &pool.steps()),
        Default::default(),
        Duration::from_secs(30),
    );
    owner.set_spawner(pool.spawner());
    replay_through(&mut Replayer::new(owner), &transcript)
}

/// [`compare`], through `replayer`.
fn replay_through(replayer: &mut Replayer, transcript: &Transcript) -> Vec<Mismatch> {
    compare(transcript, |request, expected| {
        replayer.exchange(request, expected)
    })
}

/// Sends each exchange's request through `deliver`, which returns every
/// line it causes and is told what the exchange expects,
/// and returns every mismatch: the first line that differs in each
/// exchange, the first that never came, or the line count; and a firing in
/// flight as the transcript ends, whose lines none would compare. An exchange
/// that goes wrong binds nothing, and the replay goes on to the next, so that one
/// difference does not hide the rest; but it ends at an exchange that lacks a
/// line, which was waited for, and which would be told among the next exchange's
/// lines if it came late.
fn compare(
    transcript: &Transcript,
    mut deliver: impl FnMut(Request, &Expected) -> Vec<Value>,
) -> Vec<Mismatch> {
    let file = &transcript.file;
    let mut bindings = Bindings::new();
    let mut mismatches = Vec::new();
    let mut flying = InFlight::new();
    for (index, exchange) in transcript.exchanges.iter().enumerate() {
        let expected = exchange["expect"].as_array().expect("expect");
        flying = in_flight(expected, flying);
        let send = &exchange["send"];
        let method = send["method"].as_str().expect("a method").to_owned();
        let where_ = format!("{file}, exchange {index} ({method})");
        let params = send.get("params").cloned().unwrap_or_else(|| json!({}));
        let params = match substitute(&params, &bindings, &where_) {
            Ok(params) => params,
            Err(mismatch) => {
                mismatches.push(mismatch);
                continue;
            }
        };
        let request = Request {
            id: (index + 1).to_string(),
            method,
            params,
        };
        let leaves_in_flight = !flying.is_empty();
        let actual = deliver(
            request,
            &Expected {
                lines: expected,
                leaves_in_flight,
            },
        );
        let came = || {
            let came: Vec<String> = actual.iter().map(Value::to_string).collect();
            came.join("\n  ")
        };
        let mut trial = bindings.clone();
        let differs = expected
            .iter()
            .zip(&actual)
            .position(|(e, a)| !matches(e, a, &mut trial));
        let message = if let Some(line) = differs {
            Some(format!(
                "{where_}, line {line}:\n  expected {}\n  actual   {}",
                expected[line], actual[line]
            ))
        } else if let Some(lacks) = expected.get(actual.len()) {
            Some(format!(
                "{where_}, line {} never came:\n  expected {lacks}\nthe lines that came, of {}:\n  {}",
                actual.len(),
                expected.len(),
                came()
            ))
        } else if expected.len() != actual.len() {
            Some(format!(
                "{where_}: expected {} lines, got {}:\n  {}",
                expected.len(),
                actual.len(),
                came()
            ))
        } else {
            None
        };
        match message {
            Some(message) => mismatches.push(Mismatch { message }),
            None => bindings = trial,
        }
        if actual.len() < expected.len() {
            return mismatches;
        }
    }
    if !flying.is_empty() {
        let message = format!("{file} ends with a firing in flight: {flying:?}");
        mismatches.push(Mismatch { message });
    }
    mismatches
}

/// The `*.json` files in `dir`, sorted.
fn transcripts_in(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {dir:?}: {e}"))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    paths
}

#[test]
fn every_transcript_holds() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/protocol");
    let paths = transcripts_in(&dir);
    assert!(paths.len() >= 3, "the transcripts are missing from {dir:?}");
    let mismatches: Vec<String> = paths
        .iter()
        .flat_map(|path| replay(path))
        .map(|m| m.message)
        .collect();
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n\n"));
}

/// `running` and `running_stamp` as `line` says them (PROTOCOL.md §4): in a
/// notification, once more in the event a `nested` wraps, in a result and in
/// the `data` of an `overtaken`. None for a line that says neither, and
/// `null` for one of the two left out.
fn running_told(line: &Value) -> Vec<(&Value, &Value)> {
    let body = line
        .get("params")
        .or_else(|| line.get("result"))
        .unwrap_or(&line["error"]["data"]);
    let mut said = Vec::new();
    if body.get("running").is_some() || body.get("running_stamp").is_some() {
        said.push((&body["running"], &body["running_stamp"]));
    }
    if line["method"] == "nested" {
        said.extend(running_told(&body["event"]));
    }
    said
}

/// Where the `running_stamp` of `exchanges` is not the count of the changes
/// of `running` from 0 at rest (PROTOCOL.md §4): from line to line it rises
/// by one where `running` changes and stays where it does not, a `nested`
/// and the event it wraps saying the same.
fn out_of_step(exchanges: &[Value]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut last = (json!(false), json!(0));
    for (index, exchange) in exchanges.iter().enumerate() {
        let lines = exchange["expect"].as_array().expect("expect");
        for (line, told) in lines.iter().enumerate() {
            for (running, stamp) in running_told(told) {
                let changes = u64::from(*running != last.0);
                let expected = last.1.as_u64().map(|last| last + changes);
                if !running.is_boolean() || stamp.as_u64() != expected {
                    problems.push(format!(
                        "exchange {index}, line {line}: running {running} at {stamp}, not {expected:?}"
                    ));
                }
                last = (running.clone(), stamp.clone());
            }
        }
    }
    problems
}

#[test]
fn a_transcript_s_running_stamp_rises_where_running_changes_and_nowhere_else() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/protocol");
    let paths = transcripts_in(&dir);
    assert!(
        paths.len() >= 32,
        "the transcripts are missing from {dir:?}"
    );
    for path in paths {
        let Ok(Transcript {
            file, exchanges, ..
        }) = Transcript::read(&path)
        else {
            panic!("{path:?} is no transcript");
        };
        let tells = exchanges
            .iter()
            .flat_map(|exchange| exchange["expect"].as_array().expect("expect"))
            .any(|line| !running_told(line).is_empty());
        assert!(tells, "{file} never says whether the net runs");
        let problems = out_of_step(&exchanges);
        assert!(problems.is_empty(), "{file}:\n{}", problems.join("\n"));
    }
}

/// Whichever stamp it is, a notification's, one inside a `nested`, a
/// result's or an `overtaken`'s; and whichever `running`.
#[test]
fn a_transcript_with_one_stamp_altered_is_out_of_step() {
    let told = |is: bool, stamp: u64| json!({"running": is, "running_stamp": stamp});
    let mut nested = told(true, 1);
    nested["event"] = json!({"method": "landed", "params": told(true, 1)});
    let mut overtaken = told(true, 1);
    overtaken["last_applied"] = json!(2);
    let exchanges = [
        json!({"expect": [{"method": "reloaded", "params": told(false, 0)},
                          {"id": "1", "result": told(false, 0)}]}),
        json!({"expect": [{"id": "2", "result": told(true, 1)},
                          {"method": "nested", "params": nested}]}),
        json!({"expect": [{"id": "3", "error": {"code": "overtaken", "data": overtaken}}]}),
        json!({"expect": [{"id": "4", "error": {"code": "not_enabled"}},
                          {"id": "5", "result": {"status": "ok"}}]}),
        json!({"expect": [{"id": "6", "result": told(false, 2)}]}),
    ];
    assert_eq!(out_of_step(&exchanges), Vec::<String>::new());
    for (exchange, body) in [
        (0, "/expect/0/params"),
        (0, "/expect/1/result"),
        (1, "/expect/0/result"),
        (1, "/expect/1/params"),
        (1, "/expect/1/params/event/params"),
        (2, "/expect/0/error/data"),
        (4, "/expect/0/result"),
    ] {
        let kept = exchanges[exchange].pointer(body).expect("a pair");
        let stamp = kept["running_stamp"].as_i64().expect("a stamp");
        for (key, value) in [
            ("running_stamp", json!(stamp + 1)),
            ("running_stamp", json!(stamp - 1)),
            ("running", json!(kept["running"] == false)),
        ] {
            let mut exchanges = exchanges.clone();
            exchanges[exchange].pointer_mut(body).expect("a pair")[key] = value.clone();
            assert!(
                !out_of_step(&exchanges).is_empty(),
                "exchange {exchange}, {body}: {key} {value}"
            );
        }
    }
}

/// Starts a transition function's thread, which waits four of `Dry`'s
/// real-time limits before it calls its function: a machine slow to begin
/// one.
fn a_late_thread(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    thread::Builder::new()
        .spawn(move || {
            thread::sleep(4 * nets::workshop::DRY_LIMIT);
            work();
        })
        .map(drop)
}

/// Recording 12 holds however late a transition function begins: the
/// workshop's real time stands still until `Dry`'s function moves it, so
/// `Dry`'s firing runs out of time while its function runs, and the
/// function is abandoned, as on a quick machine. Each function's thread
/// here waits four of `Dry`'s limits before it begins.
#[test]
fn the_failures_transcript_holds_however_late_a_transition_function_begins() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/protocol/12_failures.json");
    let mismatches: Vec<String> = replay_carrying(&path, |_, steps| {
        let steps = steps.clone();
        nets::workshop_registry_built_by(move |params| {
            let mut net = nets::workshop::workshop(params, &steps)?;
            net.set_thread_starter(a_late_thread);
            Ok(net)
        })
    })
    .into_iter()
    .map(|m| m.message)
    .collect();
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n\n"));
}

const SCRAPYARD: &str = "38_a_firing_inside_in_flight.json";

fn transcript(file: &str) -> Transcript {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/protocol")
        .join(file);
    Transcript::read(&path).unwrap_or_else(|mismatch| panic!("{}", mismatch.message))
}

/// The lines that exchange `at` of `transcript` expects.
fn expect_of(transcript: &mut Transcript, at: usize) -> &mut Vec<Value> {
    let lines = transcript.exchanges[at]["expect"].as_array_mut();
    lines.expect("expect")
}

/// What a replay of `transcript` finds, waiting `patience` for a return, each
/// message alone. Where it leaves the scrapyard's gate shut, the gate is opened
/// after, so that the function that waits there ends with the test.
fn found_in(transcript: &Transcript, patience: Duration) -> Vec<String> {
    let steps = nets::executor::Steps::default();
    let registry = conformance_registry(&transcript.net, &steps).expect("a conformance net");
    let owner = Owner::new(registry, Default::default(), Duration::from_secs(30));
    let mut replayer = Replayer::new(owner);
    replayer.patience = patience;
    let found = replay_through(&mut replayer, transcript);
    if transcript.net == "scrapyard" {
        for (method, params) in [
            ("inject", json!({"place": "Keys", "token": "key"})),
            ("fire", json!({"transition": "Open the gate"})),
        ] {
            let _ = replayer.owner.handle(Input::Request(Request {
                id: "gate".to_owned(),
                method: method.to_owned(),
                params,
            }));
        }
    }
    found.into_iter().map(|mismatch| mismatch.message).collect()
}

/// Each net counts its firings from 1, a firing between tries is not in flight,
/// and a load or a reset ends every one.
#[test]
fn which_firings_a_transcripts_lines_leave_in_flight() {
    let told = |method: &str, firing: u64| json!({"method": method, "params": {"firing": firing, "transition": "T"}});
    let inside = |event: Value| json!({"method": "nested", "params": {"nested_id": "<id:car>", "event": event}});
    let none = InFlight::new;
    let in_the_car = InFlight::from([(Some("<id:car>".to_owned()), 1)]);
    let one = in_flight(
        &[
            told("launched", 1),
            inside(told("launched", 1)),
            told("landed", 1),
            json!({"id": "2", "result": {}}),
        ],
        none(),
    );
    assert_eq!(one, in_the_car);
    let two = in_flight(&[told("launched", 2)], one.clone());
    assert_eq!(
        two,
        InFlight::from([(None, 2), (Some("<id:car>".to_owned()), 1)])
    );
    assert_eq!(in_flight(&[inside(told("failed", 1))], one.clone()), none());
    assert_eq!(
        in_flight(&[inside(told("try_failed", 1))], one.clone()),
        none()
    );
    assert_eq!(in_flight(&[inside(told("try_launched", 1))], none()), one);
    assert_eq!(in_flight(&[told("reserved", 3)], none()), none());
    let reloaded = json!({"method": "reloaded", "params": {"generation": 2}});
    assert_eq!(in_flight(&[reloaded], one), none());
}

/// The transcript stops while `Remove radio` waits at the gate, and expects it to
/// land. Nothing after that line is compared, not even an exchange that differs.
#[test]
fn a_replay_that_expects_a_line_that_never_comes_fails_and_says_which() {
    let mut cut = transcript(SCRAPYARD);
    expect_of(&mut cut, 3).clear();
    let landing = expect_of(&mut cut, 12)
        .iter()
        .find(|line| line["params"]["event"]["params"]["transition"] == "Remove radio")
        .expect("it lands there")
        .clone();
    cut.exchanges.truncate(4);
    expect_of(&mut cut, 2).push(landing);
    let found = found_in(&cut, Duration::ZERO);
    let [message] = &found[..] else {
        panic!("{found:?}");
    };
    let named = format!("{SCRAPYARD}, exchange 2 (fire), line 4 never came");
    assert!(message.starts_with(&named), "{message}");
    assert!(message.contains(r#""Remove radio""#), "{message}");
}

/// Cut short after the answer to its `start`, `10_turns` leaves no firing in
/// flight, so the replay follows the run to its end. In `38`, the lines that a
/// request causes at once are all compared though a firing is left in flight. And
/// a transcript may not end with a firing in flight.
#[test]
fn a_replay_finds_the_lines_that_a_transcript_does_not_expect() {
    let mut turns = transcript("10_turns.json");
    let started = |exchange: &Value| exchange["send"]["method"] == "start";
    let at = turns.exchanges.iter().position(started).expect("a start");
    turns.exchanges.truncate(at + 1);
    let lines = expect_of(&mut turns, at);
    let all = lines.len();
    let answer = lines.iter().position(|line| line.get("id").is_some());
    let kept = answer.expect("an answer") + 1;
    lines.truncate(kept);
    assert!(kept < all && in_flight(lines, InFlight::new()).is_empty());
    let found = found_in(&turns, PATIENCE);
    let says = format!("exchange {at} (start): expected {kept} lines, got {all}:");
    assert!(found.len() == 1 && found[0].contains(&says), "{found:?}");

    let ends = format!("{SCRAPYARD} ends with a firing in flight");
    let mut cut = transcript(SCRAPYARD);
    cut.exchanges.truncate(3);
    let found = found_in(&cut, PATIENCE);
    assert!(found.len() == 1 && found[0].starts_with(&ends), "{found:?}");
    expect_of(&mut cut, 2).pop();
    let found = found_in(&cut, PATIENCE);
    let says = "exchange 2 (fire): expected 3 lines, got 4:";
    assert!(found.len() == 2 && found[0].contains(says), "{found:?}");
}

/// A process that wrote those lines and writes no more.
#[test]
fn a_reader_over_pipes_leaves_in_flight_what_the_lines_it_expects_do() {
    let mut scrapyard = transcript(SCRAPYARD);
    let launched = std::mem::take(expect_of(&mut scrapyard, 2));
    let opened = std::mem::take(expect_of(&mut scrapyard, 12));
    let read = |written: &[Value], id: &str, expected: &[Value]| {
        let (write, lines) = mpsc::channel();
        for line in written {
            write.send(line.to_string()).expect("it is read here");
        }
        let patience = Duration::ZERO;
        Written { lines, patience }.exchange(id, expected)
    };
    let both = [&launched[..], &opened[..]].concat();
    assert_eq!(read(&both, "3", &launched), launched);
    // One line short, and with the landing that the function's return causes.
    assert_eq!(read(&opened[..4], "13", &opened), opened[..4]);
    assert_eq!(read(&opened, "13", &opened), opened);
    // A firing that no line expected is followed to its end.
    let more =
        |method: &str| json!({"method": method, "params": {"firing": 9, "transition": "Crush"}});
    let unexpected = [&launched[..], &[more("launched"), more("landed")]].concat();
    let ahead = [&[more("launched")], &launched[..], &[more("landed")]].concat();
    assert_eq!(read(&ahead, "3", &launched), ahead);
    assert_eq!(read(&unexpected, "3", &launched), launched);
}

/// Where the shared transcripts are: `PETRITYPE_PROTOCOL_TRANSCRIPTS`, or the
/// Python repository checked out beside this one.
fn shared_dir() -> PathBuf {
    std::env::var_os("PETRITYPE_PROTOCOL_TRANSCRIPTS").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../petritype/tests/protocol"),
        PathBuf::from,
    )
}

/// The shared transcripts of PROTOCOL.md §11 where the Python repository
/// keeps them (§11 makes it their home), replayed exactly as the copies in
/// `tests/protocol/` are: from a sibling checkout, or from
/// `PETRITYPE_PROTOCOL_TRANSCRIPTS`. Where neither is there (a crates.io
/// build, a CI job with one repository) it says so and passes, and the
/// copies still run.
#[test]
fn the_shared_transcripts_hold() {
    let dir = shared_dir();
    if !dir.is_dir() {
        eprintln!(
            "skipped: no shared transcripts at {dir:?} \
             (check out petritype beside petritype-rs or set PETRITYPE_PROTOCOL_TRANSCRIPTS)"
        );
        return;
    }
    let paths = transcripts_in(&dir);
    assert!(!paths.is_empty(), "no transcripts in {dir:?}");
    let mismatches: Vec<String> = paths
        .iter()
        .flat_map(|path| replay(path))
        .map(|m| m.message)
        .collect();
    assert!(
        mismatches.is_empty(),
        "{} mismatches over {} shared transcripts in {dir:?}:\n\n{}",
        mismatches.len(),
        paths.len(),
        mismatches.join("\n\n")
    );
}

/// The example binary started with `--net`, carrying one net alone, and
/// spoken to over real pipes.
struct Pipes {
    child: Child,
    stdin: Option<ChildStdin>,
    written: Written,
}

/// What a process writes, a line at a time, and how long the next is waited for.
struct Written {
    lines: Receiver<String>,
    patience: Duration,
}

impl Written {
    /// The next line that is no `heartbeat`, or `None` where none came.
    fn next(&self) -> Result<Value, RecvTimeoutError> {
        loop {
            let text = self.lines.recv_timeout(self.patience)?;
            let value: Value = serde_json::from_str(&text)
                .unwrap_or_else(|e| panic!("stdout carried a non-JSON line {text:?}: {e}"));
            if value["method"] != "heartbeat" {
                return Ok(value);
            }
        }
    }

    /// The lines of the request `id`: every line up to its response, and after it,
    /// while fewer than `expected` have come or they leave more firings in flight
    /// than those do, what follows, as the landings of functions follow a `fire`
    /// answered at launch and the firings of a running net the answer to
    /// `start`. A line that never comes ends the wait.
    fn exchange(&self, id: &str, expected: &[Value]) -> Vec<Value> {
        let leaves = in_flight(expected, InFlight::new()).len();
        let mut lines: Vec<Value> = Vec::new();
        let mut answered = false;
        while !answered
            || lines.len() < expected.len()
            || in_flight(&lines, InFlight::new()).len() > leaves
        {
            let Ok(line) = self.next() else {
                break;
            };
            answered |= line.get("method").is_none() && line["id"] == id;
            lines.push(line);
        }
        lines
    }
}

impl Pipes {
    fn spawn(binary: &Path, net: &str) -> Pipes {
        let mut child = Command::new(binary)
            .args(["--net", net])
            // An hour between heartbeats, so that none comes while a
            // transcript replays: a heartbeat belongs to no exchange.
            .env("PETRITYPE_RUNNER_HEARTBEAT_MS", "3600000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("the example starts");
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if tx.send(line.expect("stdout is UTF-8")).is_err() {
                    return;
                }
            }
        });
        Pipes {
            child,
            stdin,
            written: Written {
                lines,
                patience: PATIENCE,
            },
        }
    }

    /// Sends `request` and gathers the lines it causes ([`Written::exchange`]).
    fn exchange(&mut self, request: Request, expected: &[Value]) -> Vec<Value> {
        let line = json!({"id": request.id, "method": request.method, "params": request.params});
        let stdin = self.stdin.as_mut().expect("stdin is open");
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        self.written.exchange(&request.id, expected)
    }

    /// Closes stdin, which ends the process, and waits for it to exit:
    /// for its output to close, each line waited for as in an exchange, and then
    /// for its status. A process that kept its output open fails the test
    /// rather than hang it. The lines that no exchange read.
    fn finish(mut self) -> Vec<Value> {
        drop(self.stdin.take());
        let mut left = Vec::new();
        loop {
            match self.written.next() {
                Ok(line) => left.push(line),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    let _ = self.child.kill();
                    panic!("the process kept its output open after its input closed");
                }
            }
        }
        let status = self.child.wait().unwrap();
        assert!(status.success(), "exit {status:?}");
        left
    }
}

/// The shared transcripts in `tests/protocol/`, replayed over real pipes
/// against the example binary started with
/// `--net <net>`, so that it carries the transcript's net alone and its
/// `describe` is the one the transcript pins in full (PROTOCOL.md §11). The
/// rules are those of the replay without a process; only the lines come
/// from the binary.
#[test]
fn the_shared_transcripts_hold_over_real_pipes() {
    let binary = common::example_binary();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/protocol");
    let mut replayed = Vec::new();
    let mut mismatches = Vec::new();
    for path in transcripts_in(&dir) {
        let transcript = match Transcript::read(&path) {
            Ok(transcript) => transcript,
            Err(mismatch) => {
                mismatches.push(mismatch.message);
                continue;
            }
        };
        let mut pipes = Pipes::spawn(&binary, &transcript.net);
        mismatches.extend(
            compare(&transcript, |request, expected| {
                pipes.exchange(request, expected.lines)
            })
            .into_iter()
            .map(|m| m.message),
        );
        let left = pipes.finish();
        if !left.is_empty() {
            let file = &transcript.file;
            mismatches.push(format!("{file}: lines after the last exchange: {left:?}"));
        }
        replayed.push(transcript.file);
    }
    assert!(
        replayed.iter().any(|file| file == "12_failures.json"),
        "the shared transcripts are missing from {dir:?}: {replayed:?}"
    );
    assert!(
        mismatches.is_empty(),
        "{} mismatches over real pipes in {replayed:?}:\n\n{}",
        mismatches.len(),
        mismatches.join("\n\n")
    );
}

#[test]
fn the_masks() {
    let b = &mut Bindings::new();
    assert!(matches(
        &json!({"a": "<time>", "b": "<ms>"}),
        &json!({"a": "x", "b": 1.5}),
        b
    ));
    assert!(!matches(&json!({"a": "<ms>"}), &json!({"a": "1"}), b));
    assert!(
        !matches(&json!({"a": "<stamp>"}), &json!({"a": true}), b),
        "a boolean is not a number"
    );
    assert!(
        !matches(&json!({"a": 1}), &json!({"a": 1, "b": 2}), b),
        "exact keys"
    );
    assert!(matches(&json!(0), &json!(0.0), b));
    assert!(!matches(&json!(1), &json!(true), b) && !matches(&json!(true), &json!(1), b));
    assert!(matches(
        &json!({"d": "<any>"}),
        &json!({"d": {"x": [1, 2]}}),
        b
    ));
    assert!(matches(&json!({"d": "<any>"}), &json!({"d": null}), b));
    assert!(
        matches(
            &json!({"error": "<label>", "transition": "Glaze"}),
            &json!({"error": "Cracked bowl broke", "transition": "Glaze"}),
            b
        ) && !matches(
            &json!({"error": "<label>"}),
            &json!({"error": {"code": "unknown_place", "message": "x"}}),
            b
        ),
        "a failure's error text is masked as a string; an error object is no string"
    );
    assert!(
        !matches(&json!([1, 2]), &json!([2, 1]), b),
        "an array in order, a topology's arcs included"
    );
    assert!(
        !matches(&json!({"<unordered>": [1, 2]}), &json!([2, 1]), b),
        "no mask matches an array in any order"
    );
}

#[test]
fn captures() {
    let b = &mut Bindings::new();
    assert!(matches(&json!(["<id:x>", "<id:x>"]), &json!(["7", "7"]), b));
    assert_eq!(b.get("x").map(String::as_str), Some("7"));
    assert!(!matches(&json!("<id:x>"), &json!("8"), b), "bound already");
    assert!(
        !matches(&json!("<id:z>"), &json!(8), b),
        "a capture is a string"
    );
    assert!(
        !matches(&json!(["<id:y>", "<id:y>"]), &json!(["1", "2"]), b) && !b.contains_key("y"),
        "a failed match binds nothing"
    );
    assert_eq!(
        substitute(&json!({"id": "<id:x>", "n": ["<id:x>"]}), b, "here").ok(),
        Some(json!({"id": "7", "n": ["7"]}))
    );
    assert_eq!(
        substitute(&json!("<id:>"), b, "here").ok(),
        Some(json!("<id:>")),
        "an empty name is no capture"
    );
    assert_eq!(
        substitute(
            &json!({"path": [{"place": "Depot", "token": "<id:x>", "net": "cabin"}]}),
            b,
            "here"
        )
        .ok(),
        Some(json!({"path": [{"place": "Depot", "token": "7", "net": "cabin"}]})),
        "a token id in a step of a path"
    );
    assert_eq!(
        substitute(&json!("#<id:x>/cabin"), b, "here").ok(),
        Some(json!("#<id:x>/cabin")),
        "a capture is substituted whole, never inside a longer string"
    );
}

/// A capture sent before any line bound it is a mismatch naming the
/// recording, the exchange and the capture, and the replay goes on.
#[test]
fn a_capture_never_bound_is_a_mismatch() {
    let b = &Bindings::new();
    let mismatch = substitute(
        &json!({"path": [{"place": "Rack", "token": "<id:bottle>"}]}),
        b,
        "13_ports_from_outside.json, exchange 4 (get_state)",
    )
    .expect_err("an unbound capture is a mismatch");
    assert!(
        mismatch.message.contains("13_ports_from_outside.json")
            && mismatch.message.contains("exchange 4")
            && mismatch.message.contains("<id:bottle>"),
        "{}",
        mismatch.message
    );
    let transcript = Transcript {
        file: "made_up.json".to_owned(),
        net: "traffic-light".to_owned(),
        exchanges: vec![
            json!({"send": {"method": "get_token", "params": {"id": "<id:note>"}}, "expect": []}),
            json!({"send": {"method": "describe"}, "expect": []}),
        ],
    };
    let mut sent = Vec::new();
    let mismatches = compare(&transcript, |request, _| {
        sent.push(request.method);
        Vec::new()
    });
    assert_eq!(
        sent,
        ["describe"],
        "the exchange that cannot be sent is not sent"
    );
    assert_eq!(mismatches.len(), 1);
    assert!(
        mismatches[0]
            .message
            .contains("made_up.json, exchange 0 (get_token)")
            && mismatches[0].message.contains("<id:note>"),
        "{}",
        mismatches[0].message
    );
}

/// So that a replay waits for a line that never comes once, and not in every
/// exchange after it. The first line that differs is told before one that is
/// lacking.
#[test]
fn a_replay_ends_at_an_exchange_that_lacks_a_line() {
    let exchange = json!({"send": {"method": "describe"}, "expect": [1, 2]});
    let transcript = Transcript {
        file: "made_up.json".to_owned(),
        net: "traffic-light".to_owned(),
        exchanges: vec![exchange.clone(), exchange],
    };
    for (came, says) in [
        (
            json!(1),
            "made_up.json, exchange 0 (describe), line 1 never came",
        ),
        (json!(3), "made_up.json, exchange 0 (describe), line 0:"),
    ] {
        let found = compare(&transcript, |_, _| vec![came.clone()]);
        assert_eq!(found.len(), 1);
        assert!(found[0].message.starts_with(says), "{}", found[0].message);
    }
}

/// What `transition`'s output arc `arc` of `net` declares: its count, in
/// the drawing's words, and the input arc it passes on.
fn declared(net: &petritype::Net, transition: &str, arc: &str) -> (String, Option<String>) {
    let id = net.transition_named(transition).expect("the transition");
    net.arcs()
        .find_map(|info| match info {
            petritype::ArcInfo::Output {
                name,
                transition,
                count,
                passes_on,
                ..
            } if transition == id && name == arc => Some((count.to_string(), passes_on)),
            _ => None,
        })
        .expect("the output arc")
}

/// One reach entry as [`reached`] reads it: its place, its count, the arc
/// it passes on and what it removes.
type Entry = (String, Option<String>, Option<String>, Option<String>);

/// What the reach of `transition`'s input arc `arc` of `net` declares:
/// each entry's place, its count in the drawing's words, `None` for none,
/// the input arc it passes on, and what it removes in the drawing's words,
/// `None` for none.
fn reached(net: &petritype::Net, transition: &str, arc: &str) -> Vec<Entry> {
    let id = net.transition_named(transition).expect("the transition");
    net.arcs()
        .find_map(|info| match info {
            petritype::ArcInfo::Input {
                name,
                transition,
                reaches,
                ..
            } if transition == id && name == arc => Some(
                reaches
                    .into_iter()
                    .map(|entry| {
                        (
                            entry.place.clone(),
                            entry.count.as_ref().map(ToString::to_string),
                            entry.passes_on.clone(),
                            entry.removes.as_ref().map(ToString::to_string),
                        )
                    })
                    .collect(),
            ),
            _ => None,
        })
        .expect("the input arc")
}

/// A conformance net's arcs declare what its Python twin's do. `trays`'
/// `Collect` collects at least one shot, which its guard makes sure of,
/// removing every shot from the tray, at least one, and putting none there;
/// `Hand Over` moves the order it took into the unit, and `Change Order`
/// removes the one order there and moves the change it took in. `workshop`'s `Mould` declares nothing, its firing
/// failing for the place it names, which is no output. `post-office`'s
/// `Deliver` moves the letter it took into the post. In `transit`, each
/// `Board` moves the passenger it took in at the door, each `Alight` lets
/// exactly one passenger out, whom its guard makes sure of, removing them
/// from the door and putting none there, and `Arrive` removes every closed
/// door, any number, and puts none back among the closed ones. `kiln`'s
/// places declare their limits, a crate's `Slots` its own, every transition
/// function but `Throw`'s passes its pots on, `Pack` moves the pot it took
/// into the crate, `Throw` fires in batches of 2 to 3, a new pot a time,
/// the two arcs that leave their amount to the function read their most from
/// `load`, one of them again as its firing lands, and its controls act on
/// `Shelf`, with code of their own and no action, and on `Load`.
#[test]
fn the_conformance_nets_declare_as_their_twins_do() {
    let none = petritype_runner::Params::new();
    let entry = |place: &str, count: Option<&str>, passes_on: Option<&str>| {
        (
            place.to_owned(),
            count.map(str::to_owned),
            passes_on.map(str::to_owned),
            None,
        )
    };
    let removes =
        |place: &str, removes: &str| (place.to_owned(), None, None, Some(removes.to_owned()));
    let trays = nets::trays::trays(&none).expect("trays builds");
    assert_eq!(
        declared(&trays, "Collect", "shots"),
        ("1..any".to_owned(), None)
    );
    assert_eq!(
        reached(&trays, "Collect", "unit"),
        [removes("Shots Out", "1..any")]
    );
    assert_eq!(
        reached(&trays, "Hand Over", "unit"),
        [entry("Orders In", Some("as many as order"), Some("order"))]
    );
    assert_eq!(
        reached(&trays, "Change Order", "unit"),
        [(
            "Orders In".to_owned(),
            Some("as many as change".to_owned()),
            Some("change".to_owned()),
            Some("1".to_owned()),
        )]
    );
    let workshop = nets::workshop::workshop(&none, &nets::executor::Steps::default())
        .expect("workshop builds");
    assert_eq!(
        declared(&workshop, "Mould", "pot"),
        (petritype::OutputCount::ONE.to_string(), None)
    );
    let post = nets::post_office::post_office(&none).expect("post-office builds");
    assert_eq!(
        reached(&post, "Deliver", "post"),
        [entry("Inbox", Some("as many as letter"), Some("letter"))]
    );
    let city = nets::transit(serde_json::from_value(serde_json::json!({})).unwrap())
        .expect("transit builds");
    for stop in ["Depot", "Central", "Harbour", "Airport"] {
        let alight = format!("Alight {stop}");
        assert_eq!(
            declared(&city, &alight, "arrived"),
            (petritype::OutputCount::ONE.to_string(), None),
            "{alight}"
        );
        assert_eq!(
            reached(&city, &alight, "vehicle"),
            [removes("Door", "1")],
            "{alight}"
        );
        let board = format!("Board {stop}");
        assert_eq!(
            reached(&city, &board, "vehicle"),
            [entry(
                "Door",
                Some("as many as passenger"),
                Some("passenger")
            )],
            "{board}"
        );
    }
    assert_eq!(
        reached(&city, "Arrive", "vehicle"),
        [
            removes("Doors Closed", "0..any"),
            entry("Doors Open", None, None),
            entry("Announcements", None, None),
        ]
    );
    let kiln = nets::kiln::kiln(&none).expect("kiln builds");
    let limits = |net: &petritype::Net| -> Vec<(String, Option<u32>, u32, bool)> {
        net.places()
            .map(|(_, place)| {
                (
                    place.name.to_owned(),
                    place.capacity,
                    place.minimum,
                    place.port,
                )
            })
            .collect()
    };
    let place = |name: &str, capacity: Option<u32>, minimum: u32, port: bool| {
        (name.to_owned(), capacity, minimum, port)
    };
    assert_eq!(
        limits(&kiln),
        [
            place("Greenware", Some(6), 0, true),
            place("Kiln", Some(3), 0, false),
            place("Shelf", None, 2, false),
            place("Crates", None, 0, false),
            place("Sold", None, 0, false),
            place("Clay", None, 0, true),
            place("Wheel", None, 0, false),
            place("Inspectors", None, 0, true),
            place("Glaze", None, 0, true),
        ]
    );
    // `Glaze` is a quantitative place, whose capacity the recording tells. `Thin`
    // and `Thin Rechecked` differ in one option of the arc they put along.
    let amounts: Vec<_> = kiln
        .amount_arcs()
        .map(|arc| {
            let (_, transition) = kiln
                .transitions()
                .find(|(id, _)| *id == arc.transition)
                .expect("its transition");
            let most = arc.at_most.and_then(|most| match most {
                petritype::BindingBound::Parameter(name) => Some(name),
                petritype::BindingBound::Number(_) => None,
            });
            (
                transition.name.to_owned(),
                arc.name,
                most,
                arc.recheck_limits_when_landing,
            )
        })
        .collect();
    let arc = |transition: &str, arc: &str, most: Option<&str>, rechecks: bool| {
        let most = most.map(str::to_owned);
        (transition.to_owned(), arc.to_owned(), most, rechecks)
    };
    assert_eq!(
        amounts,
        [
            arc("Thin", "thinned", Some("load"), false),
            arc("Thin", "glaze", None, false),
            arc("Thin Rechecked", "thinned", Some("load"), true),
            arc("Thin Rechecked", "glaze", None, false),
        ]
    );
    let a_crate = nets::kiln::templates()
        .build("crate", &petritype::Params::new())
        .expect("a crate builds");
    assert_eq!(limits(&a_crate), [place("Slots", Some(2), 0, false)]);
    assert!(a_crate.is_exposed());
    for (transition, arc, input) in [
        ("Load", "loaded", "pots"),
        ("Fire", "fired", "pots"),
        ("Pack", "packed", "crate"),
        ("Sell", "sold", "pots"),
    ] {
        assert_eq!(
            declared(&kiln, transition, arc),
            (format!("as many as {input}"), Some(input.to_owned())),
            "{transition}"
        );
    }
    assert_eq!(
        reached(&kiln, "Pack", "crate"),
        [entry("Slots", Some("as many as pot"), Some("pot"))]
    );
    // `Throw` fires in batches of 2 to 3, a new pot a time.
    assert_eq!(
        declared(&kiln, "Throw", "thrown"),
        (petritype::OutputCount::ONE.to_string(), None)
    );
    let throw = kiln.transition_named("Throw").expect("Throw");
    assert_eq!(
        kiln.transitions()
            .find(|(id, _)| *id == throw)
            .and_then(|(_, info)| info.batch),
        Some(petritype::Batch {
            at_least: 2,
            at_most: Some(3)
        })
    );
    let controls: Vec<_> = kiln
        .controls()
        .iter()
        .map(|control| {
            (
                control.name(),
                control.label(),
                control.node(),
                control.action(),
            )
        })
        .collect();
    let shelf = kiln.place_named("Shelf").expect("the shelf");
    let load = Some(petritype::control::Node::Transition(
        kiln.transition_named("Load").expect("Load"),
    ));
    assert_eq!(
        controls,
        [
            (
                "break_one",
                "Break One",
                Some(petritype::control::Node::Place(shelf)),
                None
            ),
            (
                "glaze_one",
                "Glaze One",
                Some(petritype::control::Node::Place(shelf)),
                None
            ),
            (
                "load_switch",
                "Load On",
                load,
                Some(petritype::control::Action::Switch)
            ),
            (
                "launch_load",
                "Launch Load",
                load,
                Some(petritype::control::Action::Launch)
            ),
            (
                "cancel_load",
                "Cancel Load",
                load,
                Some(petritype::control::Action::Cancel)
            ),
        ]
    );
}
