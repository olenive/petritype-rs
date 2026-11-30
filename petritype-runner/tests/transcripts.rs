//! The protocol transcripts in `tests/protocol/*.json`, run through `Owner`
//! with no process (DESIGN §19.3.8).
//!
//! # The transcript format
//!
//! ```json
//! {
//!   "net": "parcel-fleet",
//!   "params": {"trucks": 2},
//!   "exchanges": [
//!     {"send": {"method": "step", "params": {}},
//!      "expect": [{"method": "fired", "params": {...}}, {"id": "2", "result": {...}}]}
//!   ]
//! }
//! ```
//!
//! - `net` and `params` say which net the transcript is about; the
//!   exchanges load it themselves, so that `load` is tested too.
//! - Each `send` is a request without its `id`: the harness numbers them
//!   `"1"`, `"2"`, ... in order, and a missing `params` is `{}`.
//! - `expect` is every line the request causes, in order: its notifications,
//!   then its response. A body that is launched is run at once and fed back,
//!   and a run that asks for a tick gets one, so the lines of the whole
//!   firing belong to the exchange that caused it.
//! - Masks may stand for any value in any position: `"<label>"`, `"<time>"`
//!   and `"<id>"` match any string, `"<ms>"` and `"<version>"` any number (a
//!   boolean is not a number), `"<any>"` any value at all.
//!   `{"<unordered>": [...]}` (an object with that one key) matches an array
//!   holding the same elements in some order, each matched by a distinct
//!   element; an element `{"<in_order>": [...]}` of it stands for its
//!   elements, which must stand in the array in that order, though not side
//!   by side (since 2026-11-28, for a transition's consuming edges, whose
//!   order PROTOCOL.md §5.1 promises). `"<id:NAME>"` matches any string and
//!   binds it to `NAME` for the rest of the transcript: a later
//!   `"<id:NAME>"` in an `expect` must be that string, and one anywhere in a
//!   `send`'s params is replaced by it whole,
//!   a token id in a step of a path included
//!   (`{"place": "Depot", "token": "<id:bus>", "net": "cabin"}`). A line that
//!   fails to match binds nothing, and neither does an exchange that fails.
//!   (Until protocol version 2 a path was text, masked whole as `"<path>"`,
//!   and a capture was substituted inside a longer string to spell one.)
//!   Numbers compare by value (`0` matches `0.0`); objects must have exactly
//!   the expected keys; arrays the expected length, element by element.
//!   These are PROTOCOL.md §11's rules, and the Python harness's
//!   (`petritype/tests/test_protocol_transcripts.py`): both search for an
//!   `<unordered>` pairing, backtracking. A shared transcript masks a
//!   failure's `error`, in a `failed` and in a log entry, as `"<label>"`,
//!   since each runtime words it its own way (§11, since 2026-11-22); the
//!   string masks match it, so both harnesses compare it with the rules
//!   above and nothing more.
//! - A `launched` immediately followed by its `distributed` is folded into one
//!   `fired {transition, consumed, produced, duration_ms}` (stamped with the
//!   `distributed`'s `marking_version` and `running`) before comparing, so
//!   that a transcript reads the same for a runtime that reports a firing in
//!   one piece. The `marking_version`s still count both pieces. Two more
//!   folds came with nested nets (PROTOCOL.md §12.4): a `nested` wrapping a
//!   `launched` followed at once by a `nested` wrapping its `distributed`,
//!   for the same path and nested id, becomes one `nested` wrapping a
//!   `fired`; and a `launched` and its `distributed` with nothing between
//!   them but the firing's own `nested` and `mutated` lines become those
//!   lines, then the `fired`, where the `distributed` was. The last is what
//!   this runner's inline (mutate-edge) firings need, which it reports as
//!   one `fired` after their `mutated`s where the Python runner reports
//!   `launched` first. Under a connection's filter (PROTOCOL.md §13.4) a
//!   mutation may be told as `hidden`, `added` or `removed`, and those may
//!   stand between the pieces too. The folds are applied to the expected
//!   lines as well as to the actual ones, so a transcript recorded either
//!   way reads the same. This is PROTOCOL.md §11's fold rule as written on
//!   2026-10-12 (decision A1 of that phase), which the Python harness's
//!   `fold()` follows too, and it says outright: "A firing that failed is
//!   not folded: its `launched` stays, and its `failed` follows the lines
//!   between." Since 2026-11-21 the `fired` carries the versions across the
//!   port places either piece changed (§12.7), as `fired` documents.
//! - Type names are the example's: the harness rewrites this test crate's
//!   module path to `parcel_runner::nets::`, as the example binary spells it.
//!
//! Our own transcripts, over the example's demo nets, are in
//! `tests/protocol/`, with verbatim copies of the shared
//! `05_nested_nets.json` over `transit` (recorded again on 2026-10-10, for
//! the net that runs its journey with nothing held back, and again the same
//! day for its doors as two places, `Doors Open` and `Doors Closed`, which
//! replays with no runner change; and again on 2026-10-12, when an `inject`
//! into an inner net came to answer with its `path` and `nested_id` and
//! `transit`'s `destination` became a load parameter, as DESIGN §19.3.13
//! has it) and `06_keys_query_filter.json` over
//! `wildlife` (recorded again on 2026-10-13 for the net's second edition,
//! which replays with no runner change), `07_empty_place_edges.json`
//! over `shop` (2026-10-14, the `drain` and `survey` edge kinds; recorded
//! again on 2026-10-16 for the shop that only surveys) and
//! `08_traffic_light.json` over `traffic-light` (2026-10-16, the drain's own
//! net; recorded again the same day for the light as one place, and again
//! for its two transitions, `Go` and `Change`, each replaying with no runner
//! change; and again for its controls and its colours, with six `press`
//! exchanges at the end, which replays once the runner knew `press`). All
//! four were recorded again on 2026-11-21 for protocol version 2: each pins
//! `protocol_version` 2, and `05_nested_nets.json` spells its paths as lists
//! of steps, and was recorded once more the same day with the `stepping` of
//! `transit`'s places. `10_stepping_rules.json` over `stepping-rules`
//! (2026-11-21, a place of nets under each stepping rule),
//! `09_subnet_places.json` over `levels` (2026-11-21, subnet places and
//! their ports), `11_groups.json` over `groups` (2026-11-21, the groups
//! of a net and of its subnet in their topologies), `12_failures.json` over
//! `workshop` (2026-11-22, failed firings that lose their token and that
//! give it back, from a place and from a port), `13_ports_from_outside.json`
//! over `cellar` (2026-11-22, a subnet's port read, changed and filtered by
//! the net around it), `14_subnet_in_a_token.json` over `harbour`
//! (2026-11-22, a subnet inside a net that a token carries) and
//! `15_odd_names.json` over `odd-names` (2026-11-22, names that hold a
//! slash, a hash, a space and a double quote), `16_keyed_by_input.json`
//! over `couriers` (2026-11-23, keyed edges that choose their token by
//! another input of the firing), `17_read_edges.json` over `roll-call`
//! (2026-11-23, the three read edges over a place of net-carrying tokens),
//! `18_ports_on_a_token.json` over `trays` (2026-11-23, a token's net
//! with ports, reached by edges that name them) and `19_closed_nets.json`
//! over `post-office` (2026-11-23, a closed net and an open one: a body's
//! write and an `inject` at a port landing, an `inject` at another place
//! of the closed net answered `closed_net` and landing in the open one,
//! and a body's write there failing its firing), `20_edge_order.json`
//! over `ballroom` (2026-11-28, the order of each transition's consuming
//! edges, and the tokens its firings name in it) and
//! `21_edge_order_running.json` over `ballroom` (2026-11-29, the same order
//! in a running net) are verbatim copies too.
//! All the shared ones but `10`, `11` and `14` were copied again on
//! 2026-11-28, as the Python repository recorded them for every net being
//! closed unless it declares itself open; `05` and `09` hold here only once
//! a closed net shields the nets inside it, which this runner does not do
//! yet. Our own `01` and `04` were edited by hand the same day for the
//! ports of `parcel-fleet` and `parcel-intake`, there being no recorder
//! here.
//! The shared set of §11, over the conformance nets `parcel-distribution`,
//! `transit`, `wildlife`, `shop`, `traffic-light`, `stepping-rules`,
//! `levels`, `groups`, `workshop`, `cellar`, `harbour`, `odd-names`,
//! `couriers`, `roll-call`, `trays`, `post-office` and `ballroom`,
//! lives in the Python repository and is replayed here from a sibling
//! checkout by `the_shared_transcripts_hold`.
//! A transcript over a conformance net is replayed against a runner carrying
//! that net alone (§11), whichever directory it is in, so that it may pin
//! `describe` in full; any other against everything the example carries.
//! `the_shared_transcripts_hold_over_real_pipes` replays the shared ones in
//! `tests/protocol/` over real pipes too, against the example binary started
//! with `--net`, which carries the transcript's net alone, with the same
//! rules: a host replaying the shared set against this binary gets the same
//! answers.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use petritype_runner::protocol::Request;
use petritype_runner::{Input, Outgoing, Owner};
use serde_json::{Map, Value, json};

