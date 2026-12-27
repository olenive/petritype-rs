//! The example binary as a real process: requests over a pipe, responses in
//! order, a heartbeat, and a transition function's `println!` on stderr
//! rather than in the protocol stream.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

mod common;

use common::example_binary as binary;

struct Session {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    seen: Vec<Value>,
    /// Everything the process writes to stderr, read as it comes so that a
    /// transition function that prints much never fills the pipe and stalls
    /// the process.
    stderr: Option<thread::JoinHandle<String>>,
}

impl Session {
    fn spawn() -> Session {
        Session::spawn_with(&[])
    }

    /// The binary started with `args`.
    fn spawn_with(args: &[&str]) -> Session {
        Session::start(binary(), args, "100")
    }

    /// The `slow_functions` example, its heartbeat every [`HEARTBEAT_MS`].
    fn slow() -> Session {
        Session::start(common::example_named("slow_functions"), &[], HEARTBEAT_MS)
    }

    /// The binary with `PETRITYPE_RUNNER_MAX_LINE_BYTES` set to `bytes`.
    fn capped(bytes: &str) -> Session {
        Session::start_with(
            binary(),
            &[],
            "100",
            &[("PETRITYPE_RUNNER_MAX_LINE_BYTES", bytes)],
        )
    }

    /// `program` started with `args`, its heartbeat every `heartbeat_ms`.
    fn start(program: std::path::PathBuf, args: &[&str], heartbeat_ms: &str) -> Session {
        Session::start_with(program, args, heartbeat_ms, &[])
    }

    /// [`start`](Session::start), with `env` set besides.
    fn start_with(
        program: std::path::PathBuf,
        args: &[&str],
        heartbeat_ms: &str,
        env: &[(&str, &str)],
    ) -> Session {
        let mut child = Command::new(program)
            .args(args)
            .env("PETRITYPE_RUNNER_HEARTBEAT_MS", heartbeat_ms)
            .env_remove("PETRITYPE_RUNNER_MAX_LINE_BYTES")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the example starts");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut err = child.stderr.take().unwrap();
        let stderr = thread::spawn(move || {
            let mut text = String::new();
            err.read_to_string(&mut text).unwrap();
            text
        });
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if tx.send(line.expect("stdout is UTF-8")).is_err() {
                    return;
                }
            }
        });
        Session {
            child,
            stdin,
            lines,
            seen: Vec::new(),
            stderr: Some(stderr),
        }
    }

    /// Sends a request and reads lines until its response; returns the
    /// response.
    fn call(&mut self, id: &str, method: &str, params: Value) -> Value {
        self.send(id, method, params);
        self.response(id)
    }

    /// Sends a request and reads nothing.
    fn send(&mut self, id: &str, method: &str, params: Value) {
        let request = json!({"id": id, "method": method, "params": params});
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// The next line, kept in `seen`.
    fn next_line(&mut self) -> Value {
        let line = self
            .lines
            .recv_timeout(PATIENCE)
            .expect("a line within the test's patience");
        let value: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("stdout carried a non-JSON line {line:?}: {e}"));
        self.seen.push(value.clone());
        value
    }

    /// Reads lines until the response to `id`, and returns it.
    fn response(&mut self, id: &str) -> Value {
        let value = self.line_where("response", |value| value.get("method").is_none());
        assert_eq!(value["id"], id, "responses arrive in order");
        value
    }

    /// Reads lines until a heartbeat that `wanted` picks, and returns its
    /// params.
    fn heartbeat_where(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        self.line_where("heartbeat the test looks for", |value| {
            value["method"] == "heartbeat" && wanted(&value["params"])
        })["params"]
            .clone()
    }

    /// Reads lines until the notification `method`.
    fn until(&mut self, method: &str) {
        self.line_where(method, |value| value["method"] == method);
    }

    /// Reads lines until one that `wanted` picks, `what` it is, and returns
    /// it.
    ///
    /// # Panics
    ///
    /// When only heartbeats have come for [`PATIENCE`], the heartbeat
    /// keeping lines coming so that the wait for each one alone would never
    /// give up; or when it has not come after [`RUN_PATIENCE`] in all, other
    /// lines still coming.
    fn line_where(&mut self, what: &str, wanted: impl Fn(&Value) -> bool) -> Value {
        let started = Instant::now();
        let mut stalls_at = started + PATIENCE;
        loop {
            let value = self.next_line();
            if wanted(&value) {
                return value;
            }
            let now = Instant::now();
            if value["method"] != "heartbeat" {
                stalls_at = now + PATIENCE;
            }
            assert!(
                now < stalls_at && now < started + RUN_PATIENCE,
                "no {what} within the test's patience, the last line {value}"
            );
        }
    }
}

