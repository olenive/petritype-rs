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
//!   launched is in flight. A body's return is told by the owner's wake and
//!   fed back, or, once the earliest limit is up, a tick lets the owner fail
//!   the firing, and a run that asks for a tick gets one, so the lines of
//!   the whole firing belong to the exchange that caused it. An abandoned
//!   function's return comes after what the request that ended its firing
//!   caused: an exchange whose lines are fewer than it expects awaits it
//!   (PROTOCOL.md §11).
//! - Masks may stand for any value in any position: `"<label>"`, `"<time>"`
//!   and `"<id>"` match any string, `"<ms>"` and `"<version>"` any number (a
//!   boolean is not a number), `"<any>"` any value at all. `"<id:NAME>"`
//!   matches any string and binds it to `NAME` for the rest of the
//!   transcript: a later `"<id:NAME>"` in an `expect` must be that string,
//!   and one anywhere in a `send`'s params is replaced by it whole, a token
//!   id in a step of a path included
//!   (`{"place": "Depot", "token": "<id:bus>", "net": "cabin"}`). A line that
//!   fails to match binds nothing, and neither does an exchange that fails.
//!   (Until protocol version 2 a path was text, masked whole as `"<path>"`,
//!   and a capture was substituted inside a longer string to spell one.)
//!   Numbers compare by value (`0` matches `0.0`); objects must have exactly
//!   the expected keys; arrays the expected length, element by element, a
//!   topology's `arcs` among them, which stand in the order PROTOCOL.md §5.1
//!   states. These are PROTOCOL.md §11's rules, and the Python harness's
//!   (`petritype/tests/test_protocol_transcripts.py`). A shared transcript
//!   masks a failure's `error`, in a `failed` and in a log entry, as
//!   `"<label>"`, since each runtime words it its own way (§11, since
//!   2026-11-22); the string masks match it, so both harnesses compare it
//!   with the rules above and nothing more.
//!   Every firing is compared as it is told, `launched` and then `landed`
//!   or `failed`, each line on its own: nothing is folded (since
//!   2026-12-06; until then a `launched` and its `landed` were folded into
//!   one `fired`). A firing's id is a number compared as it is, never
//!   masked, since both runtimes count a net's firings from 1.
//!
//! `tests/protocol/` holds verbatim copies of the shared transcripts of
//! PROTOCOL.md §11, which the Python repository records over the
//! conformance nets `parcel-distribution`, `transit`, `wildlife`, `shop`,
//! `traffic-light`, `stepping-rules`, `levels`, `groups`, `workshop`,
//! `cellar`, `harbour`, `odd-names`, `couriers`, `roll-call`, `trays`,
//! `post-office`, `ballroom`, `kitchen`, `depot` and `crew`; they are copied
//! again whenever Python records them. Until 2026-12-05 four of this
//! runner's own, over its nets `parcel-fleet` and `parcel-intake`, stood in
//! place of the shared `01` to `04`; what they checked is in the shared set
//! and the runner's tests. `the_shared_transcripts_hold` replays the Python
//! repository's own set from a sibling checkout too.
//! Each transcript is replayed against a runner carrying its net alone
//! (§11), so that it may pin `describe` in full; one over any other net is a
//! mismatch. `the_shared_transcripts_hold_over_real_pipes` replays them over
//! real pipes too, against the example binary started with `--net`, with
//! the same rules: a host replaying the shared set against this binary gets
//! the same answers.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use petritype_runner::protocol::Request;
use petritype_runner::{Input, Outgoing, Owner};
use serde_json::{Value, json};

#[path = "../examples/parcel_runner/nets.rs"]
#[allow(dead_code)]
mod nets;

mod common;

/// An owner replayed against with no process, and the channel the returns
/// of its bodies are told on.
struct Replayer {
    owner: Owner,
    returns: Receiver<()>,
}

/// How long past the earliest real-time limit the owner is ticked to fail
/// a firing out of time: so that a body returning at the edge of its time
/// comes home, for the core to judge, rather than racing the tick.
const GRACE: Duration = Duration::from_millis(20);