#[path = "../examples/parcel_runner/nets.rs"]
#[allow(dead_code)]
mod nets;

mod common;

/// Every line one input causes, firings fed back and ticks given.
fn run(owner: &mut Owner, input: Input) -> Vec<Value> {
    let now = UNIX_EPOCH + Duration::from_millis(1_791_020_102_413);
    let mut lines = Vec::new();
    let mut pending = vec![input];
    while let Some(input) = pending.pop() {
        for outgoing in owner.handle(input, now) {
            match outgoing {
                Outgoing::Line(line) => {
                    lines.push(serde_json::from_str(&line).expect("every line is JSON"));
                }
                Outgoing::Launch(firing) => pending.push(Input::Completed(firing.run())),
                Outgoing::Exit => {}
            }
        }
        if pending.is_empty() && owner.wants_tick() {
            pending.push(Input::Tick);
        }
    }
    lines
}

/// The `fired` that a `launched` (its params `l`) and its `distributed` (`d`)
/// tell in two pieces.
///
/// The versions across the port places either piece changed (PROTOCOL.md
/// §11, §12.7) come from both: `subnet_marking_versions` holds the subnet
/// places either names, the `distributed`'s value for one both name, and
/// `outer_marking_version` is the `distributed`'s when it has one, else the
/// `launched`'s; each is on the `fired` when a piece has it.
fn fired(l: &Value, d: &Value) -> Value {
    let mut params = json!({
        "transition": d["transition"],
        "consumed": l["consumed"],
        "produced": d["produced"],
        "duration_ms": d["duration_ms"],
        "marking_version": d["marking_version"],
        "running": d["running"],
    });
    let mut subnets = Map::new();
    for piece in [l, d] {
        if let Some(versions) = piece["subnet_marking_versions"].as_object() {
            subnets.extend(versions.clone());
        }
    }
    if !subnets.is_empty() {
        params["subnet_marking_versions"] = Value::Object(subnets);
    }
    if let Some(outer) = [d, l]
        .into_iter()
        .find_map(|piece| piece.get("outer_marking_version"))
    {
        params["outer_marking_version"] = outer.clone();
    }
    json!({"method": "fired", "params": params})
}