/// How long a test waits for a line, or for a line other than a heartbeat
/// while it looks for one, or for the process to close its output, before
/// it gives up: far longer than any of them takes.
const PATIENCE: Duration = Duration::from_secs(20);

/// How long a test waits in all for the line it looks for while other lines
/// keep coming: far longer than a run of thousands of firings takes on a
/// loaded machine, and short enough that a run which never ends fails.
const RUN_PATIENCE: Duration = Duration::from_secs(300);

/// The lines the process writes until it closes its output, which it does
/// as it exits.
///
/// # Panics
///
/// When the output is still open after [`PATIENCE`].
fn rest(lines: &Receiver<String>) -> Vec<String> {
    let deadline = Instant::now() + PATIENCE;
    let mut rest = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match lines.recv_timeout(left) {
            Ok(line) => rest.push(line),
            Err(RecvTimeoutError::Disconnected) => return rest,
            Err(RecvTimeoutError::Timeout) => panic!("the process kept its output open"),
        }
    }
}

/// The heartbeat period the tests of a transition function in flight run
/// with: short beside [`FUNCTION_MS`], so that every function is beaten
/// through many times.
const HEARTBEAT_MS: &str = "20";

/// How long each transition function of `slow-office` takes in those tests:
/// long beside the heartbeat, and beside a busy machine's pauses.
const FUNCTION_MS: u64 = 500;

/// The params of every heartbeat among `lines` whose firing in flight
/// longest is one of `transition`.
fn heartbeats_naming<'a>(lines: &'a [Value], transition: &str) -> Vec<&'a Value> {
    lines
        .iter()
        .filter(|line| line["method"] == "heartbeat")
        .map(|line| &line["params"])
        .filter(|params| params["longest"]["transition"] == transition)
        .collect()
}

/// Whether a heartbeat's params say that nothing is in flight.
fn nothing_in_flight(params: &Value) -> bool {
    params["in_flight"] == 0 && params.get("longest").is_none()
}

/// A heartbeat written while a transition function runs counts its firing
/// and names it as the one in flight longest: one inside the clerk's net,
/// run inline, with the net's `path` and `nested_id`, the same two a read
/// of the desk gives, and one with a read arc in the loaded net, run on a
/// thread of its own, with neither. Every heartbeat naming a function is
/// checked, those the writer let out after the function's own lines
/// included, so none needs to come at a given moment; the functions are
/// many heartbeats long, so some come.
#[test]
fn a_heartbeat_names_the_transition_function_that_runs_and_the_inner_net_it_runs_in() {
    let mut s = Session::slow();
    let load = s.call(
        "1",
        "load",
        json!({"net": "slow-office", "params": {"ms": FUNCTION_MS, "jobs": 1, "tallies": 1},
               "threads": 4}),
    );
    assert_eq!(load["result"]["status"], "loaded");
    let state = s.call("2", "get_state", json!({}));
    let clerk = state["result"]["marking"]["places"]["Desk"]["tokens"][0]["nets"][0].clone();
    assert!(clerk["nested_id"].is_string(), "{clerk}");

    let fire = s.call("3", "fire", json!({"wait": true}));
    let fired = &fire["result"]["firings"][0];
    assert_eq!(fired["transition"], "File");
    assert_eq!(fired["path"], clerk["path"]);
    assert_eq!(fired["status"], "landed");
    let fire = s.call("4", "fire", json!({"wait": true}));
    let fired = &fire["result"]["firings"][0];
    assert_eq!(fired["transition"], "Tally");
    assert!(fired.get("path").is_none(), "{fired}");
    assert_eq!(fired["status"], "landed");
    // A heartbeat that names nothing, once nothing runs.
    let after = s.heartbeat_where(nothing_in_flight);
    assert_eq!(after["abandoned"], 0, "{after}");

    let filing = heartbeats_naming(&s.seen, "File");
    assert!(!filing.is_empty(), "a heartbeat while File ran");
    for params in filing {
        assert_eq!(params["in_flight"], 1, "{params}");
        let longest = &params["longest"];
        assert!(longest["launched_at"].is_string(), "{params}");
        assert_eq!(longest["path"], clerk["path"]);
        assert_eq!(longest["nested_id"], clerk["nested_id"]);
    }
    let tallying = heartbeats_naming(&s.seen, "Tally");
    assert!(!tallying.is_empty(), "a heartbeat while Tally ran");
    for params in tallying {
        assert_eq!(params["in_flight"], 1, "{params}");
        let longest = &params["longest"];
        assert!(longest["launched_at"].is_string(), "{params}");
        assert!(longest.get("path").is_none(), "{params}");
        assert!(longest.get("nested_id").is_none(), "{params}");
    }

    let shutdown = s.call("5", "shutdown", json!({}));
    assert_eq!(shutdown["result"]["status"], "ok");
}