/// How long a replay waits for an abandoned function to return.
const RETURN_WAIT: Duration = Duration::from_secs(10);

impl Replayer {
    fn new(mut owner: Owner) -> Replayer {
        let (tell, returns) = mpsc::channel();
        owner.wake_on_return(move || {
            let _ = tell.send(());
        });
        Replayer { owner, returns }
    }

    /// Every line one input causes, and those of what follows while a
    /// firing of the loaded net is in flight: each body's return as it is
    /// told, the earliest limit when its time comes first, and the ticks a
    /// running net asks for.
    fn run(&mut self, input: Input) -> Vec<Value> {
        let now = UNIX_EPOCH + Duration::from_millis(1_791_020_102_413);
        let mut lines = Vec::new();
        let mut next = Some(input);
        while let Some(input) = next.take() {
            for outgoing in self.owner.handle(input, now) {
                if let Outgoing::Line(line) = outgoing {
                    lines.push(serde_json::from_str(&line).expect("every line is JSON"));
                }
            }
            if self.owner.wants_tick() {
                next = Some(Input::Tick);
            } else if let Some(left) = self.owner.wake_in() {
                next = Some(match self.returns.recv_timeout(left + GRACE) {
                    Ok(()) => Input::Returned,
                    Err(_) => Input::Tick,
                });
            }
        }
        lines
    }

    /// The lines of one request, and, while they are fewer than `expected`
    /// and a function the engine abandoned still runs, those of its return
    /// (PROTOCOL.md §11).
    fn exchange(&mut self, request: Request, expected: usize) -> Vec<Value> {
        let mut lines = self.run(Input::Request(request));
        while lines.len() < expected && self.owner.bodies_running() {
            match self.returns.recv_timeout(RETURN_WAIT) {
                Ok(()) => lines.extend(self.run(Input::Returned)),
                Err(_) => break,
            }
        }
        lines
    }
}

/// What `<id:NAME>` masks have bound so far in one transcript.
type Bindings = BTreeMap<String, String>;