/// The lines a firing's own body causes, which may stand between its
/// `launched` and its `distributed`: what it did inside the tokens it holds
/// (`nested`), and its mutations, which a connection's filter may tell as
/// `hidden`, or as an `added` or a `removed` when they carry a token across
/// the filter's boundary.
const BETWEEN_PIECES: [&str; 5] = ["nested", "mutated", "hidden", "added", "removed"];

/// A firing told in two pieces as one `fired`; see the module's
/// documentation for the three shapes it folds.
fn fold(lines: Vec<Value>) -> Vec<Value> {
    let mut folded: Vec<Value> = Vec::with_capacity(lines.len());
    for line in lines {
        if line["method"] == "distributed" {
            // The firing's own inner effects and mutations may stand between
            // its two pieces (PROTOCOL.md §12.4), and under a connection's
            // filter a mutation is told as `hidden`, `added` or `removed`
            // (§13.4); nothing else may.
            let between = folded
                .iter()
                .rev()
                .take_while(|l| BETWEEN_PIECES.contains(&l["method"].as_str().unwrap_or("")))
                .count();
            let at = folded.len() - between;
            if at > 0
                && folded[at - 1]["method"] == "launched"
                && folded[at - 1]["params"]["transition"] == line["params"]["transition"]
            {
                let launched = folded.remove(at - 1);
                folded.push(fired(&launched["params"], &line["params"]));
                continue;
            }
        }
        if line["method"] == "nested"
            && line["params"]["event"]["method"] == "distributed"
            && let Some(previous) = folded.last()
            && previous["method"] == "nested"
            && previous["params"]["path"] == line["params"]["path"]
            && previous["params"]["nested_id"] == line["params"]["nested_id"]
            && previous["params"]["event"]["method"] == "launched"
            && previous["params"]["event"]["params"]["transition"]
                == line["params"]["event"]["params"]["transition"]
        {
            let launched = folded.pop().unwrap();
            let mut wrapper = line.clone();
            wrapper["params"]["event"] = fired(
                &launched["params"]["event"]["params"],
                &line["params"]["event"]["params"],
            );
            folded.push(wrapper);
            continue;
        }
        folded.push(line);
    }
    folded
}