/// The heartbeat's `running` is true, at its raised `running_stamp`, while
/// the first transition function of a run runs, which it does inside the
/// `start` that began the run, before `start` is answered. The heartbeats that come before that answer and
/// name the function are of the first function alone: the second starts
/// only after the answer has gone to the writer.
#[test]
fn running_is_true_during_the_first_firing_of_a_run() {
    let mut s = Session::slow();
    s.call(
        "1",
        "load",
        json!({"net": "slow-office", "params": {"ms": FUNCTION_MS, "jobs": 2, "tallies": 0},
               "threads": 4}),
    );
    let mark = s.seen.len();
    let start = s.call("2", "start", json!({}));
    assert_eq!(start["result"]["running"], true);
    let first = heartbeats_naming(&s.seen[mark..], "File");
    assert!(!first.is_empty(), "a heartbeat while the first File ran");
    for params in first {
        assert_eq!(params["running"], true, "{params}");
        assert_eq!(params["running_stamp"], 1, "{params}");
    }

    s.until("execution_stopped");
    let shutdown = s.call("3", "shutdown", json!({}));
    assert_eq!(shutdown["result"]["status"], "ok");
}

/// A `stop` sent while an inline transition function of a running net runs
/// is answered once that function lands, and the net fires nothing more
/// first. The test sends the `stop` on seeing a heartbeat that names the
/// run's second function, told apart from the first by its firing's id, so
/// the stop comes in while that function has most of its time still to run.
#[test]
fn a_stop_during_an_inline_transition_function_is_answered_after_it() {
    let mut s = Session::slow();
    s.call(
        "1",
        "load",
        json!({"net": "slow-office", "params": {"ms": FUNCTION_MS, "jobs": 4, "tallies": 0},
               "threads": 4}),
    );
    let mark = s.seen.len();
    s.call("2", "start", json!({}));
    let first = heartbeats_naming(&s.seen[mark..], "File");
    assert!(!first.is_empty(), "a heartbeat while the first File ran");
    for params in first {
        assert_eq!(params["longest"]["firing"], 1, "{params}");
    }

    // The first transition function's own lines came with `start`'s answer,
    // before any heartbeat that names the second.
    s.heartbeat_where(|params| {
        params["longest"]["transition"] == "File" && params["longest"]["firing"] == 2
    });
    let mark = s.seen.len();
    s.send("3", "stop", json!({}));
    let stop = s.response("3");
    assert_eq!(stop["result"]["status"], "stopped");
    let firings: Vec<(&Value, &Value, &Value)> = s.seen[mark..]
        .iter()
        .filter(|line| line["method"] == "nested")
        .map(|line| &line["params"]["event"])
        .filter(|event| {
            ["launched", "landed", "failed"].contains(&event["method"].as_str().unwrap())
        })
        .map(|event| {
            (
                &event["method"],
                &event["params"]["firing"],
                &event["params"]["transition"],
            )
        })
        .collect();
    assert_eq!(
        firings,
        [
            (&json!("launched"), &json!(2), &json!("File")),
            (&json!("landed"), &json!(2), &json!("File")),
        ],
        "the second function, and no other, before the stop's answer"
    );

    // Nothing fires after it either: the run is over, nothing is in flight
    // to land, and the two functions are all the log holds.
    let state = s.call("4", "get_state", json!({}));
    assert_eq!(state["result"]["running"], false);
    let idle = s.heartbeat_where(nothing_in_flight);
    assert_eq!(idle["running"], false, "{idle}");
    let log = s.call("5", "get_log", json!({}));
    assert_eq!(log["result"]["entries"].as_array().unwrap().len(), 2);
    let shutdown = s.call("6", "shutdown", json!({}));
    assert_eq!(shutdown["result"]["status"], "ok");
}