const STRING_MASKS: [&str; 3] = ["<label>", "<time>", "<id>"];
const NUMBER_MASKS: [&str; 2] = ["<ms>", "<version>"];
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
/// is (PROTOCOL.md §11).
fn substitute(value: &Value, bindings: &Bindings, where_: &str) -> Value {
    match value {
        Value::String(mask) if capture_name(mask).is_some() => {
            let name = capture_name(mask).unwrap();
            let bound = bindings
                .get(name)
                .unwrap_or_else(|| panic!("{where_}: {mask} is sent before any line bound it"));
            Value::String(bound.clone())
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| substitute(item, bindings, where_))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), substitute(v, bindings, where_)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// One way a replay went wrong, with the file and exchange in the message.
struct Mismatch {
    message: String,
}

/// The registry that carries a conformance net of PROTOCOL.md §11 alone, so
/// that its transcripts may pin `describe` in full, or `None` for any other
/// net.
fn conformance_registry(net: &str) -> Option<Vec<petritype_runner::NetEntry>> {
    Some(match net {
        "parcel-distribution" => nets::parcel_distribution_registry(),
        "transit" => nets::transit_registry(),
        "wildlife" => nets::wildlife_registry(),
        "shop" => nets::shop_registry(),
        "traffic-light" => nets::traffic_light_registry(),
        "stepping-rules" => nets::stepping_rules_registry(),
        "levels" => nets::levels_registry(),
        "groups" => nets::groups_registry(),
        "workshop" => nets::workshop_registry(),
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
        if conformance_registry(&net).is_none() {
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
    let transcript = match Transcript::read(path) {
        Ok(transcript) => transcript,
        Err(mismatch) => return vec![mismatch],
    };
    let mut replayer = Replayer::new(Owner::new(
        conformance_registry(&transcript.net).expect("checked when read"),
        Default::default(),
        Duration::from_secs(30),
    ));
    compare(&transcript, |request, expected| {
        replayer.exchange(request, expected)
    })
}

/// Sends each exchange's request through `deliver`, which returns every
/// line it causes and is told how many lines the exchange expects,
/// and returns every mismatch: the first line that differs in each
/// exchange, or the line count. An exchange that goes wrong binds nothing,
/// and the replay goes on to the next, so that one difference does not
/// hide the rest.
fn compare(
    transcript: &Transcript,
    mut deliver: impl FnMut(Request, usize) -> Vec<Value>,
) -> Vec<Mismatch> {
    let file = &transcript.file;
    let mut bindings = Bindings::new();
    let mut mismatches = Vec::new();
    for (index, exchange) in transcript.exchanges.iter().enumerate() {
        let send = &exchange["send"];
        let method = send["method"].as_str().expect("a method").to_owned();
        let where_ = format!("{file}, exchange {index} ({method})");
        let params = send.get("params").cloned().unwrap_or_else(|| json!({}));
        let request = Request {
            id: (index + 1).to_string(),
            method,
            params: substitute(&params, &bindings, &where_),
        };
        let expected = exchange["expect"].as_array().expect("expect").clone();
        let actual = deliver(request, expected.len());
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
        } else if expected.len() != actual.len() {
            Some(format!(
                "{where_}: expected {} lines, got {}:\n  {}",
                expected.len(),
                actual.len(),
                actual
                    .iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>()
                    .join("\n  ")
            ))
        } else {
            None
        };
        match message {
            Some(message) => mismatches.push(Mismatch { message }),
            None => bindings = trial,
        }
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
    lines: Receiver<String>,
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
            lines,
        }
    }

    /// Sends `request` and gathers the lines it causes: every line up to its
    /// response, and after it, while fewer than `expected` lines have come
    /// or the last is a `launched` whose landing is still to come, what
    /// follows, as the landings of bodies follow a `fire` answered at launch
    /// and the firings of a running net the answer to `start`. Each line is
    /// waited for as long as a loaded machine may need, so that only a line
    /// that never comes ends the wait.
    fn exchange(&mut self, request: Request, expected: usize) -> Vec<Value> {
        let line = json!({"id": request.id, "method": request.method, "params": request.params});
        let stdin = self.stdin.as_mut().expect("stdin is open");
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        let mut lines: Vec<Value> = Vec::new();
        let mut answered = false;
        loop {
            let half_told = lines.last().is_some_and(|line: &Value| {
                line["method"] == "launched"
                    || (line["method"] == "nested"
                        && line["params"]["event"]["method"] == "launched")
            });
            if answered && !half_told && lines.len() >= expected {
                break;
            }
            let wait = Duration::from_secs(30);
            let Ok(text) = self.lines.recv_timeout(wait) else {
                break;
            };
            let value: Value = serde_json::from_str(&text)
                .unwrap_or_else(|e| panic!("stdout carried a non-JSON line {text:?}: {e}"));
            if value["method"] == "heartbeat" {
                continue;
            }
            answered |= value.get("method").is_none() && value["id"] == request.id.as_str();
            lines.push(value);
        }
        lines
    }

    /// Closes stdin, which ends the process, and waits for it to exit.
    fn finish(mut self) {
        drop(self.stdin.take());
        let status = self.child.wait().unwrap();
        assert!(status.success(), "exit {status:?}");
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
                pipes.exchange(request, expected)
            })
            .into_iter()
            .map(|m| m.message),
        );
        pipes.finish();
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
        !matches(&json!({"a": "<version>"}), &json!({"a": true}), b),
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
        substitute(&json!({"id": "<id:x>", "n": ["<id:x>"]}), b, "here"),
        json!({"id": "7", "n": ["7"]})
    );
    assert_eq!(
        substitute(&json!("<id:>"), b, "here"),
        json!("<id:>"),
        "an empty name is no capture"
    );
    assert_eq!(
        substitute(
            &json!({"path": [{"place": "Depot", "token": "<id:x>", "net": "cabin"}]}),
            b,
            "here"
        ),
        json!({"path": [{"place": "Depot", "token": "7", "net": "cabin"}]}),
        "a token id in a step of a path"
    );
    assert_eq!(
        substitute(&json!("#<id:x>/cabin"), b, "here"),
        json!("#<id:x>/cabin"),
        "a capture is substituted whole, never inside a longer string"
    );
}