/// This crate's spelling of the example's types, rewritten to the
/// example binary's.
fn normalise(value: Value) -> Value {
    match value {
        Value::String(s) => {
            Value::String(s.replace("transcripts::nets::", "parcel_runner::nets::"))
        }
        Value::Array(items) => Value::Array(items.into_iter().map(normalise).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, normalise(v)))
                .collect::<Map<_, _>>(),
        ),
        other => other,
    }
}

/// What `<id:NAME>` masks have bound so far in one transcript.
type Bindings = BTreeMap<String, String>;

const STRING_MASKS: [&str; 3] = ["<label>", "<time>", "<id>"];
const NUMBER_MASKS: [&str; 2] = ["<ms>", "<version>"];
const ANY: &str = "<any>";
const UNORDERED: &str = "<unordered>";
const IN_ORDER: &str = "<in_order>";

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
        Value::Object(e) if e.len() == 1 && e.contains_key(UNORDERED) => {
            match_unordered(&e[UNORDERED], actual, bindings)
        }
        Value::Object(e) => actual.as_object().is_some_and(|a| {
            a.len() == e.len()
                && e.iter()
                    .all(|(key, e)| a.get(key).is_some_and(|a| match_value(e, a, bindings)))
        }),
        other => other == actual,
    }
}

/// `{"<unordered>": [...]}`: an array holding the same elements in any
/// order, each expected element matched by a distinct actual one, and the
/// elements of an `{"<in_order>": [...]}` group each by one further on than
/// the one before it.
///
/// It searches for such a pairing, backtracking, rather than giving each
/// expected element the first unused actual one it matches: with masks the
/// first fit can take an element a later expectation needed (`["<id>", "a"]`
/// against `["a", "b"]`), and PROTOCOL.md §11 asks only that the elements be
/// the same in some order. The Python harness backtracks in the same way.
fn match_unordered(expected: &Value, actual: &Value, bindings: &mut Bindings) -> bool {
    let (Some(expected), Some(actual)) = (expected.as_array(), actual.as_array()) else {
        return false;
    };
    // Each expected element, and whether it follows the one before it in a
    // group.
    let atoms: Vec<(&Value, bool)> = expected
        .iter()
        .flat_map(|element| {
            let group = element
                .as_object()
                .filter(|e| e.len() == 1)
                .and_then(|e| e.get(IN_ORDER))
                .and_then(Value::as_array);
            match group {
                Some(items) => items
                    .iter()
                    .enumerate()
                    .map(|(n, item)| (item, n > 0))
                    .collect(),
                None => vec![(element, false)],
            }
        })
        .collect();
    let mut used = vec![false; actual.len()];
    atoms.len() == actual.len() && pair_up(&atoms, actual, &mut used, 0, bindings)
}

/// Pairs `atoms` with unused elements of `actual`, an atom that follows the
/// one before it only with an element after `previous`, where that one went.
fn pair_up(
    atoms: &[(&Value, bool)],
    actual: &[Value],
    used: &mut [bool],
    previous: usize,
    bindings: &mut Bindings,
) -> bool {
    let Some((&(first, follows), rest)) = atoms.split_first() else {
        return true;
    };
    for index in 0..actual.len() {
        if used[index] || (follows && index < previous) {
            continue;
        }
        let mut trial = bindings.clone();
        if !match_value(first, &actual[index], &mut trial) {
            continue;
        }
        used[index] = true;
        if pair_up(rest, actual, used, index, &mut trial) {
            *bindings = trial;
            return true;
        }
        used[index] = false;
    }
    false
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
        "parcel-distribution" => nets::conformance_registry(),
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
        _ => return None,
    })
}