#[test]
fn a_session_over_real_pipes() {
    let mut s = Session::start(common::example_named("slow_functions"), &[], "100");

    let describe = s.call("1", "describe", json!({}));
    assert_eq!(describe["result"]["runtime"], "rust");

    let load = s.call(
        "2",
        "load",
        json!({"net": "slow-office", "params": {"ms": 0, "jobs": 0, "tallies": 1},
               "threads": 4}),
    );
    assert_eq!(load["result"]["status"], "loaded");

    // With no letters to file, the net's choice is Tally, whose transition
    // function prints; the answer comes once it has landed.
    let fire = s.call("3", "fire", json!({"wait": true}));
    let fired = &fire["result"]["firings"];
    assert_eq!(fired.as_array().map(Vec::len), Some(1), "{fire}");
    assert_eq!(fired[0]["firing"], 1);
    assert_eq!(fired[0]["transition"], "Tally");
    assert_eq!(fired[0]["status"], "landed");
    // It takes the receipt and reads the stamp.
    let launched = s
        .seen
        .iter()
        .find(|line| line["method"] == "launched")
        .expect("a launched");
    assert_eq!(
        launched["params"]["tokens"],
        json!([{"arc": "receipts", "place": "Receipts", "id": "1", "does": "take"},
               {"arc": "stamp", "place": "Stamp", "id": "2", "does": "read"}])
    );

    // Once nothing runs, a heartbeat names nothing.
    let heartbeat = s.heartbeat_where(nothing_in_flight);
    assert_eq!(heartbeat["abandoned"], 0);
    assert!(heartbeat["marking_stamp"].is_u64());
    assert_eq!(heartbeat["running"], false);
    let state = s.call("4", "get_state", json!({}));
    assert_eq!(state["result"]["marking"]["places"]["Tallied"]["count"], 1);

    let shutdown = s.call("5", "shutdown", json!({}));
    assert_eq!(shutdown["result"]["status"], "ok");

    // Anything left on stdout must be protocol too.
    drop(s.stdin);
    for line in rest(&s.lines) {
        let value: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("stdout carried a non-JSON line {line:?}: {e}"));
        s.seen.push(value);
    }
    let status = s.child.wait().unwrap();
    assert!(status.success(), "exit {status:?}");

    let stderr = s.stderr.take().unwrap().join().unwrap();
    assert!(
        stderr.contains("tallying receipt 0"),
        "the function's println is on stderr: {stderr:?}"
    );

    let methods: Vec<&str> = s
        .seen
        .iter()
        .filter_map(|line| line["method"].as_str())
        .filter(|m| *m != "heartbeat")
        .collect();
    // Tally reads the stamp and runs off the owner's thread as every
    // transition function of the loaded net does: `launched`, then
    // `landed`. Its launch leaves nothing enabled, and so does its landing,
    // with no receipt left; each `enabled` tells the thread its function
    // took, then gave back.
    assert_eq!(
        methods,
        [
            "load_progress",
            "reloaded",
            "launched",
            "enabled",
            "landed",
            "enabled"
        ]
    );
    let threads: Vec<&Value> = s
        .seen
        .iter()
        .filter(|line| line["method"] == "enabled")
        .map(|line| &line["params"]["threads"])
        .collect();
    assert_eq!(
        threads,
        [
            &json!({"limit": 4, "in_use": [[1, 1]]}),
            &json!({"limit": 4, "in_use": []})
        ]
    );
}

/// The binary serves the `levels` net: a hero goes in through a port of a
/// subnet place, and the subnet answers for itself by its path.
#[test]
fn a_net_with_subnet_places_over_real_pipes() {
    let mut s = Session::spawn();

    let describe = s.call("1", "describe", json!({}));
    let nets = describe["result"]["nets"].as_array().unwrap();
    assert!(nets.iter().any(|net| net["name"] == "levels"));

    let load = s.call("2", "load", json!({"net": "levels", "threads": 4}));
    assert_eq!(load["result"]["status"], "loaded");

    let state = s.call("3", "get_state", json!({}));
    let places = &state["result"]["marking"]["places"];
    assert_eq!(places["Door"]["count"], 3);
    assert_eq!(places["Level 1"]["ports"]["Lobby"]["count"], 0);
    assert_eq!(
        places["Level 1"]["subnet"]["path"],
        json!([{"place": "Level 1"}])
    );

    // The world's Enter puts the first hero into Level 1's Lobby port.
    let fire = s.call("4", "fire", json!({"wait": true}));
    assert_eq!(fire["result"]["firings"][0]["transition"], "Enter");
    let state = s.call("5", "get_state", json!({}));
    let places = &state["result"]["marking"]["places"];
    assert_eq!(places["Door"]["count"], 2);
    assert_eq!(places["Level 1"]["ports"]["Lobby"]["count"], 1);

    // The level's own Walk In takes the hero from the port, inside.
    let fire = s.call("6", "fire", json!({"wait": true}));
    let fired = &fire["result"]["firings"][0];
    assert_eq!(fired["transition"], "Walk In");
    assert_eq!(fired["path"], json!([{"place": "Level 1"}]));
    let inside = s.call("7", "get_state", json!({"path": [{"place": "Level 1"}]}));
    let places = &inside["result"]["marking"]["places"];
    assert_eq!(places["Lobby"]["count"], 0);
    assert_eq!(places["Arena"]["count"], 1);

    let shutdown = s.call("8", "shutdown", json!({}));
    assert_eq!(shutdown["result"]["status"], "ok");
}