/// What a transcript over `net` is replayed against: a conformance net
/// alone ([`conformance_registry`]), and everything the example carries for
/// any other net.
fn registry_for(net: &str) -> Vec<petritype_runner::NetEntry> {
    conformance_registry(net).unwrap_or_else(nets::registry)
}

/// One transcript file, read and checked to load its own net.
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
        Ok(Transcript {
            file,
            net,
            exchanges,
        })
    }
}

/// Replays one transcript through a fresh `Owner` over the registry its net
/// calls for ([`registry_for`]) and returns every mismatch ([`compare`]).
fn replay(path: &Path) -> Vec<Mismatch> {
    let transcript = match Transcript::read(path) {
        Ok(transcript) => transcript,
        Err(mismatch) => return vec![mismatch],
    };
    let mut owner = Owner::new(
        registry_for(&transcript.net),
        Arc::new(Mutex::new(None)),
        Duration::from_secs(30),
    );
    compare(&transcript, |request, _| {
        run(&mut owner, Input::Request(request))
    })
}

/// Sends each exchange's request through `deliver`, which returns every
/// line it causes and is told how many lines the exchange expects once folded,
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
        let expected = fold(exchange["expect"].as_array().expect("expect").clone());
        let actual: Vec<Value> = fold(deliver(request, expected.len()))
            .into_iter()
            .map(normalise)
            .collect();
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

/// The shared transcripts of PROTOCOL.md §11, over the conformance nets
/// `parcel-distribution`, `transit`, `wildlife`, `shop`, `traffic-light`,
/// `stepping-rules`, `levels`, `groups`, `workshop`, `cellar`, `harbour`,
/// `odd-names`, `couriers`, `roll-call`, `trays` and `post-office`, replayed
/// exactly as ours are, each against a registry
/// carrying its own net alone, which §11 makes the rule so that a shared
/// transcript may pin `describe` in full. A shared transcript over a net
/// this runner does not carry fails at its `load`.
///
/// They live in the Python repository (§11 makes it the home of the shared
/// set), not here, so this test reads them from a sibling checkout, or from
/// `PETRITYPE_PROTOCOL_TRANSCRIPTS`. Where neither is there (a crates.io
/// build, a CI job with one repository) it says so and passes: the shared set
/// is the Python repository's to carry, and our own transcripts above still
/// run.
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
    /// once folded or the last is a `launched` whose other piece is still
    /// to come, whatever follows within a short wait, as the firings of a
    /// running net follow the answer to `start`.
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
            if answered && !half_told && fold(lines.clone()).len() >= expected {
                break;
            }
            let wait = Duration::from_secs(if answered { 2 } else { 20 });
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

/// The shared transcripts in `tests/protocol/`, those over a conformance
/// net, replayed over real pipes against the example binary started with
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
        if conformance_registry(&transcript.net).is_none() {
            continue;
        }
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
            &json!({"error": "<label>", "restored": false}),
            &json!({"error": "Cracked bowl broke", "restored": false}),
            b
        ) && !matches(
            &json!({"error": "<label>"}),
            &json!({"error": {"code": "unknown_place", "message": "x"}}),
            b
        ),
        "a failure's error text is masked as a string; an error object is no string"
    );
    assert!(matches(
        &json!({"<unordered>": [1, 2, 2]}),
        &json!([2, 1, 2]),
        b
    ));
    assert!(!matches(
        &json!({"<unordered>": [1, 2, 2]}),
        &json!([2, 1, 1]),
        b
    ));
    assert!(!matches(&json!({"<unordered>": [1]}), &json!([1, 1]), b));
    assert!(
        matches(
            &json!({"<unordered>": ["<id>", "a"]}),
            &json!(["a", "b"]),
            b
        ),
        "a mask does not take what a later element needs"
    );
    assert!(
        matches(
            &json!({"<unordered>": [["<id:p>", 1], ["<id:p>", 2], ["<id>", 1]]}),
            &json!([["q", 1], ["r", 1], ["r", 2]]),
            b
        ) && b.get("p").map(String::as_str) == Some("r"),
        "a capture binds through the pairing that matched"
    );
    assert!(
        !matches(&json!({"<unordered>": [1], "x": 2}), &json!([1]), b),
        "only a lone <unordered> key is the mask"
    );
    assert!(
        matches(
            &json!({"<unordered>": [{"<in_order>": [1, 2]}, 3]}),
            &json!([1, 3, 2]),
            b
        ),
        "in order, not side by side"
    );
    assert!(!matches(
        &json!({"<unordered>": [{"<in_order>": [1, 2]}, 3]}),
        &json!([2, 3, 1]),
        b
    ));
    assert!(
        matches(
            &json!({"<unordered>": [{"<in_order>": ["<any>", 1]}, 2]}),
            &json!([2, 1, 1]),
            b
        ),
        "a mask takes what lets the rest follow"
    );
    assert!(!matches(
        &json!({"<unordered>": [{"<in_order>": [1, 1]}]}),
        &json!([1]),
        b
    ));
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

#[test]
fn the_fold() {
    let folded = fold(vec![
        json!({"method": "launched", "params": {"transition": "T", "consumed": [["A", "1"]], "marking_version": 1, "running": false}}),
        json!({"method": "distributed", "params": {"transition": "T", "produced": [], "duration_ms": 2.0, "marking_version": 2, "running": false}}),
        json!({"method": "launched", "params": {"transition": "T", "consumed": [], "marking_version": 3, "running": false}}),
    ]);
    assert_eq!(folded.len(), 2);
    assert_eq!(
        folded[0],
        json!({"method": "fired", "params": {"transition": "T", "consumed": [["A", "1"]],
               "produced": [], "duration_ms": 2.0, "marking_version": 2, "running": false}})
    );
    assert_eq!(folded[1]["method"], "launched", "no distributed follows it");

    // A firing that failed is not folded (PROTOCOL.md §11): its `launched`
    // stays, and its `failed` follows the lines between.
    let folded = fold(vec![
        json!({"method": "launched", "params": {"transition": "T", "consumed": [["A", "1"]], "marking_version": 1, "running": false}}),
        json!({"method": "mutated", "params": {"place": "B", "id": "2", "label": "x", "marking_version": 2, "running": false}}),
        json!({"method": "failed", "params": {"transition": "T", "error": "no", "restored": false, "consumed": [["A", "1"]], "marking_version": 3, "running": false}}),
    ]);
    let methods: Vec<&Value> = folded.iter().map(|line| &line["method"]).collect();
    assert_eq!(methods, ["launched", "mutated", "failed"]);
}

#[test]
fn the_nested_folds() {
    let wrap = |event: Value, nested_id: &str| {
        json!({"method": "nested", "params": {"path": [{"place": "P", "token": "1", "net": "n"}],
               "nested_id": nested_id, "event": event, "marking_version": 5, "running": false}})
    };
    let launched = json!({"method": "launched", "params": {"transition": "Sit",
                          "consumed": [["Door", "1"]], "marking_version": 1, "running": false}});
    let distributed = json!({"method": "distributed", "params": {"transition": "Sit",
                             "produced": [["Seats", "2", "x"]], "duration_ms": 0.0,
                             "marking_version": 2, "running": false}});
    let folded = fold(vec![
        wrap(launched.clone(), "3"),
        wrap(distributed.clone(), "3"),
    ]);
    assert_eq!(
        folded,
        [wrap(
            json!({"method": "fired", "params": {"transition": "Sit",
                   "consumed": [["Door", "1"]], "produced": [["Seats", "2", "x"]],
                   "duration_ms": 0.0, "marking_version": 2, "running": false}}),
            "3"
        )]
    );
    assert_eq!(
        fold(vec![wrap(launched, "3"), wrap(distributed, "4")]).len(),
        2,
        "another inner net's distributed"
    );

    // A firing whose body reached inside a token and mutated it: its own
    // `nested` and `mutated` lines between its pieces stay, before `fired`.
    let between = json!({"method": "mutated", "params": {"place": "Depot", "id": "0",
                         "marking_version": 3, "running": false}});
    let inside = wrap(json!({"method": "added", "params": {}}), "3");
    let folded = fold(vec![
        json!({"method": "launched", "params": {"transition": "Board",
               "consumed": [["Platform", "4"]], "marking_version": 2, "running": false}}),
        inside.clone(),
        between.clone(),
        json!({"method": "distributed", "params": {"transition": "Board", "produced": [],
               "duration_ms": 1.0, "marking_version": 4, "running": false}}),
        json!({"method": "fireable", "params": {}}),
    ]);
    assert_eq!(
        folded,
        [
            inside,
            between,
            json!({"method": "fired", "params": {"transition": "Board",
                   "consumed": [["Platform", "4"]], "produced": [], "duration_ms": 1.0,
                   "marking_version": 4, "running": false}}),
            json!({"method": "fireable", "params": {}}),
        ]
    );
    let interrupted = vec![
        json!({"method": "launched", "params": {"transition": "T"}}),
        json!({"method": "toggled", "params": {}}),
        json!({"method": "distributed", "params": {"transition": "T"}}),
    ];
    assert_eq!(
        fold(interrupted.clone()),
        interrupted,
        "only the firing's own lines may stand between its pieces"
    );
}