/// The binary serves the `groups` net: its topology lists its groups and
/// each member's, and the subnet's topology, read by its path, its own.
#[test]
fn a_net_with_groups_over_real_pipes() {
    let mut s = Session::spawn();

    let describe = s.call("1", "describe", json!({}));
    let nets = describe["result"]["nets"].as_array().unwrap();
    assert!(nets.iter().any(|net| net["name"] == "groups"));

    let load = s.call("2", "load", json!({"net": "groups", "threads": 4}));
    assert_eq!(load["result"]["status"], "loaded");

    let state = s.call("3", "get_state", json!({}));
    let topology = &state["result"]["topology"];
    assert_eq!(topology["groups"], json!(["Sorting", "Packing"]));
    let places: Vec<&Value> = topology["places"]
        .as_array()
        .unwrap()
        .iter()
        .map(|place| &place["group"])
        .collect();
    assert_eq!(places, [&Value::Null, &json!("Sorting"), &json!("Packing")]);
    let transitions: Vec<&Value> = topology["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|transition| &transition["group"])
        .collect();
    assert_eq!(transitions, [&json!("Sorting"), &json!("Packing")]);

    let inside = s.call("4", "get_state", json!({"path": [{"place": "Box"}]}));
    assert_eq!(inside["result"]["topology"]["groups"], json!(["Sealing"]));

    let shutdown = s.call("5", "shutdown", json!({}));
    assert_eq!(shutdown["result"]["status"], "ok");
}

/// The binary serves the `workshop` net: a cracked pot fails the firing
/// that holds it, which puts the pot back with its id.
#[test]
fn a_failed_firing_over_real_pipes() {
    let mut s = Session::spawn();

    let describe = s.call("1", "describe", json!({}));
    let nets = describe["result"]["nets"].as_array().unwrap();
    let workshop = nets
        .iter()
        .find(|net| net["name"] == "workshop")
        .expect("the binary serves workshop");
    assert_eq!(workshop["params"], json!([]));

    let load = s.call("2", "load", json!({"net": "workshop", "threads": 4}));
    assert_eq!(load["result"]["status"], "loaded");
    let inject = s.call(
        "3",
        "inject",
        json!({"place": "Bench", "token": "Cracked bowl"}),
    );
    let bowl = inject["result"]["id"].clone();
    let mark = s.seen.len();
    let fire = s.call("4", "fire", json!({"wait": true}));
    let fired = &fire["result"]["firings"][0];
    assert_eq!(fired["transition"], "Glaze");
    assert_eq!(fired["status"], "failed");
    assert_eq!(fired["kind"], "transition_function");
    assert_eq!(fired["error"], "Cracked bowl broke");
    let failed = s.seen[mark..]
        .iter()
        .find(|line| line["method"] == "failed")
        .expect("a failed notification");
    assert_eq!(failed["params"]["error"], "Cracked bowl broke");
    assert!(failed["params"].get("restored").is_none());
    let state = s.call("5", "get_state", json!({}));
    let bench = &state["result"]["marking"]["places"]["Bench"];
    assert_eq!(bench["count"], 1);
    assert_eq!(bench["tokens"][0]["id"], bowl, "back with its id");

    let log = s.call("6", "get_log", json!({}));
    let entries = log["result"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["outcome"], "failed");
    assert!(entries[0].get("restored").is_none());

    let load = s.call("7", "load", json!({"net": "workshop", "threads": 4}));
    assert_eq!(load["result"]["generation"], 2);
    let log = s.call("8", "get_log", json!({}));
    assert_eq!(
        log["result"]["entries"],
        json!([]),
        "the log starts again at the second load"
    );

    let shutdown = s.call("9", "shutdown", json!({}));
    assert_eq!(shutdown["result"]["status"], "ok");
}

/// The binary serves the `odd-names` net: names that hold a slash, a hash,
/// a space and a double quote go out and come back exactly as given, and a
/// path step that names a near miss is refused.
#[test]
fn names_with_any_character_over_real_pipes() {
    const INBOX: &str = r#"Inbox #1 / "new""#;
    const CABINET: &str = r#"Cabinet "C" #2/3"#;
    const TRAY: &str = r#"Clerk's tray #4 / "in""#;
    const FOLDER: &str = r#"Folder "D" #5/6"#;
    const FILE_IT: &str = r#"File it #1 / "now""#;
    const SORT: &str = r#"Sort #2 / "A-Z""#;
    const TEMPLATE: &str = r#"Cabinet #9 / "steel""#;
    let mut s = Session::spawn();

    let load = s.call("1", "load", json!({"net": "odd-names", "threads": 4}));
    assert_eq!(load["result"]["status"], "loaded");

    let state = s.call("2", "get_state", json!({}));
    let places: Vec<&Value> = state["result"]["topology"]["places"]
        .as_array()
        .unwrap()
        .iter()
        .map(|place| &place["name"])
        .collect();
    assert_eq!(places, [INBOX, CABINET]);
    let cabinet = &state["result"]["marking"]["places"][CABINET];
    assert_eq!(cabinet["subnet"]["template"], TEMPLATE);
    assert_eq!(cabinet["ports"][TRAY]["count"], 0);

    let inside = s.call("3", "get_state", json!({"path": [{"place": CABINET}]}));
    assert_eq!(inside["result"]["net"], CABINET);
    assert_eq!(inside["result"]["template"], TEMPLATE);
    let cut = s.call(
        "4",
        "get_state",
        json!({"path": [{"place": r#"Cabinet "C" #2"#}]}),
    );
    assert_eq!(cut["error"]["code"], "unknown_net");

    let fire = s.call("5", "fire", json!({"wait": true}));
    assert_eq!(fire["result"]["firings"][0]["transition"], FILE_IT);
    let tray = s.call(
        "6",
        "get_place_tokens",
        json!({"place": CABINET, "port": TRAY}),
    );
    assert_eq!(tray["result"]["port"], TRAY);
    assert_eq!(tray["result"]["count"], 1);

    let fire = s.call("7", "fire", json!({"wait": true}));
    let fired = &fire["result"]["firings"][0];
    assert_eq!(fired["transition"], SORT);
    assert_eq!(fired["path"], json!([{"place": CABINET}]));
    let folder = s.call(
        "8",
        "get_place_tokens",
        json!({"place": FOLDER, "path": [{"place": CABINET}]}),
    );
    assert_eq!(folder["result"]["count"], 1);
    let memo = folder["result"]["tokens"][0]["id"].clone();
    let token = s.call(
        "9",
        "get_token",
        json!({"id": memo, "path": [{"place": CABINET}]}),
    );
    assert_eq!(token["result"]["place"], FOLDER);
    assert_eq!(token["result"]["value"], "Memo");

    let log = s.call("10", "get_log", json!({}));
    let transitions: Vec<&Value> = log["result"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| &entry["transition"])
        .collect();
    assert_eq!(transitions, [FILE_IT, SORT]);

    let shutdown = s.call("11", "shutdown", json!({}));
    assert_eq!(shutdown["result"]["status"], "ok");
}

#[test]
fn a_malformed_line_gets_an_invalid_params_answer() {
    let mut s = Session::spawn();
    writeln!(s.stdin, "this is not json").unwrap();
    writeln!(s.stdin, r#"{{"id": "7"}}"#).unwrap();
    s.stdin.flush().unwrap();
    for id in ["", "7"] {
        let line = s.lines.recv_timeout(PATIENCE).unwrap();
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["id"], id);
        assert_eq!(value["error"]["code"], "invalid_params");
    }
    // End of file exits without a response.
    drop(s.stdin);
    assert_eq!(rest(&s.lines), Vec::<String>::new());
    assert!(s.child.wait().unwrap().success());
}

/// A request line of exactly `bytes` bytes without its newline: a
/// `describe` padded with a parameter the method does not read.
fn padded(id: &str, bytes: usize) -> Vec<u8> {
    let head = format!(r#"{{"id": "{id}", "method": "describe", "params": {{"pad": ""#);
    let tail = r#""}}"#;
    let mut line = head.into_bytes();
    line.resize(bytes - tail.len(), b'y');
    line.extend_from_slice(tail.as_bytes());
    line.push(b'\n');
    line
}

/// A line over the cap is answered `invalid_params` unread, and the process
/// serves the lines after it, as the Python runner's
/// `test_a_line_over_the_cap_gets_invalid_params_and_the_runner_keeps_serving`
/// holds of that runner.
#[test]
fn a_line_over_the_cap_gets_invalid_params_and_the_runner_keeps_serving() {
    for (mut s, cap) in [(Session::spawn(), 4 << 20), (Session::capped("1000"), 1000)] {
        s.stdin.write_all(&padded("1", cap + 1)).unwrap();
        s.stdin.flush().unwrap();
        let refused = s.response("");
        assert_eq!(refused["error"]["code"], "invalid_params");
        assert_eq!(
            refused["error"]["message"],
            format!(
                "a request line is at most {cap} bytes long; a longer one was discarded unread"
            )
        );
        s.stdin.write_all(&padded("2", cap)).unwrap();
        s.stdin.flush().unwrap();
        let answer = s.response("2");
        assert!(
            answer["result"]["nets"].is_array(),
            "a line at the cap is read"
        );
        s.stdin
            .write_all(b"{\"id\": \"3\", \"x\": \"\xff\"}\n")
            .unwrap();
        s.stdin.flush().unwrap();
        let refused = s.response("");
        assert_eq!(refused["error"]["message"], "a request line must be UTF-8");
        assert!(s.call("4", "describe", json!({}))["result"].is_object());
        drop(s.stdin);
        rest(&s.lines);
        assert!(s.child.wait().unwrap().success());
    }
}

/// A host that reads none of the process's output and closes its input
/// does not keep the process alive: the process writes what the pipe
/// takes, waits five seconds at most for the rest, and exits 0.
#[test]
fn a_process_whose_output_nobody_reads_exits_when_its_input_closes() {
    let mut child = Command::new(binary())
        .env("PETRITYPE_RUNNER_HEARTBEAT_MS", "100")
        .env_remove("PETRITYPE_RUNNER_MAX_LINE_BYTES")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the example starts");
    let mut stdin = child.stdin.take().unwrap();
    // Held open and never read.
    let _stdout = child.stdout.take().unwrap();
    // Each answer is a few kilobytes: far more than a pipe holds.
    let describe = format!("{}\n", json!({"id": "d", "method": "describe"}));
    stdin.write_all(describe.repeat(200).as_bytes()).unwrap();
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("the process never exited");
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "{status}");
}

/// Every heartbeat carries the `marking_stamp` of the lines written
/// before it, the highest any of them carried, so the stamps a host
/// reads never go back and no heartbeat is ahead of a notification. A run
/// of quick functions moves the stamp thousands of times while the
/// heartbeat beats every millisecond.
#[test]
fn every_heartbeat_carries_the_stamp_of_the_lines_before_it() {
    let mut s = Session::start(common::example_named("slow_functions"), &[], "1");
    s.call(
        "1",
        "load",
        json!({"net": "slow-office", "params": {"ms": 0, "jobs": 0, "tallies": 10_000},
               "threads": 4}),
    );
    let mark = s.seen.len();
    s.call("2", "start", json!({}));
    s.until("execution_stopped");
    let mut highest = 0;
    let mut beats = 0;
    for line in &s.seen[mark..] {
        let stamp = line["params"]["marking_stamp"]
            .as_u64()
            .or_else(|| line["result"]["marking_stamp"].as_u64());
        let Some(stamp) = stamp else {
            continue;
        };
        if line["method"] == "heartbeat" {
            beats += 1;
            assert_eq!(
                stamp, highest,
                "a heartbeat after lines up to {highest}: {line}"
            );
        } else {
            assert!(stamp >= highest, "{line}");
            highest = stamp;
        }
    }
    assert_eq!(
        highest, 20_000,
        "two state lines per tally, `launched` and `landed`"
    );
    assert!(beats > 0, "no heartbeat during the run");
    let shutdown = s.call("3", "shutdown", json!({}));
    assert_eq!(shutdown["result"]["status"], "ok");
}

#[test]
fn describe_flag_prints_one_line() {
    let output = Command::new(binary())
        .arg("--describe")
        .output()
        .expect("the example runs");
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), 1);
    let describe: Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(describe["protocol_version"], 4);
    assert_eq!(describe["nets"][0]["name"], "parcel-distribution");
    assert_eq!(
        describe["nets"][0]["description"],
        "Sort, stage and dispatch parcels"
    );
    let shop = describe["nets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|net| net["name"] == "shop")
        .expect("the shop");
    assert_eq!(shop["mode"], "24/7");
}

/// `--net <name>` carries that net alone, before or after `--describe`.
#[test]
fn the_net_option_carries_one_net() {
    for args in [
        ["--net", "workshop", "--describe"],
        ["--describe", "--net", "workshop"],
    ] {
        let output = Command::new(binary())
            .args(args)
            .output()
            .expect("the example runs");
        assert!(output.status.success(), "{args:?}");
        let describe: Value = serde_json::from_slice(&output.stdout).unwrap();
        let names: Vec<&Value> = describe["nets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|net| &net["name"])
            .collect();
        assert_eq!(names, ["workshop"], "{args:?}");
    }

    // Served, it loads that net and no other.
    let mut s = Session::spawn_with(&["--net", "odd-names"]);
    let describe = s.call("1", "describe", json!({}));
    assert_eq!(describe["result"]["nets"].as_array().unwrap().len(), 1);
    let load = s.call("2", "load", json!({"net": "odd-names", "threads": 4}));
    assert_eq!(load["result"]["status"], "loaded");
    let other = s.call("3", "load", json!({"net": "workshop", "threads": 4}));
    assert_eq!(other["error"]["code"], "unknown_net");
    let shutdown = s.call("4", "shutdown", json!({}));
    assert_eq!(shutdown["result"]["status"], "ok");
}

/// A name the binary does not carry is refused, with the names it does.
#[test]
fn the_net_option_refuses_an_unknown_name() {
    let output = Command::new(binary())
        .args(["--net", "nowhere"])
        .output()
        .expect("the example runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(r#"unknown net "nowhere" for --net"#)
            && stderr.contains("parcel-distribution, transit,")
            && stderr.contains("odd-names"),
        "{stderr}"
    );

    let output = Command::new(binary())
        .arg("--net")
        .output()
        .expect("the example runs");
    assert_eq!(output.status.code(), Some(2), "a name is needed");
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage"));
}

#[test]
fn other_arguments_are_a_usage_error() {
    let output = Command::new(binary())
        .arg("--frobnicate")
        .output()
        .expect("the example runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("usage") && stderr.contains("--net <name>"));
}

/// However a request spells a real, it is read as the nearest number and goes out in
/// the fewest digits that read back the same (PROTOCOL.md §2).
#[test]
fn a_process_serves_a_net_of_amounts_and_writes_a_real_as_its_shortest_text() {
    let mut s = Session::start(common::example_named("amounts"), &[], "100");
    let load = s.call("1", "load", json!({"net": "tank"}));
    assert_eq!(load["result"]["status"], "loaded");
    for spelt in ["1e-1", "0.100", "0.1000000000000000055511151231257827"] {
        let line = format!(
            r#"{{"id": "x{spelt}", "method": "inject", "params": {{"place": "Tank", "amount": {spelt}}}}}"#
        );
        writeln!(s.stdin, "{line}").unwrap();
        s.stdin.flush().unwrap();
        let mut added = None;
        while added.is_none() {
            let line = s.lines.recv_timeout(PATIENCE).expect("a line");
            added = line.contains("\"amount_added\"").then_some(line);
        }
        let added = added.expect("it is told");
        assert!(added.contains(r#""amount":0.1,"#), "{added}");
        assert_eq!(
            s.response(&format!("x{spelt}"))["result"]["status"],
            "injected"
        );
    }
    let fired = s.call("2", "fire", json!({}));
    assert_eq!(fired["result"]["firings"][0]["status"], "landed");
    let state = s.call("3", "get_state", json!({}));
    assert_eq!(
        state["result"]["marking"]["places"],
        json!({"Tank": {"amount": 0.800_000_000_000_000_3, "out": 0.0, "coming": 0.0},
               "Drain": {"amount": 1.0, "out": 0.0}})
    );
    let load = s.call("4", "load", json!({"net": "reaction"}));
    assert_eq!(load["result"]["status"], "loaded");
    s.call("5", "start", json!({}));
    s.until("execution_stopped");
    let state = s.call("6", "get_state", json!({}));
    let places = &state["result"]["marking"]["places"];
    let amounts = ["Acid", "Dissolved", "Escaped"].map(|name| places[name]["amount"].clone());
    assert_eq!(amounts, [json!(0.0), json!(1.75), json!(1.25)]);
    s.call("7", "shutdown", json!({}));
    assert!(s.child.wait().expect("it ends").success());
}