#[test]
fn the_fold_carries_the_versions_across_a_port_from_both_pieces() {
    // PROTOCOL.md §11, §12.7: `subnet_marking_versions` holds the subnet
    // places either piece names, the `distributed`'s value for one both
    // name; `outer_marking_version` is the `distributed`'s, else the
    // `launched`'s.
    let folded = fold(vec![
        json!({"method": "launched", "params": {"transition": "Climb", "consumed": [],
               "subnet_marking_versions": {"Level 1": 4, "Level 2": 2},
               "outer_marking_version": 7, "marking_version": 1, "running": false}}),
        json!({"method": "distributed", "params": {"transition": "Climb", "produced": [],
               "duration_ms": 0.0, "subnet_marking_versions": {"Level 2": 3},
               "marking_version": 2, "running": false}}),
    ]);
    assert_eq!(
        folded,
        [
            json!({"method": "fired", "params": {"transition": "Climb", "consumed": [],
                "produced": [], "duration_ms": 0.0,
                "subnet_marking_versions": {"Level 1": 4, "Level 2": 3},
                "outer_marking_version": 7, "marking_version": 2, "running": false}})
        ]
    );
    let plain = fold(vec![
        json!({"method": "launched", "params": {"transition": "T", "consumed": [],
               "marking_version": 1, "running": false}}),
        json!({"method": "distributed", "params": {"transition": "T", "produced": [],
               "duration_ms": 0.0, "marking_version": 2, "running": false}}),
    ]);
    let params = plain[0]["params"].as_object().unwrap();
    assert!(
        !params.contains_key("subnet_marking_versions")
            && !params.contains_key("outer_marking_version"),
        "on the fired only when a piece has them"
    );
}

#[test]
fn the_fold_lets_a_projected_mutation_stand_between_the_pieces() {
    // Under a connection's filter (PROTOCOL.md §13.4) a firing's mutation is
    // told as `hidden`, or as `added` or `removed` when it carries a token
    // across the filter: the firing's own lines all the same, as
    // `06_keys_query_filter.json`'s `Decline Forest` has it.
    for between in [
        json!({"method": "hidden", "params": {"kind": "mutated", "place": "Savanna"}}),
        json!({"method": "removed", "params": {"place": "Savanna", "id": "4"}}),
        json!({"method": "added", "params": {"place": "Savanna", "id": "4"}}),
    ] {
        let folded = fold(vec![
            json!({"method": "launched", "params": {"transition": "Spread", "consumed": [],
                   "marking_version": 5, "running": false}}),
            between.clone(),
            json!({"method": "distributed", "params": {"transition": "Spread", "produced": [],
                   "duration_ms": 0.0, "marking_version": 7, "running": false}}),
        ]);
        assert_eq!(
            folded,
            [
                between,
                json!({"method": "fired", "params": {"transition": "Spread", "consumed": [],
                       "produced": [], "duration_ms": 0.0, "marking_version": 7,
                       "running": false}}),
            ]
        );
    }
}
