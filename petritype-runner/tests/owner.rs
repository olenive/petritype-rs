//! `Owner` driven directly, with a fixed clock: every method, every error
//! code, and the orderings the protocol promises (DESIGN §19.3.8).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::control::{Control, ControlKind, Node, Value as Pressing};
use petritype::style::{PlaceStyle, Rgb, Style};
use petritype::{
    Command, Filter, Guard, Inputs, Lent, Nested, Net, NetBuilder, NetError, Offered, Param,
    PassOn, PlaceRef, Priority, Reach, ReadArc, ResetArc, Selector, Stepping, SurveyArc, TakeArc,
    Templates, TieBreak,
};
use petritype_runner::protocol::Request;
use petritype_runner::{
    Hosting, InFlightNow, InnerAddress, Input, LoadError, NetEntry, Outgoing, Owner, ParamSpec,
    Params, StatusCell,
};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;
#[path = "common/why.rs"]
mod why;

use gate::{Gate, Wakes, settle};

// ----- the nets ----------------------------------------------------------------

#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Limit(u32);

/// `Inbox -Double-> Mid -Tally-> Done`, plus `Bad -Fail->`, `Panics -Boom->`,
/// `Odd -Odd->` (a priority that panics), a long `Notes` token and a
/// `limit` parameter. `Tally` takes the `Total` and puts back a new one,
/// the number added, and reads `Notes` through a read arc.
/// `Inbox`, `Bad` and `Panics` are its ports, where the tests inject.
fn pipeline(_: &Params) -> Result<Net, LoadError> {
    pipeline_at(None)
}

/// [`pipeline`], with the functions of `Double` and `Tally` held at `gate`
/// when there is one.
fn pipeline_at(gate: Option<Gate>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let mid = b.place::<u32>("Mid");
    let total = b.place::<u64>("Total");
    let done = b.place::<u32>("Done");
    let bad = b.place::<u32>("Bad");
    let panics = b.place::<u32>("Panics");
    let odd = b.place::<u32>("Odd");
    let notes = b.place::<String>("Notes");
    b.serializable(inbox);
    b.serializable(bad);
    b.serializable(panics);
    b.port(inbox);
    b.port(bad);
    b.port(panics);
    b.seed(inbox, [1, 2]);
    b.seed(total, [0]);
    b.seed(notes, ["z".repeat(1500)]);
    b.param("limit", Limit(10));
    let held = gate.clone();
    b.transition(
        "Double",
        (
            TakeArc::new(inbox).named("inbox"),
            Param::<Limit>::named("limit"),
        ),
        (mid.named("mid"),),
        move |n: Lent<u32>, _: Limit| {
            if let Some(gate) = &held {
                gate.pass();
            }
            (*n * 2,)
        },
    );
    b.transition(
        "Tally",
        (
            TakeArc::new(mid).named("mid"),
            TakeArc::new(total).named("total"),
            ReadArc::new(notes).named("notes"),
        ),
        (done.named("done").passing_on("mid"), total.named("total")),
        move |n: Lent<u32>, total: Lent<u64>, _: &String| {
            if let Some(gate) = &gate {
                gate.pass();
            }
            let sum = *total + u64::from(*n);
            (n.pass_on(), sum)
        },
    );
    b.transition(
        "Fail",
        (TakeArc::new(bad).named("bad"),),
        (done.named("done"),),
        |_: Lent<u32>| -> Result<(u32,), Refused> { Err(Refused) },
    );
    b.transition(
        "Boom",
        (TakeArc::new(panics).named("panics"),),
        (done.named("done"),),
        |_: Lent<u32>| -> (u32,) { panic!("kaboom") },
    );
    b.transition(
        "Odd",
        (TakeArc::new(odd).named("odd"),),
        (done.named("done"), mid.named("mid")),
        |n: Lent<u32>| (*n, *n),
    )
    .priority(Priority::function("odd", ("odd",), |_: &u32| -> f64 {
        panic!("no priority today")
    }));
    Ok(b.build()?)
}

/// `Inbox -Echo-> Out`, empty, hosted 24/7, `Inbox` its port.
fn watcher(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.serializable(inbox);
    b.port(inbox);
    b.transition(
        "Echo",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    Ok(b.build()?)
}

/// `Ticks -Bump->`: `Bump` takes a tick and the `Counter` and puts back a
/// new counter, higher by the `Increment` it reads through a read arc.
fn bumper(_: &Params) -> Result<Net, LoadError> {
    bumper_at(None)
}

/// [`bumper`], with the transition function of `Bump` held at `gate` when
/// there is one.
fn bumper_at(gate: Option<Gate>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let ticks = b.place::<u32>("Ticks");
    let counter = b.place::<u64>("Counter");
    let increment = b.place::<u64>("Increment");
    b.seed(ticks, [1, 2, 3]);
    b.seed(counter, [0]);
    b.seed(increment, [1]);
    b.transition(
        "Bump",
        (
            TakeArc::new(ticks).named("ticks"),
            TakeArc::new(counter).named("counter"),
            ReadArc::new(increment).named("increment"),
        ),
        (counter.named("counter"),),
        move |_: Lent<u32>, c: Lent<u64>, by: &u64| {
            if let Some(gate) = &gate {
                gate.pass();
            }
            (*c + *by,)
        },
    );
    Ok(b.build()?)
}

fn broken(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.place::<u32>("Twice");
    b.place::<u32>("Twice");
    Ok(b.build()?)
}

fn panicky(_: &Params) -> Result<Net, LoadError> {
    panic!("the factory fell over")
}

#[derive(serde::Deserialize)]
struct Sized_ {
    n: u32,
}

fn picky(params: Sized_) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, 0..params.n);
    Ok(b.build()?)
}

fn registry() -> Vec<NetEntry> {
    vec![
        NetEntry::new("pipeline", pipeline)
            .description("numbers")
            .param(ParamSpec::new("size", "u32").default(2)),
        NetEntry::new("watcher", watcher).hosting(Hosting::Continuous),
        NetEntry::new("bumper", bumper).hosting(Hosting::Batch),
        NetEntry::new("broken", broken),
        NetEntry::new("panicky", panicky).hosting(Hosting::Cron("*/5 * * * *")),
        NetEntry::typed("picky", picky).param(ParamSpec::new("n", "u32").required()),
    ]
}

// ----- the harness -----------------------------------------------------------

/// A clock that stands still at 2026-10-03T09:35:02.413Z, as a load names
/// it: every instant
/// the runner tells is on the net's clock, so a test that reads one loads
/// its net on this.
fn still() -> Value {
    json!({"kind": "simulated", "start": "2026-10-03T09:35:02.413Z"})
}

/// An owner over some nets: ids `"1"`, `"2"`, ... in order, and each
/// request followed while a firing is in flight, each transition function's
/// return fed as the owner's wake tells it, unless `follow` is off, for a
/// test that holds a function at a gate and hears its return itself
/// ([`H::let_go`]).
struct H {
    owner: Owner,
    status: StatusCell,
    wakes: Wakes,
    next: u64,
    follow: bool,
}

impl H {
    fn new() -> H {
        H::over(registry())
    }

    /// An owner over other nets than [`registry`]'s.
    fn over(nets: Vec<NetEntry>) -> H {
        H::watched(nets, StatusCell::default())
    }

    /// An owner over `nets` that writes its status in `status`, which the
    /// nets' functions may hold a copy of.
    fn watched(nets: Vec<NetEntry>, status: StatusCell) -> H {
        let mut owner = Owner::new(nets, Arc::clone(&status), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        H {
            owner,
            status,
            wakes,
            next: 0,
            follow: true,
        }
    }

    fn loaded(net: &str) -> H {
        let mut h = H::new();
        h.load(net);
        h
    }

    /// [`loaded`](H::loaded), on a clock that stands still ([`still`]): for
    /// a test that reads an instant the runner tells, which is on the
    /// net's clock.
    fn loaded_still(net: &str) -> H {
        let mut h = H::new();
        h.load_still(net);
        h
    }

    /// [`loaded`](H::loaded), over `pipeline` and `bumper` with their
    /// functions held at `gate`, following no request: the test hears each
    /// return itself.
    fn held_at(net: &str, gate: &Gate) -> H {
        let (pipeline, bumper) = (gate.clone(), gate.clone());
        let mut h = H::over(vec![
            NetEntry::new("pipeline", move |_: &Params| {
                pipeline_at(Some(pipeline.clone()))
            }),
            NetEntry::new("bumper", move |_: &Params| bumper_at(Some(bumper.clone())))
                .hosting(Hosting::Batch),
        ]);
        h.load(net);
        h.follow = false;
        h
    }

    /// Loads `net` with a thread limit of four.
    fn load(&mut self, net: &str) {
        let lines = self.send("load", json!({"net": net, "threads": 4}));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:?}"
        );
    }

    /// [`load`](H::load), on a clock that stands still ([`still`]).
    fn load_still(&mut self, net: &str) {
        let lines = self.send("load", json!({"net": net, "threads": 4, "clock": still()}));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:?}"
        );
    }

    fn feed(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, self.follow)
            .into_iter()
            .map(|outgoing| match outgoing {
                Outgoing::Line(line) => serde_json::from_str(&line).expect("every line is JSON"),
                Outgoing::Exit => json!("EXIT"),
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.feed(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    /// Opens `gate` for good, waits for the `calls` held there to
    /// return, and feeds their return: the lines of their landings. A
    /// transition function that comes to the gate later passes at once, so
    /// a test that holds another lets each through with
    /// [`let_one`](H::let_one).
    fn let_go(&mut self, gate: &Gate, calls: usize) -> Vec<Value> {
        self.wakes.all_taken();
        gate.open();
        self.wakes.take(calls);
        self.feed(Input::Returned)
    }

    /// Lets one transition function through `gate`, waits for it to return,
    /// and feeds its return: the lines of its landing and of what follows
    /// it.
    fn let_one(&mut self, gate: &Gate) -> Vec<Value> {
        self.wakes.all_taken();
        gate.let_one();
        self.wakes.take(1);
        self.feed(Input::Returned)
    }

    fn tick(&mut self) -> Vec<Value> {
        self.feed(Input::Tick)
    }

    /// The last line, which must be the response to the last request.
    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().cloned().expect("a response");
        assert_eq!(last["id"], self.next.to_string(), "{lines:#?}");
        assert!(last.get("result").is_some(), "{last}");
        last["result"].clone()
    }

    /// The result `method` is answered with, wherever among its lines the
    /// answer comes: a request answered at launch is followed by its
    /// landing.
    fn answer(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let id = self.next.to_string();
        let answer = lines
            .iter()
            .find(|line| line.get("method").is_none() && line["id"] == id.as_str())
            .unwrap_or_else(|| panic!("no answer in {lines:#?}"));
        assert!(answer.get("result").is_some(), "{answer}");
        answer["result"].clone()
    }

    fn error(&mut self, method: &str, params: Value) -> String {
        let lines = self.send(method, params);
        assert_eq!(lines.len(), 1, "{lines:#?}");
        assert_eq!(lines[0]["id"], self.next.to_string());
        lines[0]["error"]["code"]
            .as_str()
            .expect("an error")
            .to_owned()
    }
}

/// One transition's entry in an `enabled`: its enabling degree, and
/// whether it waits for a free token.
///
/// In a net with no priorities every enabled transition is firable, so an
/// entry is firable exactly when its degree is above 0 or it waits; and
/// with four threads no transition function here waits for one.
fn degree(enabling_degree: u32, waiting_for_free_token: bool) -> Value {
    json!({"enabling_degree": enabling_degree, "waiting_for_free_token": waiting_for_free_token,
           "firable": enabling_degree > 0 || waiting_for_free_token,
           "waiting_for_thread": false})
}

/// Each line as a tag: a notification's method, or `"#id"` for a response.
fn tags(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| match line.get("method") {
            Some(method) => method.as_str().unwrap().to_owned(),
            None if line.is_string() => line.as_str().unwrap().to_owned(),
            None => format!("#{}", line["id"].as_str().unwrap()),
        })
        .collect()
}

/// Fires the net's choice in `h` and waits for it to end: the one firing
/// its answer names.
fn fired(h: &mut H) -> Value {
    answered(&h.send("fire", json!({"wait": true}))).clone()
}

/// The one firing named by the answer that ends `lines`, a `fire`'s.
fn answered(lines: &[Value]) -> &Value {
    let answer = &lines.last().expect("an answer")["result"];
    let firings = answer["firings"].as_array().expect("firings");
    assert_eq!(firings.len(), 1, "{answer}");
    &firings[0]
}

/// What each firing in `lines` was, by its launch: an outer one by its
/// transition, an inner one as `inside/` and its transition.
fn firings_launched(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|line| match line["method"].as_str()? {
            "launched" => Some(line["params"]["transition"].as_str()?.to_owned()),
            "nested" if line["params"]["event"]["method"] == "launched" => Some(format!(
                "inside/{}",
                line["params"]["event"]["params"]["transition"].as_str()?
            )),
            _ => None,
        })
        .collect()
}

fn find<'a>(lines: &'a [Value], method: &str) -> &'a Value {
    &lines
        .iter()
        .find(|line| line["method"] == method)
        .unwrap_or_else(|| panic!("no {method} in {lines:#?}"))["params"]
}

fn stamps(lines: &[Value]) -> Vec<u64> {
    lines
        .iter()
        .filter_map(|l| l["params"]["marking_stamp"].as_u64())
        .collect()
}

/// Takes the `duration_ms` out of a notification's params or a log entry
/// and returns it: the time a transition function took, read off a real
/// clock, which a test bounds from below and never pins.
fn took(params: &mut Value) -> f64 {
    params
        .as_object_mut()
        .and_then(|params| params.remove("duration_ms"))
        .and_then(|ms| ms.as_f64())
        .unwrap_or_else(|| panic!("no duration_ms in {params}"))
}

/// The `launched_at` of a `launched` line's params, taken out: the time the
/// library launched the firing, by the wall clock, which the test does not
/// set.
fn launched_at(params: &mut Value) -> String {
    params
        .as_object_mut()
        .and_then(|params| params.remove("launched_at"))
        .and_then(|at| at.as_str().map(str::to_owned))
        .unwrap_or_else(|| panic!("no launched_at in {params}"))
}

// ----- describe and the errors before load -----------------------------------

#[test]
fn describe_works_before_load() {
    let mut h = H::new();
    let d = h.result("describe", json!({}));
    assert_eq!(d["protocol_version"], 4);
    assert_eq!(d["runtime"], "rust");
    assert_eq!(d["runtime_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(d["nets"].as_array().unwrap().len(), 6);
    assert_eq!(
        d["nets"][0],
        json!({"name": "pipeline", "description": "numbers", "mode": "manual",
               "params": [{"name": "size", "type_name": "u32", "required": false, "default": 2}]})
    );
    assert_eq!(d["nets"][1]["mode"], "24/7");
    assert_eq!(d["nets"][2]["mode"], "batch");
    assert_eq!(d["nets"][4]["mode"], "cron");
    assert_eq!(d["nets"][4]["schedule"], "*/5 * * * *");
    assert_eq!(
        d["nets"][5]["params"][0],
        json!({"name": "n", "type_name": "u32", "required": true})
    );
    assert_eq!(serde_json::to_value(h.owner.describe()).unwrap(), d);
}

#[test]
fn every_method_but_describe_load_and_shutdown_needs_a_net() {
    let mut h = H::new();
    for method in [
        "get_state",
        "get_place_tokens",
        "get_token",
        "fire",
        "step",
        "start",
        "stop",
        "reset",
        "inject",
        "switch_on",
        "switch_off",
        "set_param",
        "get_log",
        "query",
        "distinct",
        "set_filter",
        "press",
    ] {
        assert_eq!(h.error(method, json!({})), "not_loaded", "{method}");
    }
    assert_eq!(tags(&h.send("shutdown", json!({}))), ["#18", "EXIT"]);
}

#[test]
fn an_unknown_method_is_unknown_method_loaded_or_not() {
    let mut h = H::new();
    assert_eq!(h.error("fly", json!({})), "unknown_method");
    let mut h = H::loaded("pipeline");
    assert_eq!(h.error("fly", json!({})), "unknown_method");
}

#[test]
fn params_that_are_not_an_object_are_invalid_params() {
    let mut h = H::new();
    assert_eq!(h.error("describe", json!([1])), "invalid_params");
    assert_eq!(h.error("load", json!("pipeline")), "invalid_params");
}

// ----- load ------------------------------------------------------------------

#[test]
fn load_reports_progress_then_reloaded_then_answers() {
    let mut h = H::new();
    let lines = h.send("load", json!({"net": "pipeline", "params": {"size": 3}}));
    assert_eq!(tags(&lines), ["load_progress", "reloaded", "#1"]);
    assert_eq!(
        lines[0]["params"],
        json!({"step": "build", "message": "building pipeline", "marking_stamp": 0,
               "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[1]["params"],
        json!({"generation": 1, "reason": "load", "marking_stamp": 0,
               "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[2]["result"],
        json!({"status": "loaded", "generation": 1, "marking_stamp": 0,
               "running": false, "running_stamp": 0})
    );
}

#[test]
fn load_errors() {
    let mut h = H::new();
    assert_eq!(h.error("load", json!({})), "invalid_params");
    assert_eq!(
        h.error(
            "load",
            json!({"module": "nets", "function": "build", "factory_params": {}})
        ),
        "invalid_params",
        "the Python-only form"
    );
    assert_eq!(h.error("load", json!({"net": "nope"})), "unknown_net");
    assert_eq!(
        h.error("load", json!({"net": "pipeline", "params": 3})),
        "invalid_params"
    );
    assert_eq!(
        h.error("load", json!({"net": "picky"})),
        "invalid_params",
        "n is required"
    );

    // These fail after `load_progress`, which goes out before the factory.
    for (params, code) in [
        (
            json!({"net": "picky", "params": {"n": "three"}}),
            "invalid_params",
        ),
        (json!({"net": "broken"}), "load_failed"),
        (json!({"net": "panicky"}), "load_failed"),
    ] {
        let lines = h.send("load", params.clone());
        assert_eq!(tags(&lines)[0], "load_progress");
        assert_eq!(lines[1]["error"]["code"], code, "{params}");
    }
    let lines = h.send("load", json!({"net": "panicky", "threads": 4}));
    let message = lines[1]["error"]["message"].as_str().unwrap();
    assert!(message.contains("the factory fell over"), "{message}");

    // Nothing loaded after all that, and the generation did not move.
    assert_eq!(h.error("get_state", json!({})), "not_loaded");
    let lines = h.send("load", json!({"net": "picky", "params": {"n": 2}}));
    assert_eq!(lines.last().unwrap()["result"]["generation"], 1);
}

#[test]
fn a_failed_load_keeps_the_previous_net() {
    let mut h = H::loaded("pipeline");
    h.send("load", json!({"net": "broken", "threads": 4}));
    let state = h.result("get_state", json!({}));
    assert_eq!(state["net"], "pipeline");
    assert_eq!(state["generation"], 1);
}

#[test]
fn generation_and_marking_stamp_across_load_and_reset() {
    let mut h = H::loaded("pipeline");
    h.send("fire", json!({"wait": true})); // launched, landed: stamp 2
    h.send("switch_off", json!({"transition": "Fail"})); // switched: 3
    let state = h.result("get_state", json!({}));
    assert_eq!(
        (state["generation"].clone(), state["marking_stamp"].clone()),
        (json!(1), json!(3))
    );
    assert_eq!(
        state["progress"]["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 1, "failed": 0})
    );
    assert!(state["progress"]["last_landed"].is_string());

    let lines = h.send("reset", json!({}));
    assert_eq!(tags(&lines), ["reloaded", "#5"]);
    assert_eq!(
        lines[0]["params"],
        json!({"generation": 2, "reason": "reset", "marking_stamp": 3,
               "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[1]["result"],
        json!({"status": "reset", "generation": 2, "marking_stamp": 3,
               "running": false, "running_stamp": 0})
    );
    let state = h.result("get_state", json!({}));
    assert_eq!(state["marking"]["places"]["Inbox"]["count"], 2, "rebuilt");
    assert_eq!(state["transitions"]["Fail"]["switched_on"], true, "rebuilt");
    assert_eq!(
        state["progress"],
        json!({"counts": {"reserved": 0, "launched": 0, "landed": 0, "failed": 0}, "last_landed": null, "last_progress_at": null}),
        "a reset starts the counts and the progress afresh"
    );

    h.send("fire", json!({"wait": true}));
    let lines = h.send("load", json!({"net": "watcher", "threads": 4}));
    assert_eq!(lines[1]["params"]["generation"], 3);
    assert_eq!(
        lines[2]["result"],
        json!({"status": "loaded", "generation": 3, "marking_stamp": 5,
               "running": false, "running_stamp": 0})
    );
}

// ----- reads ------------------------------------------------------------------

#[test]
fn get_state_has_the_protocol_shape() {
    let mut h = H::loaded("pipeline");
    let s = h.result("get_state", json!({}));
    assert_eq!(s["protocol_version"], 4);
    assert_eq!(s["runtime"], "rust");
    assert_eq!(s["net"], "pipeline");
    assert_eq!(s["running"], false);
    assert!(s["topology"].get("hints").is_none());
    assert_eq!(
        s["topology"]["places"][0],
        json!({"name": "Inbox", "type_name": "u32", "serializable": true, "port": true})
    );
    assert_eq!(
        s["topology"]["transitions"][0],
        json!({"name": "Double", "detail": {"params": ["owner::Limit"]}, "auto_concurrency": 1,
               "per_thread": 1, "priority": 0.0, "runs": "thread", "waits_for_launch": false,
               "real_time_limit": 300.0, "tries": 1, "switched_off_when_failed": false})
    );
    assert_eq!(s["topology"]["tie_break"], "first_declared");
    assert!(s["topology"].get("selector").is_none(), "no selector");
    let transitions = s["topology"]["transitions"].as_array().unwrap();
    assert!(
        transitions
            .iter()
            .all(|t| t["detail"].get("detachable").is_none()),
        "no detail says detachable, one that reads included: {transitions:?}"
    );
    let arcs = s["topology"]["arcs"].as_array().unwrap();
    assert_eq!(
        arcs[0],
        json!({"name": "inbox", "place": "Inbox", "transition": "Double", "direction": "in",
               "does": "take"})
    );
    assert_eq!(
        arcs[1],
        json!({"name": "mid", "place": "Mid", "transition": "Double", "direction": "out",
               "count": 1})
    );
    // `Tally` takes the total and puts a new one back, and reads the notes.
    assert!(arcs.contains(
        &json!({"name": "total", "place": "Total", "transition": "Tally",
                                  "direction": "in", "does": "take"})
    ));
    assert!(arcs.contains(
        &json!({"name": "total", "place": "Total", "transition": "Tally", "direction": "out",
                "count": 1})
    ));
    // `Tally` passes the token it took from `Mid` on to `Done`.
    assert!(arcs.contains(
        &json!({"name": "done", "place": "Done", "transition": "Tally", "direction": "out",
                "count": {"as_many_as": "mid"}, "passes_on": "mid"})
    ));
    assert!(arcs.contains(
        &json!({"name": "notes", "place": "Notes", "transition": "Tally",
                                  "direction": "in", "does": "read"})
    ));
    // Two outputs of a transition function that returns a tuple: each arc
    // by its name, as any output arc is.
    assert!(
        arcs.contains(&json!({"name": "mid", "place": "Mid", "transition": "Odd",
                                  "direction": "out", "count": 1}))
    );
    assert!(arcs.contains(
        &json!({"name": "done", "place": "Done", "transition": "Odd", "direction": "out",
                "count": 1})
    ));

    assert_eq!(
        s["transitions"]["Double"],
        json!({"switched_on": true, "enabled": true, "enabling_degree": 1,
               "waiting_for_free_token": false, "firable": true, "waiting_for_thread": false,
               "reserved": [], "in_flight": [], "between_tries": [],
               "counts": {"reserved": 0, "launched": 0, "landed": 0, "failed": 0},
               "priority": 0.0})
    );
    assert_eq!(
        s["transitions"]["Odd"],
        json!({"switched_on": true, "enabled": false, "enabling_degree": 0,
               "waiting_for_free_token": false, "firable": false, "waiting_for_thread": false,
               "reserved": [], "in_flight": [], "between_tries": [],
               "counts": {"reserved": 0, "launched": 0, "landed": 0, "failed": 0}}),
        "with no binding, no priority: its function is not asked"
    );
    assert_eq!(
        s["marking"]["places"]["Inbox"],
        json!({"count": 2, "tokens": [{"id": "0", "label": "1"}, {"id": "1", "label": "2"}]})
    );
    assert_eq!(
        s["progress"],
        json!({"counts": {"reserved": 0, "launched": 0, "landed": 0, "failed": 0}, "last_landed": null, "last_progress_at": null})
    );
    assert_eq!(s["abandoned"], json!([]), "no function abandoned");
    assert_eq!(
        s["threads"],
        json!({"limit": 4, "in_use": []}),
        "the threads `load` stated, none in use"
    );
}

/// `Tickets -Serve(surveys Notices, empties Bin)-> Served`: a transition
/// whose two zero-or-more arcs read places that start empty.
/// The three it reads are its ports, where the test injects.
fn desk(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let tickets = b.place::<u32>("Tickets");
    let notices = b.place::<String>("Notices");
    let bin = b.place::<u32>("Bin");
    let served = b.place::<usize>("Served");
    b.serializable(tickets);
    b.serializable(notices);
    b.serializable(bin);
    b.port(tickets);
    b.port(notices);
    b.port(bin);
    b.transition(
        "Serve",
        (
            TakeArc::new(tickets).named("tickets"),
            SurveyArc::new(notices).named("notices"),
            ResetArc::new(bin).named("bin"),
        ),
        (served.named("served"),),
        |_: Lent<u32>, read: Vec<&String>, taken: Vec<Lent<u32>>| (read.len() + taken.len(),),
    );
    Ok(b.build()?)
}

/// A survey and a reset arc go out as what they do with a count of `"all"`
/// and a least of 0 (PROTOCOL.md §5.1), with no `filter`; neither holds
/// `Serve` back on an empty place, and a firing lists what the reset arc
/// took, nothing from an empty place, and nothing the survey read. The
/// survey holds a share of each notice in the firing, so `Serve` runs off
/// the owner's thread as every outer transition function does.
#[test]
fn reset_and_survey_arcs_go_out_as_they_are_declared() {
    let mut h = H::over(vec![NetEntry::new("desk", desk)]);
    h.result("load", json!({"net": "desk", "threads": 4}));
    let s = h.result("get_state", json!({}));
    let arcs = s["topology"]["arcs"].as_array().unwrap();
    assert_eq!(
        arcs[..3],
        [
            json!({"name": "tickets", "place": "Tickets", "transition": "Serve",
                   "direction": "in", "does": "take"}),
            json!({"name": "notices", "place": "Notices", "transition": "Serve",
                   "direction": "in", "does": "read", "list_of": "all", "at_least": 0}),
            json!({"name": "bin", "place": "Bin", "transition": "Serve",
                   "direction": "in", "does": "take", "list_of": "all", "at_least": 0}),
        ]
    );

    let lines = h.send("inject", json!({"place": "Tickets", "token": 1}));
    assert_eq!(
        find(&lines, "enabled")["transitions"],
        json!({"Serve": degree(1, false)}),
        "an empty Notices and an empty Bin hold nothing back"
    );
    let ticket = lines.last().unwrap()["result"]["id"].clone();
    // Each firing is told as `launched`, which names what was taken, then
    // `landed`. The launch takes the one ticket, so `Serve` is no longer
    // enabled from the launch on, and the landing frees only its thread.
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "landed", "enabled", "#4"]
    );
    assert_eq!(
        (
            &lines[3]["params"]["transitions"],
            &lines[3]["params"]["threads"]
        ),
        (&json!({}), &json!({"limit": 4, "in_use": []}))
    );
    assert_eq!(
        find(&lines, "launched")["tokens"],
        json!([{"arc": "tickets", "place": "Tickets", "id": ticket, "does": "take"}]),
        "an empty survey and an empty reset arc list nothing"
    );

    let notice = h.result(
        "inject",
        json!({"place": "Notices", "token": "closing early"}),
    )["id"]
        .clone();
    let bin = h.result("inject", json!({"place": "Bin", "token": 7}))["id"].clone();
    let ticket = h.result("inject", json!({"place": "Tickets", "token": 2}))["id"].clone();
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        find(&lines, "launched")["tokens"],
        json!([
            {"arc": "tickets", "place": "Tickets", "id": ticket, "does": "take"},
            {"arc": "notices", "place": "Notices", "id": notice, "does": "read"},
            {"arc": "bin", "place": "Bin", "id": bin, "does": "take"},
        ]),
        "the notice was only read"
    );
    let s = h.result("get_state", json!({}));
    assert_eq!(s["marking"]["places"]["Notices"]["count"], 1);
    assert_eq!(s["marking"]["places"]["Bin"]["count"], 0);
}

/// A dancer, and whether a lady or a gentleman.
#[derive(Debug, Clone, PartialEq)]
struct Dancer {
    name: &'static str,
    role: &'static str,
}

/// A lady and a gentleman, bound to their arcs by name.
#[derive(Inputs)]
struct Couple<'a> {
    lady: Lent<'a, Dancer>,
    gentleman: Lent<'a, Dancer>,
}

/// The places of [`hall`], and its builder.
struct Hall {
    b: NetBuilder,
    floor: PlaceRef<Dancer>,
    radicals: PlaceRef<u32>,
    ledger: PlaceRef<u32>,
    clock: PlaceRef<u32>,
    band: PlaceRef<String>,
    out: PlaceRef<String>,
}

/// A floor keyed by role with a gentleman at its front, so that a keyed
/// take of a lady passes over him; radicals 1 to 4; a ledger, a clock and a
/// band for the arcs that consume nothing; and `Out`. The case declares
/// its one transition, `T`.
fn hall() -> Hall {
    let mut b = NetBuilder::new();
    let floor = b.place::<Dancer>("Floor");
    let radicals = b.place::<u32>("Radicals");
    let ledger = b.place::<u32>("Ledger");
    let clock = b.place::<u32>("Clock");
    let band = b.place::<String>("Band");
    let out = b.place::<String>("Out");
    b.key(floor, "role", |d: &Dancer| d.role);
    b.seed(
        floor,
        [
            ("Ben", "gentleman"),
            ("Ada", "lady"),
            ("Dan", "gentleman"),
            ("Cleo", "lady"),
        ]
        .map(|(name, role)| Dancer { name, role }),
    );
    b.seed(radicals, 1..=4);
    b.seed(ledger, [0]);
    b.seed(clock, [9]);
    b.seed(band, ["waltz".to_owned()]);
    Hall {
        b,
        floor,
        radicals,
        ledger,
        clock,
        band,
        out,
    }
}

fn role(name: &str) -> Filter {
    Filter::equal("role", name)
}

fn couple(a: Lent<Dancer>, c: Lent<Dancer>) -> (String,) {
    (format!("{} and {}", a.name, c.name),)
}

/// One case of the order: its net, its transition's consuming arcs as
/// `(name, the role a filter names)` in the order declared, and the tokens
/// a firing takes or reads, arc by arc, each as `(arc, place, its place in
/// the seed, what the arc does)`.
struct Order {
    case: &'static str,
    net: fn(&Params) -> Result<Net, LoadError>,
    arcs: &'static [(&'static str, Option<&'static str>)],
    tokens: &'static [(&'static str, &'static str, usize, &'static str)],
}

const LADY_THEN_GENTLEMAN: &[(&str, Option<&str>)] =
    &[("floor", Some("lady")), ("floor_2", Some("gentleman"))];

/// A reader may rely on the order of a topology's arcs (PROTOCOL.md §5.1):
/// the same on every read, after a reset and in a net
/// built afresh, and a transition's input arcs in the order its firing's
/// `launched` names their tokens, and its `failed` the ones it puts back,
/// through the awkward cases: a
/// keyed take after a plain one and before it, a struct of arcs whose
/// literal names its fields in another order, three takes, a failed firing
/// that puts its tokens back, and arcs that consume nothing declared
/// between the takes.
#[test]
fn a_transitions_consuming_arcs_name_their_tokens_in_the_order_the_topology_lists_them() {
    let cases = [
        Order {
            case: "a plain take before a keyed take",
            net: |_| {
                let mut h = hall();
                let arcs = (
                    TakeArc::new(h.floor).named("floor"),
                    TakeArc::new(h.floor).filter(role("lady")).named("floor_2"),
                );
                h.b.transition("T", arcs, (h.out.named("out"),), couple);
                Ok(h.b.build()?)
            },
            arcs: &[("floor", None), ("floor_2", Some("lady"))],
            tokens: &[
                ("floor", "Floor", 0, "take"),
                ("floor_2", "Floor", 1, "take"),
            ],
        },
        Order {
            case: "a keyed take before a plain take",
            net: |_| {
                let mut h = hall();
                let arcs = (
                    TakeArc::new(h.floor).filter(role("lady")).named("floor"),
                    TakeArc::new(h.floor).named("floor_2"),
                );
                h.b.transition("T", arcs, (h.out.named("out"),), couple);
                Ok(h.b.build()?)
            },
            arcs: &[("floor", Some("lady")), ("floor_2", None)],
            tokens: &[
                ("floor", "Floor", 1, "take"),
                ("floor_2", "Floor", 0, "take"),
            ],
        },
        Order {
            case: "a struct of arcs written in another order than its fields",
            net: |_| {
                let mut h = hall();
                let arcs = (CoupleArcs {
                    gentleman: TakeArc::new(h.floor).filter(role("gentleman")),
                    lady: TakeArc::new(h.floor).filter(role("lady")),
                },);
                h.b.transition("T", arcs, (h.out.named("out"),), |c: Couple<'_>| {
                    (format!("{} and {}", c.lady.name, c.gentleman.name),)
                });
                Ok(h.b.build()?)
            },
            arcs: &[("lady", Some("lady")), ("gentleman", Some("gentleman"))],
            tokens: &[
                ("lady", "Floor", 1, "take"),
                ("gentleman", "Floor", 0, "take"),
            ],
        },
        Order {
            case: "three plain takes",
            net: |_| {
                let mut h = hall();
                let r = h.radicals;
                h.b.transition(
                    "T",
                    (
                        TakeArc::new(r).named("r"),
                        TakeArc::new(r).named("r_2"),
                        TakeArc::new(r).named("r_3"),
                    ),
                    (h.out.named("out"),),
                    |a: Lent<u32>, b: Lent<u32>, c: Lent<u32>| (format!("{a}-{b}-{c}"),),
                );
                Ok(h.b.build()?)
            },
            arcs: &[("r", None), ("r_2", None), ("r_3", None)],
            tokens: &[
                ("r", "Radicals", 0, "take"),
                ("r_2", "Radicals", 1, "take"),
                ("r_3", "Radicals", 2, "take"),
            ],
        },
        Order {
            case: "a failed firing that puts its tokens back",
            net: |_| {
                let mut h = hall();
                let arcs = (
                    TakeArc::new(h.floor).filter(role("lady")).named("floor"),
                    TakeArc::new(h.floor)
                        .filter(role("gentleman"))
                        .named("floor_2"),
                );
                h.b.transition(
                    "T",
                    arcs,
                    (h.out.named("out"),),
                    |_: Lent<Dancer>, _: Lent<Dancer>| Err::<(String,), _>(Refused),
                );
                Ok(h.b.build()?)
            },
            arcs: LADY_THEN_GENTLEMAN,
            tokens: &[
                ("floor", "Floor", 1, "take"),
                ("floor_2", "Floor", 0, "take"),
            ],
        },
        Order {
            case: "arcs that consume nothing declared between the takes",
            net: |_| {
                let mut h = hall();
                let arcs = (
                    TakeArc::new(h.floor).filter(role("lady")).named("floor"),
                    SurveyArc::new(h.ledger).named("ledger"),
                    ReadArc::new(h.clock).named("clock"),
                    ReadArc::new(h.band).named("band"),
                    TakeArc::new(h.floor)
                        .filter(role("gentleman"))
                        .named("floor_2"),
                );
                h.b.transition(
                    "T",
                    arcs,
                    (h.out.named("out"),),
                    |l: Lent<Dancer>, _: Vec<&u32>, hour: &u32, tune: &String, g: Lent<Dancer>| {
                        (format!("{} and {} at {hour} to {tune}", l.name, g.name),)
                    },
                );
                Ok(h.b.build()?)
            },
            arcs: LADY_THEN_GENTLEMAN,
            tokens: &[
                ("floor", "Floor", 1, "take"),
                ("ledger", "Ledger", 0, "read"),
                ("clock", "Clock", 0, "read"),
                ("band", "Band", 0, "read"),
                ("floor_2", "Floor", 0, "take"),
            ],
        },
    ];
    for order in cases {
        let case = order.case;
        let loaded = || {
            let mut h = H::over(vec![NetEntry::new("hall", order.net)]);
            h.result("load", json!({"net": "hall", "threads": 4}));
            h
        };
        let mut h = loaded();
        let before = h.result("get_state", json!({}));
        let arcs = before["topology"]["arcs"].clone();
        let declared: Vec<(&str, Option<&str>)> = arcs
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["direction"] == "in" && e["does"] == "take")
            .map(|e| {
                let role = e["filter"]["value"].as_str();
                (e["name"].as_str().unwrap(), role)
            })
            .collect();
        assert_eq!(
            declared, order.arcs,
            "{case}: the consuming arcs, as declared"
        );

        let id =
            |place: &str, at: usize| before["marking"]["places"][place]["tokens"][at]["id"].clone();
        let tokens: Vec<Value> = order
            .tokens
            .iter()
            .map(|&(arc, place, at, does)| {
                json!({"arc": arc, "place": place, "id": id(place, at), "does": does})
            })
            .collect();
        let taken: Vec<Value> = order
            .tokens
            .iter()
            .filter(|&&(.., does)| does == "take")
            .map(|&(arc, place, at, _)| json!({"arc": arc, "place": place, "id": id(place, at)}))
            .collect();
        let lines = h.send("fire", json!({"wait": true}));
        let told: Vec<&Value> = lines
            .iter()
            .filter(|line| ["launched", "failed"].contains(&line["method"].as_str().unwrap_or("")))
            .collect();
        let fails = case.starts_with("a failed");
        assert_eq!(told.len(), if fails { 2 } else { 1 }, "{case}: {lines:#?}");
        assert_eq!(
            find(&lines, "launched")["tokens"],
            json!(tokens),
            "{case}: {lines:#?}"
        );
        if fails {
            let failed = find(&lines, "failed");
            assert_eq!(failed["put_back"], json!(taken), "{case}: {failed}");
            assert_eq!(failed["kind"], "transition_function", "{case}: {failed}");
        }

        let read = |h: &mut H| h.result("get_state", json!({}))["topology"]["arcs"].clone();
        assert_eq!(read(&mut h), arcs, "{case}: the next read");
        h.result("reset", json!({}));
        assert_eq!(read(&mut h), arcs, "{case}: after a reset");
        assert_eq!(read(&mut loaded()), arcs, "{case}: built afresh");
    }
}

#[test]
fn a_label_is_cut_at_1000_characters() {
    let mut h = H::loaded("pipeline");
    let s = h.result("get_state", json!({}));
    let label = s["marking"]["places"]["Notes"]["tokens"][0]["label"]
        .as_str()
        .unwrap();
    assert_eq!(label.chars().count(), 1000, "the cap includes the marker");
    assert!(label.starts_with("\"zzz"));
    assert!(label.ends_with("z..."));
    // get_token's text is the whole thing.
    let id = s["marking"]["places"]["Notes"]["tokens"][0]["id"].clone();
    let t = h.result("get_token", json!({ "id": id }));
    assert_eq!(t["kind"], "text");
    assert_eq!(t["text"].as_str().unwrap().chars().count(), 1502);
}

#[test]
fn get_state_caps_tokens_but_not_counts() {
    let mut h = H::loaded("pipeline");
    let s = h.result("get_state", json!({"token_limit": 1}));
    assert_eq!(s["marking"]["places"]["Inbox"]["count"], 2);
    assert_eq!(
        s["marking"]["places"]["Inbox"]["tokens"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let s = h.result("get_state", json!({"token_limit": 0}));
    assert_eq!(
        s["marking"]["places"]["Inbox"]["tokens"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "clamped to 1"
    );
    assert_eq!(
        h.error("get_state", json!({"token_limit": "lots"})),
        "invalid_params"
    );
}

#[test]
fn get_place_tokens_pages() {
    let mut h = H::loaded("pipeline");
    let p = h.result(
        "get_place_tokens",
        json!({"place": "Inbox", "offset": 1, "limit": 5}),
    );
    assert_eq!(
        p,
        json!({"place": "Inbox", "marking_stamp": 0, "count": 2, "offset": 1, "limit": 5,
               "tokens": [{"id": "1", "label": "2"}], "has_more": false,
               "running": false, "running_stamp": 0})
    );
    let p = h.result("get_place_tokens", json!({"place": "Inbox", "limit": 1}));
    assert_eq!(
        (p["offset"].clone(), p["has_more"].clone()),
        (json!(0), json!(true))
    );
    let p = h.result("get_place_tokens", json!({"place": "Inbox", "limit": 5000}));
    assert_eq!(p["limit"], 1000);
    assert_eq!(
        h.error("get_place_tokens", json!({"place": "Nope"})),
        "unknown_place"
    );
    assert_eq!(h.error("get_place_tokens", json!({})), "invalid_params");
}

#[test]
fn get_token_as_json_or_text() {
    let mut h = H::loaded("pipeline");
    let t = h.result("get_token", json!({"id": "1"}));
    assert_eq!(
        t,
        json!({"id": "1", "place": "Inbox", "type_name": "u32", "kind": "json", "marking_stamp": 0, "value": 2,
               "running": false, "running_stamp": 0})
    );
    let t = h.result("get_token", json!({"id": "2"}));
    assert_eq!(
        t,
        json!({"id": "2", "place": "Total", "type_name": "u64", "kind": "text", "marking_stamp": 0, "text": "0",
               "running": false, "running_stamp": 0})
    );
    assert_eq!(h.error("get_token", json!({"id": "99"})), "unknown_token");
    assert_eq!(h.error("get_token", json!({"id": "x"})), "unknown_token");
    assert_eq!(h.error("get_token", json!({})), "invalid_params");
}

/// `Readings`, a serializable place of `f64` holding 2.5, NaN, infinity and
/// minus infinity.
fn gauges(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let readings = b.place::<f64>("Readings");
    b.serializable(readings);
    b.exposed();
    b.seed(readings, [2.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY]);
    Ok(b.build()?)
}

#[test]
fn a_token_that_is_a_nan_or_an_infinity_is_its_text_in_json() {
    let mut h = H::over(vec![NetEntry::new("gauges", gauges)]);
    h.send("load", json!({"net": "gauges", "threads": 4}));
    let t = h.result("get_token", json!({"id": "0"}));
    assert_eq!(t["kind"], "json");
    assert_eq!(t["value"], 2.5);
    for (id, text) in [("1", "NaN"), ("2", "Infinity"), ("3", "-Infinity")] {
        let t = h.result("get_token", json!({ "id": id }));
        assert_eq!(
            t,
            json!({"id": id, "place": "Readings", "type_name": "f64", "kind": "json", "marking_stamp": 0, "value": text,
                   "running": false, "running_stamp": 0})
        );
    }
    let found = h.result("query", json!({}));
    let json: Vec<Option<&Value>> = found["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|found| found.get("json"))
        .collect();
    let texts = ["NaN", "Infinity", "-Infinity"].map(|text| json!(text));
    let [nan, infinity, below] = &texts;
    assert_eq!(
        json,
        [Some(&json!(2.5)), Some(nan), Some(infinity), Some(below)]
    );

    // An inject reads the three texts as the numbers, and no other.
    for text in &texts {
        h.result("inject", json!({"place": "Readings", "token": text}));
    }
    assert_eq!(
        h.error("inject", json!({"place": "Readings", "token": "nan"})),
        "invalid_token"
    );
    let listed = h.result("get_place_tokens", json!({"place": "Readings"}));
    let labels: Vec<&Value> = listed["tokens"].as_array().unwrap()[4..]
        .iter()
        .map(|token| &token["label"])
        .collect();
    assert_eq!(labels, ["NaN", "inf", "-inf"], "the numbers, not texts");
}

// ----- the firing cycle ------------------------------------------------------

/// The net's choice, waited for: `launched` and `landed` before the
/// answer, which names the firing with its end.
#[test]
fn a_fire_that_waits_reports_launched_and_landed_before_its_answer() {
    let mut h = H::loaded("pipeline");
    let mut lines = h.send("fire", json!({"wait": true}));
    // The launch puts `Double` in flight, so the enabled set changes at the
    // launch and again at the landing, and each change is told.
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "landed", "enabled", "#2"]
    );
    launched_at(&mut lines[0]["params"]);
    assert_eq!(
        lines[0]["params"],
        json!({"firing": 1, "transition": "Double",
               "tokens": [{"arc": "inbox", "place": "Inbox", "id": "0", "does": "take"}],
               "marking_stamp": 1, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[1]["params"],
        json!({"transitions": {"Double": degree(0, false)},
               "threads": {"limit": 4, "in_use": [[1, 1]]},
               "marking_stamp": 1, "running": false, "running_stamp": 0})
    );
    assert!(took(&mut lines[2]["params"]) >= 0.0);
    assert_eq!(
        lines[2]["params"],
        json!({"firing": 1, "transition": "Double",
               "produced": [{"arc": "mid", "place": "Mid", "id": "4", "label": "2"}],
               "marking_stamp": 2, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[3]["params"],
        json!({"transitions": {"Double": degree(1, false), "Tally": degree(1, false)},
               "threads": {"limit": 4, "in_use": []},
               "marking_stamp": 2, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[4]["result"],
        json!({"firings": [{"firing": 1, "transition": "Double", "status": "landed",
                            "produced": [{"arc": "mid", "place": "Mid", "id": "4", "label": "2"}]}],
               "marking_stamp": 2, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        *h.status.lock().unwrap(),
        InFlightNow::default(),
        "nothing in flight once it landed"
    );
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(lines[0]["params"]["firing"], 2, "the next firing");
    assert_eq!(answered(&lines)["firing"], 2);
}

/// A firing's id is counted per net and never used twice in it: the
/// count goes on through a reset, which rebuilds the net, and a load builds
/// a new net, which counts from 1. A log entry carries it.
#[test]
fn a_firing_id_goes_on_through_a_reset_and_starts_anew_at_a_load() {
    let mut h = H::loaded("pipeline");
    let firing = |lines: &[Value]| answered(lines)["firing"].clone();
    assert_eq!(firing(&h.send("fire", json!({"wait": true}))), 1);
    assert_eq!(firing(&h.send("fire", json!({"wait": true}))), 2);
    h.send("reset", json!({}));
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(lines[0]["params"]["firing"], 3, "launched");
    assert_eq!(find(&lines, "landed")["firing"], 3);
    assert_eq!(firing(&lines), 3);
    let log = h.result("get_log", json!({}));
    let ids: Vec<&Value> = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| &entry["firing"])
        .collect();
    assert_eq!(ids, [&json!(3)], "the reset emptied the log");

    h.send("load", json!({"net": "pipeline", "threads": 4}));
    assert_eq!(
        firing(&h.send("fire", json!({"wait": true}))),
        1,
        "a new net"
    );
}

#[test]
fn a_fire_with_nothing_enabled_fires_nothing() {
    let mut h = H::loaded("watcher");
    for wait in [true, false] {
        let lines = h.send("fire", json!({ "wait": wait }));
        assert_eq!(
            lines,
            [json!({"id": h.next.to_string(),
                    "result": {"firings": [], "marking_stamp": 0,
                    "running": false, "running_stamp": 0}})]
        );
    }
}

/// A transition function that reads runs off the owner's thread as every
/// outer function does: `launched`, and the answer at launch while the
/// function is held, then `landed` once it returns.
#[test]
fn a_reading_firing_is_launched_and_landed_as_any_other() {
    let gate = Gate::new();
    let mut h = H::held_at("bumper", &gate);
    let mut lines = h.send("fire", json!({}));
    assert_eq!(tags(&lines), ["launched", "enabled", "#2"]);
    gate.arrivals(1);
    launched_at(&mut lines[0]["params"]);
    // The tick and the counter are taken; the increment is read.
    assert_eq!(
        lines[0]["params"],
        json!({"firing": 1, "transition": "Bump", "tokens": [
                   {"arc": "ticks", "place": "Ticks", "id": "0", "does": "take"},
                   {"arc": "counter", "place": "Counter", "id": "3", "does": "take"},
                   {"arc": "increment", "place": "Increment", "id": "4", "does": "read"}],
               "marking_stamp": 1, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[1]["params"],
        json!({"transitions": {"Bump": degree(0, false)},
               "threads": {"limit": 4, "in_use": [[1, 1]]},
               "marking_stamp": 1, "running": false, "running_stamp": 0}),
        "the counter is out, and the function uses a thread"
    );
    assert_eq!(
        lines[2]["result"],
        json!({"firings": [{"firing": 1, "transition": "Bump"}],
               "marking_stamp": 1, "running": false, "running_stamp": 0}),
        "answered at launch, with no end yet"
    );
    let mut lines = h.let_go(&gate, 1);
    assert_eq!(tags(&lines), ["landed", "enabled"]);
    assert!(took(&mut lines[0]["params"]) >= 0.0);
    // A new counter, 1, put back under a new id.
    assert_eq!(
        lines[0]["params"],
        json!({"firing": 1, "transition": "Bump",
               "produced": [{"arc": "counter", "place": "Counter", "id": "5", "label": "1"}],
               "marking_stamp": 2, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[1]["params"],
        json!({"transitions": {"Bump": degree(1, false)},
               "threads": {"limit": 4, "in_use": []},
               "marking_stamp": 2, "running": false, "running_stamp": 0})
    );
}

/// What the status cell held each time a transition function looked at it,
/// in order.
type Sightings = Arc<Mutex<Vec<InFlightNow>>>;

/// The firing in flight longest, as `seen` names it: its transition, and
/// its net's address for a net inside.
fn longest(seen: &InFlightNow) -> Option<(String, Option<InnerAddress>)> {
    seen.longest
        .as_ref()
        .map(|longest| (longest.transition.clone(), longest.address.clone()))
}

/// A transition function's look at the status cell, written in `seen`.
fn look(status: &StatusCell, seen: &Sightings) -> impl Fn() + Clone + Send + Sync + 'static {
    let (status, seen) = (Arc::clone(status), Arc::clone(seen));
    move || seen.lock().unwrap().push(status.lock().unwrap().clone())
}

/// One thing to do, `Todo -<transition>-> Done`, whose transition function
/// looks at the status cell and, when `fails`, then fails.
fn chore(transition: &str, look: impl Fn() + Send + Sync + 'static, fails: bool) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.seed(todo, [1]);
    b.transition(
        transition,
        (TakeArc::new(todo).named("todo"),),
        (done.named("done"),),
        move |n: Lent<u32>| -> Result<(u32,), Refused> {
            look();
            if fails { Err(Refused) } else { Ok((*n,)) }
        },
    );
    b.build().expect("a chore")
}

/// The `watched` net, whose every transition function looks at the status
/// cell: `Work` in the net on the `Desk`, `Climb` in the subnet `Level`,
/// `Stow` in the subnet `Hold` of the ship on the `Quay`, all inner first,
/// and the outer `Tally`, which reads `Count` through a read arc and looks
/// once it has passed `gate`. With `fails`, `Work` fails.
///
/// A function of a net inside runs within the call that fires it, which
/// names it before it starts; `Tally` runs on its own thread, named once
/// its launch has been handled, so it waits at the gate to look after that.
fn watched(status: &StatusCell, seen: &Sightings, fails: bool, gate: &Gate) -> NetEntry {
    let look = look(status, seen);
    let gate = gate.clone();
    NetEntry::new("watched", move |_: &Params| {
        let mut b = NetBuilder::new();
        b.subnet_place("Hold", chore("Stow", look.clone(), false));
        let ship = b.build()?;
        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        b.subnet_place("Level", chore("Climb", look.clone(), false));
        let quay = b.place_nested::<Net>("Quay");
        let inbox = b.place::<u32>("Inbox");
        let count = b.place::<u64>("Count");
        b.seed(desk, [chore("Work", look.clone(), fails)]);
        b.seed(quay, [ship]);
        b.seed(inbox, [1]);
        b.seed(count, [0]);
        let (look, gate) = (look.clone(), gate.clone());
        b.transition(
            "Tally",
            (
                TakeArc::new(inbox).named("inbox"),
                ReadArc::new(count).named("count"),
            ),
            (),
            move |_: Lent<u32>, _: &u64| {
                gate.pass();
                look();
            },
        );
        Ok(b.build()?)
    })
}

#[test]
fn the_status_names_a_transition_function_in_an_inner_net_with_its_address_while_it_runs() {
    let status = StatusCell::default();
    let seen = Sightings::default();
    let gate = Gate::new();
    let mut h = H::watched(
        vec![watched(&status, &seen, false, &gate)],
        Arc::clone(&status),
    );
    h.load("watched");

    for (n, transition) in ["Work", "Climb", "Stow"].into_iter().enumerate() {
        let lines = h.send("fire", json!({"wait": true}));
        // The transition function ran on a thread of its own within the
        // fire, which landed it. Its thread tells of the return after
        // handing over its result, which may be after the fire answered:
        // waited for here, so that the next return heard is Tally's.
        h.wakes.take(1);
        let fired = answered(&lines);
        assert_eq!(fired["transition"], transition);
        let sightings = seen.lock().unwrap().clone();
        assert_eq!(sightings.len(), n + 1, "one look per function");
        assert_eq!(
            (sightings[n].in_flight, sightings[n].abandoned),
            (1, 0),
            "its own firing, counted in the tree"
        );
        let (name, address) = longest(&sightings[n]).expect("a function runs");
        assert_eq!(name, transition);
        // The address the answer gives the same firing.
        let address = address.expect("a function inside has an address");
        assert_eq!(serde_json::to_value(&address.path).unwrap(), fired["path"]);
        assert_eq!(address.nested_id, fired["nested_id"]);
        assert_eq!(
            *h.status.lock().unwrap(),
            InFlightNow::default(),
            "nothing in flight once {transition} landed"
        );
    }
    // The outer transition function: named from its launch until it lands.
    h.follow = false;
    let lines = h.send("fire", json!({}));
    assert_eq!(answered(&lines)["transition"], "Tally");
    assert!(answered(&lines).get("path").is_none());
    assert_eq!(
        longest(&h.status.lock().unwrap()),
        Some(("Tally".to_owned(), None)),
        "a function of the loaded net has no address"
    );
    h.let_go(&gate, 1);
    let sightings = seen.lock().unwrap().clone();
    assert_eq!(
        longest(&sightings[3]),
        Some(("Tally".to_owned(), None)),
        "the function sees itself named"
    );
    assert_eq!(
        *h.status.lock().unwrap(),
        InFlightNow::default(),
        "nothing in flight once Tally landed"
    );
    let paths: Vec<Value> = h.result("get_log", json!({}))["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].clone())
        .collect();
    assert_eq!(paths[1], json!([{"place": "Level"}]));
    assert_eq!(paths[2][1], json!({"place": "Hold"}));
    assert_eq!(paths[2][0]["place"], "Quay");
}

#[test]
fn the_status_names_each_inner_transition_function_of_a_run_and_is_clear_after_a_failure() {
    let status = StatusCell::default();
    let seen = Sightings::default();
    let gate = Gate::new();
    let mut h = H::watched(
        vec![watched(&status, &seen, false, &gate)],
        Arc::clone(&status),
    );
    h.load("watched");
    h.follow = false;
    let lines = h.send("start", json!({}));
    assert_eq!(
        firings_launched(&lines),
        ["inside/Work", "inside/Climb", "inside/Stow", "Tally"],
        "the run's turns, inner first, up to Tally, held"
    );
    // Each inner transition function ran on a thread of its own within its
    // turn, which landed it. Their returns are told after, and are waited
    // for here, so that the next return heard is Tally's.
    h.wakes.take(3);
    let lines = h.let_go(&gate, 1);
    assert_eq!(tags(&lines).last().unwrap(), "execution_stopped");
    let names: Vec<(String, bool)> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|sighting| {
            let (name, address) = longest(sighting).expect("a function runs");
            (name, address.is_some())
        })
        .collect();
    let inside = |name: &str| (name.to_owned(), true);
    assert_eq!(
        names,
        [
            inside("Work"),
            inside("Climb"),
            inside("Stow"),
            ("Tally".into(), false)
        ]
    );
    assert_eq!(*h.status.lock().unwrap(), InFlightNow::default());

    // A transition function that fails lands too, and the status is
    // cleared.
    let status = StatusCell::default();
    let seen = Sightings::default();
    let mut h = H::watched(
        vec![watched(&status, &seen, true, &gate)],
        Arc::clone(&status),
    );
    h.load("watched");
    let lines = h.send("fire", json!({"wait": true}));
    let fired = answered(&lines);
    assert_eq!(fired["status"], "failed");
    let (name, address) = longest(&seen.lock().unwrap()[0]).expect("Work runs");
    assert_eq!(name, "Work");
    let address = address.expect("in the desk's net");
    assert_eq!(serde_json::to_value(&address.path).unwrap(), fired["path"]);
    assert_eq!(
        *h.status.lock().unwrap(),
        InFlightNow::default(),
        "nothing in flight once Work failed"
    );
}

/// A `load` of a net that has no transition of the name lists the function
/// the old net abandoned all the same, under its old transition's name and
/// its generation, refuses to launch while it runs, counts it in the
/// threads in use, and tells its return with that generation, which frees
/// its share.
#[test]
fn a_load_of_another_net_lists_the_old_function_and_tells_its_return() {
    let gate = Gate::new();
    let mut h = H::held_at("pipeline", &gate);
    assert_eq!(
        tags(&h.send("fire", json!({}))),
        ["launched", "enabled", "#2"]
    );
    gate.arrivals(1);
    let lines = h.send("load", json!({"net": "bumper", "threads": 4}));
    let failed = lines
        .iter()
        .find(|line| line["method"] == "failed")
        .unwrap_or_else(|| panic!("Double is cancelled: {lines:#?}"));
    assert_eq!(failed["params"]["abandoned"], true, "{failed}");
    let state = h.result("get_state", json!({}));
    assert!(
        state["transitions"].get("Double").is_none(),
        "bumper has no Double"
    );
    let mut abandoned = state["abandoned"].clone();
    abandoned[0]["launched_at"] = json!("<time>");
    assert_eq!(
        abandoned,
        json!([{"firing": 1, "transition": "Double", "generation": 1, "kind": "cancelled",
                "launched_at": "<time>"}])
    );
    assert_eq!(state["threads"], json!({"limit": 4, "in_use": [[1, 1]]}));
    assert_eq!(h.error("fire", json!({})), "function_still_running");

    let lines = h.let_one(&gate);
    assert_eq!(tags(&lines), ["function_returned", "enabled"], "{lines:#?}");
    assert_eq!(
        lines[1]["params"]["threads"],
        json!({"limit": 4, "in_use": []})
    );
    assert_eq!(
        (
            &lines[0]["params"]["firing"],
            &lines[0]["params"]["transition"],
            &lines[0]["params"]["generation"]
        ),
        (&json!(1), &json!("Double"), &json!(1))
    );
    assert_eq!(h.result("get_state", json!({}))["abandoned"], json!([]));
}

/// Every request is handled when it arrives, a transition function running
/// or not: the reads see the marking as it stands, with the function's
/// token taken, and a switch and a second firing are answered at once too.
#[test]
fn every_request_is_answered_while_a_transition_function_runs() {
    let gate = Gate::new();
    let mut h = H::held_at("pipeline", &gate);
    let lines = h.send("fire", json!({})); // #2
    assert_eq!(tags(&lines), ["launched", "enabled", "#2"]);
    gate.arrivals(1);
    assert_eq!(
        longest(&h.status.lock().unwrap()),
        Some(("Double".into(), None)),
        "a function of the loaded net has no inner address"
    );

    let s = h.result("get_state", json!({})); // #3
    assert_eq!(s["transitions"]["Double"]["in_flight"][0]["firing"], 1);
    assert_eq!(s["marking"]["places"]["Inbox"]["count"], 1);
    assert_eq!(tags(&h.send("get_log", json!({}))), ["#4"]);
    assert_eq!(tags(&h.send("get_token", json!({"id": "1"}))), ["#5"]);
    assert_eq!(
        tags(&h.send("get_place_tokens", json!({"place": "Inbox"}))),
        ["#6"]
    );
    let lines = h.send("switch_off", json!({"transition": "Fail"}));
    assert_eq!(tags(&lines), ["switched", "#7"]);
    assert_eq!(stamps(&lines), [2]);
    // Double's one firing at a time is in flight and nothing else can
    // launch: the net's choice is answered at once, with no firing.
    let lines = h.send("fire", json!({}));
    assert_eq!(
        lines,
        [
            json!({"id": "8", "result": {"firings": [], "marking_stamp": 2,
                   "running": false, "running_stamp": 0}})
        ]
    );
    assert_eq!(h.send("describe", json!({})).len(), 1, "#9");

    let lines = h.let_one(&gate);
    assert_eq!(tags(&lines), ["landed", "enabled"]);
    assert_eq!(stamps(&lines), [3, 3]);
    // The next firing launches Double again, on the inbox's other number.
    let lines = h.send("fire", json!({}));
    assert_eq!(tags(&lines), ["launched", "enabled", "#10"]);
    assert_eq!(lines[2]["result"]["firings"][0]["transition"], "Double");
    assert_eq!(lines[2]["result"]["firings"][0]["firing"], 2);
    gate.arrivals(2);
    assert_eq!(tags(&h.let_one(&gate)), ["landed", "enabled"]);
}

/// `reset` and `load` are done at once, a transition function in flight or
/// not: the firing is cancelled, its token put back, and a new generation
/// built; its function, which still runs, keeps every net that replaces the
/// old one from launching until its return is told.
#[test]
fn reset_and_load_cancel_a_firing_in_flight_and_build_anew() {
    let gate = Gate::new();
    let mut h = H::held_at("pipeline", &gate);
    assert_eq!(
        tags(&h.send("fire", json!({}))),
        ["launched", "enabled", "#2"]
    );
    gate.arrivals(1);
    let lines = h.send("reset", json!({}));
    assert_eq!(tags(&lines), ["failed", "enabled", "reloaded", "#3"]);
    assert_eq!(
        lines[0]["params"],
        json!({"firing": 1, "transition": "Double", "kind": "cancelled",
               "error": "the firing was cancelled before it landed", "abandoned": true,
               "put_back": [{"arc": "inbox", "place": "Inbox", "id": "0"}],
               "marking_stamp": 2, "running": false, "running_stamp": 0})
    );
    assert_eq!(lines[3]["result"]["generation"], 2);
    let lines = h.send("load", json!({"net": "pipeline", "threads": 4}));
    assert_eq!(tags(&lines), ["load_progress", "reloaded", "#4"]);
    assert_eq!(lines[2]["result"]["generation"], 3);
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["marking"]["places"]["Inbox"]["count"], 2,
        "built anew"
    );
    assert_eq!(state["transitions"]["Double"]["in_flight"], json!([]));
    let mut abandoned = state["abandoned"].clone();
    assert!(abandoned[0]["launched_at"].is_string(), "{abandoned}");
    abandoned[0]["launched_at"] = json!("<time>");
    assert_eq!(
        abandoned,
        json!([{"firing": 1, "transition": "Double", "generation": 1, "kind": "cancelled",
                "launched_at": "<time>"}])
    );
    assert_eq!(state["threads"], json!({"limit": 4, "in_use": [[1, 1]]}));
    assert_eq!(h.error("fire", json!({})), "function_still_running");

    let lines = h.let_one(&gate);
    assert_eq!(
        lines,
        [
            json!({"method": "function_returned", "params": {
                "firing": 1, "transition": "Double", "generation": 1,
                "marking_stamp": 3, "running": false, "running_stamp": 0}}),
            json!({"method": "enabled", "params": {
                "transitions": {}, "threads": {"limit": 4, "in_use": []},
                "marking_stamp": 3, "running": false, "running_stamp": 0}})
        ],
        "of the first generation, its share free once its return is told"
    );
    let lines = h.send("fire", json!({}));
    assert_eq!(tags(&lines), ["launched", "enabled", "#7"]);
    gate.arrivals(2);
    assert_eq!(tags(&h.let_one(&gate)), ["landed", "enabled"]);
}

#[test]
fn start_runs_to_quiescence_and_stops() {
    let mut h = H::loaded_still("pipeline");
    let lines = h.send("start", json!({}));
    let t = tags(&lines);
    assert_eq!(t[0], "#2", "answered before the run's notifications");
    assert_eq!(
        lines[0]["result"],
        json!({"status": "started", "marking_stamp": 0, "running": true, "running_stamp": 1})
    );
    // The whole run follows its answer: each transition function's return,
    // and each tick the run asks for, fed as they come.
    let all = lines;
    assert_eq!(tags(&all).last().unwrap(), "execution_stopped");
    let last = stamps(&all).into_iter().max().unwrap();
    assert_eq!(
        why::without_why(&all.last().unwrap()["params"]),
        json!({"reason": "no_enabled_transitions", "marking_stamp": last, "running": false, "running_stamp": 2})
    );
    let fired: Vec<_> = all
        .iter()
        .filter(|l| l["method"] == "landed")
        .map(|l| l["params"]["transition"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(fired, ["Double", "Double", "Tally", "Tally"]);
    assert_eq!(
        all.iter()
            .filter(|l| l["method"] == "execution_stopped")
            .count(),
        1
    );
    let s = h.result("get_state", json!({}));
    assert_eq!(s["running"], false);
    assert_eq!(
        s["progress"]["counts"],
        json!({"reserved": 4, "launched": 4, "landed": 4, "failed": 0})
    );
    assert_eq!(s["progress"]["last_landed"], "Tally");
    assert_eq!(landed_by_name(&s), json!({"Double": 2, "Tally": 2}));
    assert_eq!(
        s["progress"]["last_progress_at"],
        "2026-10-03T09:35:02.413Z"
    );
    // Notifications rose by exactly one each.
    let v = stamps(
        &all.into_iter()
            .filter(|l| {
                l.get("method").is_some_and(|m| {
                    !["enabled", "execution_stopped"].contains(&m.as_str().unwrap())
                })
            })
            .collect::<Vec<_>>(),
    );
    assert_eq!(v, (1..=v.len() as u64).collect::<Vec<_>>());
}

/// A run of firings that read launches each once the one before it has
/// landed, as any run does: one firing of its own at a time.
#[test]
fn a_run_of_reading_firings_launches_each_as_the_last_lands() {
    let gate = Gate::new();
    let mut h = H::held_at("bumper", &gate);
    let lines = h.send("start", json!({}));
    assert_eq!(tags(&lines), ["#2", "launched", "enabled"]);
    assert!(
        !h.owner.wants_tick(),
        "a function is out; its landing comes next"
    );
    for _ in 0..2 {
        assert_eq!(
            tags(&h.let_one(&gate)),
            ["landed", "enabled", "launched", "enabled"]
        );
        assert!(!h.owner.wants_tick());
    }
    assert_eq!(
        tags(&h.let_one(&gate)),
        ["landed", "enabled", "execution_stopped"]
    );
    assert!(!h.owner.functions_running(), "no next firing");
}

#[test]
fn stop_is_answered_while_a_transition_function_runs_and_its_firing_lands_normally() {
    let gate = Gate::new();
    let mut h = H::held_at("pipeline", &gate);
    let lines = h.send("start", json!({}));
    assert_eq!(tags(&lines), ["#2", "launched", "enabled"]);
    let lines = h.send("stop", json!({}));
    assert_eq!(
        lines,
        [
            json!({"id": "3", "result": {"status": "stopped", "marking_stamp": 1, "running": false, "running_stamp": 2}})
        ]
    );
    let lines = h.let_go(&gate, 1);
    assert_eq!(tags(&lines), ["landed", "enabled"]);
    assert_eq!(lines[0]["params"]["running"], false);
    assert!(!h.owner.functions_running(), "no next firing");
    assert!(h.tick().is_empty());
}

/// A request a started net refuses, a malformed one too, has its answer
/// and nothing beside it: no notification tells of it, and the net runs on
/// and takes the next.
#[test]
fn a_request_a_started_net_refuses_is_told_in_its_answer_alone() {
    let mut h = H::loaded_still("watcher");
    h.send("start", json!({}));
    for (method, params, code) in [
        (
            "inject",
            json!({"place": "Out", "token": 7}),
            "not_serializable",
        ),
        (
            "inject",
            json!({"place": "Inbox", "token": "x"}),
            "invalid_token",
        ),
        (
            "inject",
            json!({"place": "Nowhere", "token": 7}),
            "unknown_place",
        ),
        ("inject", json!({"token": 7}), "invalid_params"),
        ("explode", json!({}), "unknown_method"),
    ] {
        let lines = h.send(method, params);
        assert_eq!(tags(&lines), [format!("#{}", h.next)], "{lines:#?}");
        assert_eq!(lines[0]["error"]["code"], code);
        assert!(h.tick().is_empty(), "nor later");
    }
    h.send("inject", json!({"place": "Inbox", "token": 7}));
    let s = h.result("get_state", json!({}));
    assert_eq!(s["running"], true);
    assert_eq!(s["marking"]["places"]["Out"]["count"], 1);
}

#[test]
fn a_continuous_net_idles_once_per_spell() {
    let mut h = H::loaded_still("watcher");
    let lines = h.send("start", json!({}));
    assert_eq!(tags(&lines), ["#2", "idle"]);
    assert_eq!(
        lines[1]["params"],
        json!({"idle_since": "2026-10-03T09:35:02.413Z", "marking_stamp": 0, "running": true, "running_stamp": 1})
    );
    assert!(h.tick().is_empty(), "same spell");
    assert!(h.tick().is_empty(), "same spell");

    let lines = h.send("inject", json!({"place": "Inbox", "token": 7}));
    assert_eq!(
        tags(&lines),
        [
            "added", "enabled", "#3", "launched", "enabled", "landed", "enabled", "idle"
        ]
    );
    assert_eq!(
        lines[6]["params"]["threads"],
        json!({"limit": 4, "in_use": []}),
        "the landing frees the function's thread"
    );
    assert_eq!(lines.last().unwrap()["params"]["running"], true);
    assert!(h.tick().is_empty());
    let s = h.result("get_state", json!({}));
    assert_eq!(s["running"], true);
    assert_eq!(s["marking"]["places"]["Out"]["count"], 1);
}

#[test]
fn a_failing_transition_function_stops_a_run() {
    let mut h = H::loaded("pipeline");
    for t in ["Double", "Tally"] {
        h.send("switch_off", json!({ "transition": t }));
    }
    h.send("inject", json!({"place": "Bad", "token": 1}));
    let lines = h.send("start", json!({}));
    assert_eq!(
        tags(&lines),
        [
            "#5",
            "launched",
            "enabled",
            "failed",
            "enabled",
            "execution_stopped"
        ],
    );
    assert_eq!(
        lines[2]["params"]["transitions"],
        json!({"Fail": degree(0, false)})
    );
    assert_eq!(
        lines[3]["params"],
        json!({"firing": 1, "transition": "Fail", "kind": "transition_function", "error": "refused",
               "put_back": [{"arc": "bad", "place": "Bad", "id": "4"}],
               "marking_stamp": 5, "running": true, "running_stamp": 1})
    );
    assert_eq!(
        lines[4]["params"]["transitions"],
        json!({"Fail": degree(1, false)}),
        "the token is back, so the enabled transitions are as they were"
    );
    assert_eq!(
        lines[5]["params"],
        json!({"reason": "transition_failed", "error_type": "error", "message": "refused",
               "marking_stamp": 5, "running": false, "running_stamp": 2})
    );
    let launched = lines[1]["params"]["launched_at"].clone();
    let mut log = h.result("get_log", json!({}));
    assert!(
        took(&mut log["entries"][0]) >= 0.0,
        "timed by the monotonic clock"
    );
    assert_eq!(
        log["entries"][0],
        json!({"seq": 1, "firing": 1, "transition": "Fail",
               "started_at": launched,
               "outcome": "failed", "consumed": [{"arc": "bad", "place": "Bad", "id": "4"}],
               "produced": [], "error": "refused"})
    );
    let s = h.result("get_state", json!({}));
    assert_eq!(
        s["progress"]["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 0, "failed": 1}),
        "a failure is counted as failed, not as landed"
    );
    assert_eq!(
        s["progress"]["last_landed"],
        Value::Null,
        "a failure is not progress"
    );
    assert_eq!(
        s["transitions"]["Fail"]["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 0, "failed": 1})
    );
    assert_eq!(
        s["marking"]["places"]["Bad"]["count"], 1,
        "its token is back"
    );
}

/// `In` holding one token and feeding `T1` to `T4`, whose priority
/// functions answer NaN, infinity, minus infinity and 3.5, each putting
/// into `Out`: the Python runner's `wild-priorities`.
fn wild_priorities(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    for (name, priority) in [
        ("T1", f64::NAN),
        ("T2", f64::INFINITY),
        ("T3", f64::NEG_INFINITY),
        ("T4", 3.5),
    ] {
        b.transition(
            name,
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(Priority::function(
            name.to_lowercase(),
            ("inbox",),
            move |_: &u32| priority,
        ));
    }
    Ok(b.build()?)
}

#[test]
fn nan_and_infinite_priorities_are_left_out_and_a_nan_is_an_error() {
    let mut h = H::over(vec![NetEntry::new("wild-priorities", wild_priorities)]);
    h.send("load", json!({"net": "wild-priorities", "threads": 4}));
    let lines = h.send("get_state", json!({}));
    let transitions = &lines[0]["result"]["transitions"];
    for name in ["T1", "T2", "T3"] {
        assert_eq!(
            transitions[name],
            json!({"switched_on": true, "enabled": true, "enabling_degree": 1,
                   "waiting_for_free_token": false, "firable": false,
                   "waiting_for_thread": false, "reserved": [], "in_flight": [],
                   "between_tries": [],
                   "priority_failed": true,
                   "counts": {"reserved": 0, "launched": 0, "landed": 0, "failed": 0}}),
            "{name}: no priority that is not finite, and no null; not firable, holding nothing \
             back, and its priority told failed"
        );
    }
    assert_eq!(transitions["T4"]["priority"], 3.5);
    assert_eq!(transitions["T4"]["firable"], true);

    // A NaN priority is an error of the net's own code before any launch,
    // never a priority of 0.0 under which T2 would fire.
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(tags(&lines), ["#3"], "nothing fired, nothing told");
    assert_eq!(lines[0]["error"]["code"], "net_function_failed");
    let message = lines[0]["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("\"T1\"") && message.contains("is NaN"),
        "{message}"
    );
    let s = h.result("get_state", json!({}));
    assert_eq!(s["marking"]["places"]["In"]["count"], 1);
    assert_eq!(
        s["progress"]["counts"],
        json!({"reserved": 0, "launched": 0, "landed": 0, "failed": 0}),
        "an error before launch fails no firing"
    );

    // A run stops on it, as on a failed firing, and the runner serves on.
    let lines = h.send("start", json!({}));
    assert_eq!(tags(&lines), ["#5", "execution_stopped"]);
    let stopped = &lines[1]["params"];
    assert_eq!(stopped["reason"], "transition_failed");
    assert_eq!(stopped["error_type"], "selection");
    assert_eq!(stopped["running"], false);
    assert!(stopped["message"].as_str().unwrap().contains("is NaN"));
    let s = h.result("get_state", json!({}));
    assert_eq!(s["running"], false);
    assert_eq!(s["marking"]["places"]["In"]["count"], 1);
}

/// A transition function that panics in the run's own turn stops the run
/// as any failed firing does, `error_type` `"error"`, the panic in its
/// words.
#[test]
fn a_panicking_transition_function_stops_a_run_as_a_failed_firing() {
    let mut h = H::loaded("pipeline");
    for t in ["Double", "Tally"] {
        h.send("switch_off", json!({ "transition": t }));
    }
    h.send("inject", json!({"place": "Panics", "token": 1}));
    let lines = h.send("start", json!({}));
    let stopped = find(&lines, "execution_stopped");
    assert_eq!(stopped["error_type"], "error");
    assert!(stopped["message"].as_str().unwrap().contains("kaboom"));
}

/// The same panic stops a run with the same `error_type` and words
/// whichever call found its firing failed: the run's own turn, or the
/// landing of a firing the program fired while the run's turn was held at
/// a gate.
#[test]
fn a_panic_stops_a_run_alike_whichever_call_finds_its_firing_failed() {
    let stopped = |lines: &[Value]| {
        let stopped = find(lines, "execution_stopped");
        (stopped["error_type"].clone(), stopped["message"].clone())
    };
    // The run's own turn fires `Boom`.
    let mut h = H::loaded("pipeline");
    for t in ["Double", "Tally"] {
        h.send("switch_off", json!({ "transition": t }));
    }
    h.send("inject", json!({"place": "Panics", "token": 1}));
    let own = stopped(&h.send("start", json!({})));

    // The program fires `Boom` while the run's turn, `Double`, is held.
    let gate = Gate::new();
    let mut h = H::held_at("pipeline", &gate);
    let started = h.send("start", json!({}));
    assert_eq!(tags(&started), ["#2", "launched", "enabled"]);
    gate.arrivals(1);
    h.send("inject", json!({"place": "Panics", "token": 1}));
    let fired = h.send("fire", json!({"transition": "Boom"}));
    assert!(
        !tags(&fired).contains(&"execution_stopped".to_owned()),
        "{fired:#?}"
    );
    h.wakes.take(1);
    let other = stopped(&h.feed(Input::Returned));
    assert_eq!(
        own,
        (json!("error"), json!("panicked: kaboom")),
        "the run's own turn"
    );
    assert_eq!(other, own, "a landing of the program's firing");
    h.let_go(&gate, 1);
}

#[test]
fn a_failing_firing_is_answered_with_its_failure() {
    let mut h = H::loaded("pipeline");
    for t in ["Double", "Tally"] {
        h.send("switch_off", json!({ "transition": t }));
    }
    h.send("inject", json!({"place": "Bad", "token": 1}));
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "failed", "enabled", "#5"]
    );
    assert_eq!(
        lines[0]["params"]["tokens"],
        json!([{"arc": "bad", "place": "Bad", "id": "4", "does": "take"}])
    );
    let failed = &lines[2]["params"];
    assert_eq!(failed["firing"], 1);
    assert_eq!(failed["transition"], "Fail");
    assert_eq!(
        failed["kind"], "transition_function",
        "the function returned an error"
    );
    assert_eq!(
        failed["put_back"],
        json!([{"arc": "bad", "place": "Bad", "id": "4"}])
    );
    assert!(failed.get("consumed").is_none());
    assert_eq!(
        lines[4]["result"]["firings"],
        json!([{"firing": 1, "transition": "Fail", "status": "failed", "kind": "transition_function",
                "error": "refused"}]),
        "the answer names the firing with its failure"
    );
}

// ----- input -------------------------------------------------------------------

#[test]
fn inject_adds_a_token_and_answers_with_its_id() {
    let mut h = H::loaded("pipeline");
    let lines = h.send("inject", json!({"place": "Inbox", "token": 5}));
    assert_eq!(tags(&lines), ["added", "#2"]);
    assert_eq!(
        lines[0]["params"],
        json!({"place": "Inbox", "id": "4", "label": "5", "marking_stamp": 1,
               "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[1]["result"],
        json!({"status": "injected", "id": "4", "marking_stamp": 1,
               "running": false, "running_stamp": 0})
    );
    assert_eq!(
        h.error("inject", json!({"place": "Nope", "token": 1})),
        "unknown_place"
    );
    assert_eq!(
        h.error("inject", json!({"place": "Mid", "token": 1})),
        "not_serializable"
    );
    assert_eq!(
        h.error("inject", json!({"place": "Inbox", "token": "x"})),
        "invalid_token"
    );
    assert_eq!(
        h.error("inject", json!({"place": "Inbox"})),
        "invalid_params"
    );
}

/// `Jobs -Apply-> Done`, `Apply` reading the `Rule` and of
/// auto-concurrency 2, its transition function held at `gate`, and
/// `Change`, which takes the rule; three jobs.
fn workshop_rules(gate: Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let rule = b.place::<u32>("Rule");
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(rule, [10]);
    b.seed(jobs, [1, 2, 3]);
    b.transition(
        "Apply",
        (
            TakeArc::new(jobs).named("job"),
            ReadArc::new(rule).named("rule"),
        ),
        (done.named("done"),),
        move |job: Lent<u32>, rule: &u32| {
            gate.pass();
            (*job * rule,)
        },
    )
    .auto_concurrency(2);
    b.transition(
        "Change",
        (TakeArc::new(rule).named("rule"),),
        (),
        |_: Lent<u32>| {},
    );
    Ok(b.build()?)
}

/// A post office whose counter shares a thread among four calls and
/// takes turns, with a subnet `Back Room` that has a selector of its own.
fn post_office(_: &Params) -> Result<Net, LoadError> {
    let mut inner = NetBuilder::new();
    let parcels = inner.place::<u32>("Parcels");
    inner.port(parcels);
    for name in ["Weigh", "Stamp"] {
        inner.transition(
            name,
            (TakeArc::new(parcels).named("parcel"),),
            (),
            |_: Lent<u32>| {},
        );
    }
    inner.selector(Selector::function(
        "prefer_last",
        (),
        |offered: &[Offered]| offered.last().map(|offered| offered.transition),
    ));
    let back_room = inner.build()?;
    let mut b = NetBuilder::new();
    let queue = b.place::<u32>("Queue");
    b.port(queue);
    b.subnet_place("Back Room", back_room);
    b.transition(
        "Serve",
        (TakeArc::new(queue).named("customer"),),
        (),
        |_: Lent<u32>| {},
    )
    .auto_concurrency(4)
    .per_thread(4);
    b.transition(
        "Close",
        (TakeArc::new(queue).named("customer"),),
        (),
        |_: Lent<u32>| {},
    );
    b.tie_break(TieBreak::RoundRobin);
    Ok(b.build()?)
}

/// How a net settles a conflict, and how many calls of a transition's
/// function count as one thread against the thread limit, go out on its
/// topology (PROTOCOL.md §5.1): the tie-break always, the selector's name
/// where there is one, and a net inside a net with its own.
#[test]
fn a_topology_tells_the_tie_break_the_selector_and_per_thread_of_each_net() {
    let mut h = H::over(vec![NetEntry::new("post-office", post_office)]);
    h.send("load", json!({"net": "post-office", "threads": 4}));
    let s = h.result("get_state", json!({}));
    let topology = &s["topology"];
    assert_eq!(topology["tie_break"], "round_robin");
    assert!(topology.get("selector").is_none(), "{topology}");
    assert_eq!(topology["transitions"][0]["per_thread"], 4);
    assert_eq!(topology["transitions"][1]["per_thread"], 1);

    let inside = h.result("get_state", json!({"path": [{"place": "Back Room"}]}));
    let topology = &inside["topology"];
    assert_eq!(topology["selector"], "prefer_last");
    assert_eq!(topology["tie_break"], "first_declared", "its own, as built");
    assert_eq!(topology["transitions"][0]["per_thread"], 1);
}

/// Each transition's state carries its enabling degree and whether it
/// waits for a free token, and `enabled` names, in declaration order, only
/// the transitions whose degree or waiting a change moved: here a launch that
/// leaves both transitions enabled, which the enabled set alone never told.
#[test]
fn enabled_tells_each_degree_a_launch_moves_and_the_state_holds_them_all() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut h = H::over(vec![NetEntry::new("workshop-rules", move |_: &Params| {
        workshop_rules(held.clone())
    })]);
    h.load("workshop-rules");
    h.follow = false;
    let s = h.result("get_state", json!({}));
    assert_eq!(s["topology"]["transitions"][0]["auto_concurrency"], 2);
    assert_eq!(s["topology"]["transitions"][1]["auto_concurrency"], 1);
    let state = |s: &Value, name: &str| {
        let t = &s["transitions"][name];
        (
            t["enabled"].clone(),
            t["enabling_degree"].clone(),
            t["waiting_for_free_token"].clone(),
            // How many firings are in flight.
            json!(t["in_flight"].as_array().map(Vec::len)),
        )
    };
    assert_eq!(
        state(&s, "Apply"),
        (json!(true), json!(2), json!(false), json!(0))
    );
    assert_eq!(
        state(&s, "Change"),
        (json!(true), json!(1), json!(false), json!(0))
    );

    // Apply launches and reads the rule: one more Apply may start, and
    // Change, still enabled, waits for the reader.
    let lines = h.send("fire", json!({"transition": "Apply"}));
    assert_eq!(tags(&lines), ["launched", "enabled", "#3"]);
    gate.arrivals(1);
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Apply": degree(1, false), "Change": degree(0, true)})
    );
    let s = h.result("get_state", json!({}));
    assert_eq!(
        state(&s, "Apply"),
        (json!(true), json!(1), json!(false), json!(1))
    );
    assert_eq!(
        state(&s, "Change"),
        (json!(true), json!(0), json!(true), json!(0))
    );

    // It lands: two jobs are left and the rule is free.
    let lines = h.let_go(&gate, 1);
    assert_eq!(tags(&lines), ["landed", "enabled"]);
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Apply": degree(2, false), "Change": degree(1, false)})
    );
}

#[test]
fn switch_on_and_switch_off_send_switched_only_on_change_and_enabled_only_on_change() {
    let mut h = H::loaded("pipeline");
    let lines = h.send("switch_off", json!({"transition": "Double"}));
    assert_eq!(tags(&lines), ["switched", "enabled", "#2"]);
    assert_eq!(
        lines[0]["params"],
        json!({"transition": "Double", "switched_on": false, "marking_stamp": 1,
               "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Double": degree(0, false)})
    );
    assert_eq!(
        lines[2]["result"],
        json!({"marking_stamp": 1, "running": false, "running_stamp": 0})
    );
    let lines = h.send("switch_off", json!({"transition": "Double"}));
    assert_eq!(
        lines,
        [json!({"id": "3", "result": {"marking_stamp": 1, "running": false, "running_stamp": 0}})]
    );

    // Off and on again: switched twice, but the enabled set is sent each
    // time it differs from the last one sent.
    let lines = h.send("switch_off", json!({"transition": "Fail"}));
    assert_eq!(
        tags(&lines),
        ["switched", "#4"],
        "Fail was not enabled anyway"
    );
    let lines = h.send("switch_on", json!({"transition": "Double"}));
    assert_eq!(tags(&lines), ["switched", "enabled", "#5"]);
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Double": degree(1, false)})
    );
    assert_eq!(
        h.error("switch_on", json!({"transition": "Nope"})),
        "unknown_transition"
    );
    assert_eq!(h.error("switch_on", json!({})), "invalid_params");
}

#[test]
fn set_param_reports_param_changed_under_the_request_name() {
    let mut h = H::loaded("pipeline");
    let lines = h.send("set_param", json!({"param": "limit", "value": 3}));
    assert_eq!(tags(&lines), ["param_changed", "#2"]);
    assert_eq!(
        lines[0]["params"],
        json!({"param": "limit", "marking_stamp": 1, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[1]["result"],
        json!({"marking_stamp": 1, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        h.error(
            "set_param",
            json!({"param": "limit", "value": 3, "transition": "X"})
        ),
        "invalid_params",
        "a transition's constants are fixed when the net is built (PROTOCOL.md §6.4)"
    );
    assert_eq!(
        h.error("set_param", json!({"param": "speed", "value": 1})),
        "invalid_params",
        "a parameter the net does not have (PROTOCOL.md §6.4, pinned by 05_nested_nets)"
    );
    assert_eq!(
        h.error("set_param", json!({"param": "limit", "value": "x"})),
        "invalid_params"
    );
    assert_eq!(
        h.error("set_param", json!({"param": "limit"})),
        "invalid_params"
    );
}

// ----- log and shutdown -------------------------------------------------------

#[test]
fn get_log_keeps_firings_by_names_with_seq_from_one() {
    let mut h = H::loaded("pipeline");
    let first = h.send("fire", json!({"wait": true}));
    h.send("fire", json!({"wait": true}));
    h.send("fire", json!({"wait": true}));
    let launched = find(&first, "launched")["launched_at"].clone();
    let log = h.result("get_log", json!({}));
    let mut entries = log["entries"].as_array().unwrap().clone();
    assert_eq!(entries.len(), 3);
    // The time from its `launched` to its landing, by the monotonic clock.
    assert!(took(&mut entries[0]) >= 0.0);
    assert_eq!(
        entries[0],
        json!({"seq": 1, "firing": 1, "transition": "Double",
               "started_at": launched,
               "outcome": "landed", "consumed": [{"arc": "inbox", "place": "Inbox", "id": "0"}],
               "produced": [{"arc": "mid", "place": "Mid", "id": "4"}]})
    );
    assert_eq!(entries[2]["transition"], "Tally");
    let log = h.result("get_log", json!({"after": 1, "limit": 1}));
    assert_eq!(log["entries"].as_array().unwrap().len(), 1);
    assert_eq!(log["entries"][0]["seq"], 2);
    assert_eq!(h.error("get_log", json!({"after": -1})), "invalid_params");
}

#[test]
fn shutdown_answers_then_exits_even_with_a_transition_function_running() {
    let gate = Gate::new();
    let mut h = H::held_at("pipeline", &gate);
    assert_eq!(
        tags(&h.send("fire", json!({}))),
        ["launched", "enabled", "#2"]
    );
    gate.arrivals(1);
    let lines = h.send("shutdown", json!({}));
    assert_eq!(
        lines,
        [
            json!({"id": "3", "result": {"status": "ok"}}),
            json!("EXIT")
        ]
    );
    gate.open();
}

// ----- nested nets (PROTOCOL.md §12) -------------------------------------------

/// The lid of a bin: while it is shut, nothing moves inside.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Lid(bool);

/// The template `Bin`: `In -Move-> Out`, numbers, both serializable and
/// both ports, where parcels are put in from outside, and a `lid`
/// parameter. `Move` refuses 13.
fn bin(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.serializable(input);
    b.serializable(output);
    b.port(input);
    b.port(output);
    b.param("lid", Lid(false));
    b.transition(
        "Move",
        (TakeArc::new(input).named("input"),),
        (output.named("output"),),
        |n: Lent<u32>| -> Result<(u32,), Refused> {
            if *n == 13 { Err(Refused) } else { Ok((*n,)) }
        },
    )
    .guard(Guard::function("lid_open", ("lid",), |lid: &Lid| !lid.0));
    Ok(b.build()?)
}

/// A bin built from the template, with `items` in it.
fn filled(templates: &Templates, items: &[u32]) -> Net {
    let mut net = templates.build("Bin", &Params::new()).unwrap();
    let input = net.place_ref::<u32>("In").unwrap();
    net.extend(input, items.iter().copied());
    net
}

/// A truck: a name, and one inner net, its `bin`.
#[derive(serde::Serialize, serde::Deserialize)]
struct Truck {
    name: String,
    bin: Net,
}

impl std::fmt::Debug for Truck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Truck")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Nested for Truck {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("bin", &self.bin)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("bin", &mut self.bin)]
    }
}

/// `depot`: `Lot` holds the truck T1 (token 0), its bin holding 1 and 2;
/// `Gate` none; `Yard`, passive, one bare bin holding 5 (token 1); `Parcels`
/// none. `Parcels` and `Gate` are its ports, where the tests inject. `Load`
/// takes a parcel and the front truck, moves the parcel into the truck's
/// bin and passes the truck on, where it stood; `Drive` moves a truck from
/// `Lot` to `Gate` (its id kept, the same bin), and `Crush` consumes one at
/// `Gate`, and its bin with it.
/// `Lot` and `Gate` are outer first, so the net's choice drives a truck
/// before its bin moves anything. The depot is declared exposed, since the tests inject
/// into its bins by path and by nested id: an encapsulated net shields the nets
/// inside it.
fn depot(_: &Params) -> Result<Net, LoadError> {
    depot_at(None)
}

/// [`depot`], with the transition function of `Drive` held at `held` when
/// there is one.
fn depot_at(held: Option<Gate>) -> Result<Net, LoadError> {
    let mut templates = Templates::new();
    templates.register("Bin", bin);
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let parcels = b.place::<u32>("Parcels");
    let lot = b.place_nested::<Truck>("Lot");
    let gate = b.place_nested::<Truck>("Gate");
    let yard = b.place_nested::<Net>("Yard");
    b.serializable(parcels);
    b.serializable(lot);
    b.serializable(gate);
    b.serializable(yard);
    b.port(parcels);
    b.port(gate);
    b.stepping(lot, Stepping::OuterFirst);
    b.stepping(gate, Stepping::OuterFirst);
    b.stepping(yard, Stepping::Passive);
    b.seed(
        lot,
        [Truck {
            name: "T1".into(),
            bin: filled(&templates, &[1, 2]),
        }],
    );
    b.seed(yard, [filled(&templates, &[5])]);
    b.transition(
        "Load",
        (
            TakeArc::new(parcels).named("parcels"),
            TakeArc::new(lot)
                .reaching([Reach::new("In").passing_on("parcels")])
                .named("lot"),
        ),
        (lot.named("lot").passing_on("lot"),),
        |n: Lent<u32>, truck: Lent<Truck>| -> Result<(PassOn<Truck>,), NetError> {
            {
                let nets = truck.nets();
                let bin = &nets[0].1;
                let input = bin.place_ref::<u32>("In").expect("a bin has an In");
                bin.put_lent(input, n)?;
            }
            Ok((truck.pass_on(),))
        },
    );
    b.transition(
        "Drive",
        (TakeArc::new(lot).named("lot"),),
        (gate.named("gate").passing_on("lot"),),
        move |truck: Lent<Truck>| {
            if let Some(held) = &held {
                held.pass();
            }
            (truck.pass_on(),)
        },
    );
    b.transition(
        "Crush",
        (TakeArc::new(gate).named("gate"),),
        (),
        |_: Lent<Truck>| {},
    );
    b.exposed();
    Ok(b.build()?)
}

/// `deep`, two levels down: `Shelf` holds a bare net (the middle one) with
/// `In` holding 2 (token 0) and, in its `Box` (token 1), a bare bin
/// holding 1. Nothing fires out here. `Shelf` and `Box` are outer first, so
/// the middle net's own `Move` goes before its bin's. Both nets around the
/// bin are declared exposed, since the tests inject into it by path.
fn deep(_: &Params) -> Result<Net, LoadError> {
    let mut templates = Templates::new();
    templates.register("Bin", bin);
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.serializable(input);
    b.serializable(output);
    b.seed(input, [2]);
    b.transition(
        "Move",
        (TakeArc::new(input).named("input"),),
        (output.named("output").passing_on("input"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let boxes = b.place_nested::<Net>("Box");
    b.seed(boxes, [filled(&templates, &[1])]);
    b.stepping(boxes, Stepping::OuterFirst);
    b.exposed();
    let middle = b.build()?;
    let mut b = NetBuilder::new();
    let shelf = b.place_nested::<Net>("Shelf");
    b.seed(shelf, [middle]);
    b.stepping(shelf, Stepping::OuterFirst);
    b.exposed();
    Ok(b.build()?)
}

/// `nursery`, two levels down: `Shelf` holds a bare net (the middle one)
/// whose own `Spawn` takes a seed and puts a bin holding it into its own
/// nested place `Box`, outer first, so the middle net spawns before the bin
/// moves.
fn nursery(_: &Params) -> Result<Net, LoadError> {
    let mut templates = Templates::new();
    templates.register("Bin", bin);
    let mut b = NetBuilder::new();
    let seeds = b.place::<u32>("Seeds");
    let boxes = b.place_nested::<Net>("Box");
    b.seed(seeds, [4]);
    b.stepping(boxes, Stepping::OuterFirst);
    let made = templates.clone();
    b.transition(
        "Spawn",
        (TakeArc::new(seeds).named("seeds"),),
        (boxes.named("boxes"),),
        move |n: Lent<u32>| (filled(&made, &[*n]),),
    );
    let middle = b.build()?;
    let mut b = NetBuilder::new();
    let shelf = b.place_nested::<Net>("Shelf");
    b.seed(shelf, [middle]);
    b.stepping(shelf, Stepping::OuterFirst);
    Ok(b.build()?)
}

fn nested_registry() -> Vec<NetEntry> {
    vec![
        NetEntry::new("depot", depot),
        NetEntry::new("deep", deep),
        NetEntry::new("nursery", nursery),
    ]
}

fn loaded_over(net: &str) -> H {
    let mut h = H::over(nested_registry());
    let lines = h.send("load", json!({"net": net, "threads": 4}));
    assert_eq!(
        lines.last().unwrap()["result"]["status"],
        "loaded",
        "{lines:?}"
    );
    h
}

/// [`loaded_over`], on a clock that stands still ([`still`]).
fn loaded_still_over(net: &str) -> H {
    let mut h = H::over(nested_registry());
    let lines = h.send("load", json!({"net": net, "threads": 4, "clock": still()}));
    assert_eq!(
        lines.last().unwrap()["result"]["status"],
        "loaded",
        "{lines:?}"
    );
    h
}

/// Each transition of a `get_state` with a firing landed, by name, and how
/// many: what the state's transitions' `counts` say of landings.
fn landed_by_name(state: &Value) -> Value {
    let transitions = state["transitions"].as_object().expect("transitions");
    Value::Object(
        transitions
            .iter()
            .filter(|(_, t)| t["counts"]["landed"].as_u64().expect("a count") > 0)
            .map(|(name, t)| (name.clone(), t["counts"]["landed"].clone()))
            .collect(),
    )
}

/// The first `nets` entry of the front token of `place` in a state.
fn held(state: &Value, place: &str) -> Value {
    state["marking"]["places"][place]["tokens"][0]["nets"][0].clone()
}

#[test]
fn nested_places_say_so_and_their_tokens_list_their_nets() {
    let mut h = loaded_over("depot");
    let state = h.result("get_state", json!({}));
    let places = &state["topology"]["places"];
    assert_eq!(
        places[0],
        json!({"name": "Parcels", "type_name": "u32", "serializable": true, "port": true}),
        "a plain place says nothing of nesting"
    );
    assert_eq!(
        (&places[1]["nested"], &places[1]["stepping"]),
        (&json!(true), &json!("outer_first"))
    );
    assert_eq!(
        (&places[3]["nested"], &places[3]["stepping"]),
        (&json!(true), &json!("passive"))
    );
    assert!(places[3].get("passive").is_none(), "passive is a rule now");

    let truck = held(&state, "Lot");
    assert!(truck["nested_id"].is_string());
    assert_eq!(
        truck,
        json!({"name": "bin", "nested_id": truck["nested_id"],
               "path": [{"place": "Lot", "token": "0", "net": "bin"}],
               "template": "Bin", "marking_stamp": 0, "count": 2})
    );
    let yard = held(&state, "Yard");
    assert_eq!(
        (&yard["name"], &yard["path"], &yard["count"]),
        (
            &json!(""),
            &json!([{"place": "Yard", "token": "1", "net": ""}]),
            &json!(1)
        ),
        "a bare net is unnamed, and its step names it with the empty string"
    );
    assert_ne!(yard["nested_id"], truck["nested_id"]);

    let token = h.result("get_token", json!({"id": "0"}));
    assert_eq!(token["nets"], json!([truck]));
    assert_eq!(
        token["value"],
        json!({"name": "T1", "bin": {"template": "Bin", "marking": {"In": [1, 2], "Out": []},
               "params": {"lid": false}, "switched_on": {"Move": true}, "stepping": {},
               "counts": {}, "highest_firing": 0}}),
        "the saved form of PROTOCOL.md §12.5"
    );
    assert!(token.get("path").is_none() && token.get("nested_id").is_none());
}

/// Wherever a token is listed whole, its `nets` say the `marking_stamp` the
/// inner net's own state says (PROTOCOL.md §12.2), a net a firing holds,
/// listed with that firing's tokens, among them; and `get_token` says that
/// of the net the token is in (§6.5).
#[test]
fn an_entry_of_nets_carries_the_stamp_its_net_stands_at() {
    let gate = Gate::new();
    let drive = gate.clone();
    let mut h = H::over(vec![NetEntry::new("depot", move |_: &Params| {
        depot_at(Some(drive.clone()))
    })]);
    h.load("depot");
    h.follow = false;
    let state = h.result("get_state", json!({}));
    let (truck, yard) = (held(&state, "Lot"), held(&state, "Yard"));
    assert_eq!(
        (&truck["marking_stamp"], &yard["marking_stamp"]),
        (&json!(0), &json!(0))
    );
    // Two puts into the truck's bin, one into the yard's, four out here.
    let mut put = Value::Null;
    for (net, puts) in [(&truck, 2), (&yard, 1)] {
        for _ in 0..puts {
            let at = json!({"place": "In", "token": 7, "nested_id": net["nested_id"]});
            put = h.result("inject", at);
        }
    }
    for _ in 0..4 {
        h.result("inject", json!({"place": "Parcels", "token": 7}));
    }

    let own = |h: &mut H, net: &Value| {
        let of = json!({"nested_id": net["nested_id"]});
        h.result("get_state", of)["marking_stamp"].clone()
    };
    assert_eq!(
        (own(&mut h, &truck), own(&mut h, &yard)),
        (json!(2), json!(1))
    );
    let stamp = |token: &Value| token["nets"][0]["marking_stamp"].clone();
    let state = h.result("get_state", json!({}));
    assert_eq!(state["marking_stamp"], 4);
    let page = h.result("get_place_tokens", json!({"place": "Lot"}));
    let found = h.result("query", json!({"places": ["Lot", "Yard"]}));
    let one = h.result("get_token", json!({"id": "0"}));
    for (token, expected) in [
        (&state["marking"]["places"]["Lot"]["tokens"][0], 2),
        (&state["marking"]["places"]["Yard"]["tokens"][0], 1),
        (&page["tokens"][0], 2),
        (&found["matches"][0]["token"], 2),
        (&found["matches"][1]["token"], 1),
        (&one, 2),
    ] {
        assert_eq!(stamp(token), expected, "{token}");
    }
    assert_eq!(one["marking_stamp"], 4, "of the net the truck is in");
    let inside = h.result(
        "get_token",
        json!({"id": put["id"], "nested_id": yard["nested_id"]}),
    );
    assert_eq!(inside["marking_stamp"], 1, "of the net named");

    h.send("fire", json!({"transition": "Drive"}));
    let state = h.result("get_state", json!({}));
    let flying = &state["transitions"]["Drive"]["in_flight"][0]["tokens"][0];
    assert_eq!(stamp(flying), 3, "told held, which counts: {flying}");
    assert_eq!(own(&mut h, &truck), 3);
    h.let_go(&gate, 1);

    // One level down, in the state of the net around the bin.
    let mut h = loaded_over("deep");
    let middle = held(&h.result("get_state", json!({})), "Shelf");
    let of = json!({"nested_id": middle["nested_id"]});
    let bin = held(&h.result("get_state", of.clone()), "Box");
    let at = json!({"place": "In", "token": 7, "nested_id": bin["nested_id"]});
    h.result("inject", at);
    let state = h.result("get_state", of);
    assert_eq!(state["marking_stamp"], 0);
    assert_eq!(held(&state, "Box")["marking_stamp"], 1);
}

#[test]
fn a_path_and_a_nested_id_name_the_same_inner_net() {
    let mut h = loaded_still_over("depot");
    let state = h.result("get_state", json!({}));
    let truck = held(&state, "Lot");
    let by_id = h.result("get_state", json!({"nested_id": truck["nested_id"]}));
    let by_path = h.result("get_state", json!({"path": truck["path"]}));
    assert_eq!(by_id, by_path);
    assert_eq!(
        (&by_id["net"], &by_id["generation"], &by_id["marking_stamp"]),
        (&json!("bin"), &json!(1), &json!(0)),
        "its name in its token, its first generation, its own stamp"
    );
    assert_eq!(
        (&by_id["path"], &by_id["nested_id"], &by_id["template"]),
        (&truck["path"], &truck["nested_id"], &json!("Bin"))
    );
    assert_eq!(by_id["marking"]["places"]["In"]["count"], 2);
    assert_eq!(by_id["transitions"]["Move"]["enabled"], true);
    assert_eq!(
        by_id["progress"]["counts"],
        json!({"reserved": 0, "launched": 0, "landed": 0, "failed": 0})
    );

    let yard = held(&state, "Yard");
    let bare = h.result(
        "get_state",
        json!({"path": [{"place": "Yard", "token": "1", "net": ""}]}),
    );
    assert_eq!(
        (&bare["net"], &bare["nested_id"]),
        (&json!(""), &yard["nested_id"])
    );

    let page = h.result(
        "get_place_tokens",
        json!({"place": "In", "nested_id": truck["nested_id"]}),
    );
    assert_eq!(
        page,
        json!({"place": "In", "marking_stamp": 0, "count": 2, "offset": 0, "limit": 200,
               "tokens": [{"id": "0", "label": "1"}, {"id": "1", "label": "2"}],
               "has_more": false, "path": truck["path"], "nested_id": truck["nested_id"],
               "running": false, "running_stamp": 0})
    );
    assert_eq!(
        h.result("get_token", json!({"id": "1", "path": truck["path"]})),
        json!({"id": "1", "place": "In", "type_name": "u32", "kind": "json", "marking_stamp": 0, "value": 2,
               "path": truck["path"], "nested_id": truck["nested_id"],
               "running": false, "running_stamp": 0})
    );
    assert_eq!(
        h.error(
            "get_place_tokens",
            json!({"place": "Lot", "nested_id": truck["nested_id"]})
        ),
        "unknown_place",
        "an inner net has its own places"
    );
}

/// The step `{place, token, net}`.
fn step(place: &str, token: &str, net: &str) -> Value {
    json!({"place": place, "token": token, "net": net})
}

#[test]
fn the_empty_path_names_the_loaded_net() {
    let mut h = loaded_still_over("depot");
    let outer = h.result("get_state", json!({}));
    assert_eq!(h.result("get_state", json!({"path": []})), outer);
    assert_eq!(
        h.result("get_place_tokens", json!({"place": "Lot", "path": []})),
        h.result("get_place_tokens", json!({"place": "Lot"})),
        "no path or nested_id in the answer: it is about the outer net"
    );
    assert_eq!(
        h.result(
            "inject",
            json!({"place": "Parcels", "token": 7, "path": []})
        ),
        json!({"status": "injected", "id": "2", "marking_stamp": 1,
               "running": false, "running_stamp": 0})
    );
    assert_eq!(
        h.error("step", json!({"path": []})),
        "invalid_params",
        "an outer-only method takes no path at all"
    );
}

#[test]
fn an_address_that_names_no_live_net_says_which_step_failed() {
    let mut h = loaded_over("depot");
    let lines = h.send("inject", json!({"place": "Parcels", "token": 7}));
    assert_eq!(lines.last().unwrap()["result"]["id"], "2");
    for (path, says) in [
        (
            json!([step("Nowhere", "0", "bin")]),
            "step 0 of the path: no place named \"Nowhere\"",
        ),
        (
            json!([step("Parcels", "2", "bin")]),
            "step 0 of the path: place \"Parcels\" holds no nets",
        ),
        (
            json!([step("Lot", "7", "bin")]),
            "step 0 of the path: no token \"7\" in \"Lot\"",
        ),
        (
            json!([step("Lot", "00", "bin")]),
            "no token \"00\" in \"Lot\"",
        ),
        (
            json!([step("Lot", "0", "cabin")]),
            "token \"0\" in \"Lot\" holds no net named \"cabin\"",
        ),
        (
            json!([step("Lot", "0", "bin"), step("In", "0", "")]),
            "step 1 of the path: place \"In\" holds no nets",
        ),
        (
            json!([{"place": "Lot"}]),
            "step 0 of the path: place \"Lot\" is not a subnet place",
        ),
        (
            json!([{"place": "Nowhere"}]),
            "step 0 of the path: no place named \"Nowhere\"",
        ),
    ] {
        let lines = h.send("get_state", json!({ "path": path }));
        assert_eq!(lines[0]["error"]["code"], "unknown_net", "{path}");
        let message = lines[0]["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{path}: {message}");
    }
    let id = held(&h.result("get_state", json!({})), "Lot")["nested_id"].clone();
    assert_eq!(
        h.error("get_state", json!({"nested_id": "18446744073709551615"})),
        "unknown_net"
    );
    // The id is read as a number, and only as it is spelled: another
    // spelling of the same number names no net, and neither does a number
    // past `u32::MAX` that no net has (the id is a `u64`).
    let spelled = id.as_str().expect("a nested id is a string").to_owned();
    let state = h.result("get_state", json!({ "nested_id": spelled }));
    assert_eq!(state["nested_id"], json!(spelled), "{state}");
    for other in [
        format!("0{spelled}"),
        format!("+{spelled}"),
        format!(" {spelled}"),
        "4294967296".to_owned(),
        "18446744073709551616".to_owned(),
    ] {
        assert_eq!(
            h.error("get_state", json!({ "nested_id": other })),
            "unknown_net",
            "{other:?}"
        );
    }
    assert_eq!(
        h.error("get_state", json!({"nested_id": 3})),
        "invalid_params",
        "a nested id is a string"
    );
    assert_eq!(
        h.error("get_state", json!({"nested_id": id, "path": []})),
        "invalid_params",
        "one address or the other"
    );
    assert_eq!(
        h.error("get_log", json!({"nested_id": "18446744073709551615"})),
        "unknown_net"
    );
    assert_eq!(
        h.error(
            "inject",
            json!({"place": "In", "token": 1, "nested_id": "18446744073709551615"})
        ),
        "unknown_net"
    );
}

#[test]
fn a_path_of_the_wrong_shape_is_invalid_params_before_anything_is_resolved() {
    // PROTOCOL.md §12.1: a `path` that is not a list, a step without
    // `place`, one of `token` and `net` without the other, and a step value
    // that is not a string are `invalid_params`, even where the steps would
    // name no net, and the message names the step by its index from 0.
    let mut h = loaded_over("depot");
    for (path, says) in [
        (json!("depot/Lot/#0/bin"), "\"path\" is a list of steps"),
        (
            json!(step("Lot", "0", "bin")),
            "\"path\" is a list of steps",
        ),
        (json!(["Lot"]), "step 0 of the path is an object"),
        (
            json!([{"token": "0", "net": "bin"}]),
            "step 0 of the path has no \"place\"",
        ),
        (
            json!([{"place": "Lot", "token": "0"}]),
            "step 0 of the path has \"token\" without \"net\"",
        ),
        (
            json!([step("Lot", "0", "bin"), {"place": "In", "net": ""}]),
            "step 1 of the path has \"net\" without \"token\"",
        ),
        (
            json!([{"place": "Lot", "token": 0, "net": "bin"}]),
            "has a \"token\" that is a number",
        ),
        (
            json!([{"place": "Nowhere", "token": null, "net": "bin"}]),
            "has a \"token\" that is null",
        ),
        (json!([{"place": null}]), "has a \"place\" that is null"),
    ] {
        for method in ["get_state", "get_log", "query"] {
            let lines = h.send(method, json!({ "path": path }));
            assert_eq!(lines.len(), 1, "{method} {path}: {lines:#?}");
            assert_eq!(
                lines[0]["error"]["code"], "invalid_params",
                "{method} {path}"
            );
            let message = lines[0]["error"]["message"].as_str().unwrap();
            assert!(message.contains(says), "{method} {path}: {message}");
        }
        let lines = h.send("inject", json!({"place": "In", "token": 1, "path": path}));
        assert_eq!(lines[0]["error"]["code"], "invalid_params", "inject {path}");
    }
    // Another key in a step is ignored (PROTOCOL.md §2).
    let truck = h.result(
        "get_state",
        json!({"path": [{"place": "Lot", "token": "0", "net": "bin", "colour": "red"}]}),
    );
    assert_eq!(truck["net"], "bin");
    assert_eq!(truck["path"], json!([step("Lot", "0", "bin")]));
}

/// A `Crate`: a name and one inner net, under a name that holds `/` and
/// starts with `#`.
struct Crate {
    label: String,
    inside: Net,
}

impl std::fmt::Debug for Crate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Crate")
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

impl Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("#a/b", &self.inside)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("#a/b", &mut self.inside)]
    }
}

/// `odd`: names a text address could not have spelt. `#Bay/1` holds a
/// crate whose net, `#a/b`, has `In/Out -Move-> #Done`, holding 4, `In/Out`
/// its port; `Bay/2` holds a bare net with the same inside, holding 5,
/// under an empty name. Declared exposed, since the test injects inside by
/// path.
fn odd(_: &Params) -> Result<Net, LoadError> {
    fn inside(n: u32) -> Net {
        let mut b = NetBuilder::new();
        let input = b.place::<u32>("In/Out");
        let done = b.place::<u32>("#Done");
        b.serializable(input);
        b.port(input);
        b.seed(input, [n]);
        b.transition(
            "Move/On",
            (TakeArc::new(input).named("input"),),
            (done.named("done").passing_on("input"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        b.build().unwrap()
    }
    let mut b = NetBuilder::new();
    let bay = b.place_nested::<Crate>("#Bay/1");
    let bare = b.place_nested::<Net>("Bay/2");
    b.stepping(bay, Stepping::OuterFirst);
    b.stepping(bare, Stepping::OuterFirst);
    b.seed(
        bay,
        [Crate {
            label: "c".into(),
            inside: inside(4),
        }],
    );
    b.seed(bare, [inside(5)]);
    b.exposed();
    Ok(b.build()?)
}

#[test]
fn every_name_can_be_spelt_in_a_path() {
    // PROTOCOL.md §12.1: no character in a name has a special meaning, so a
    // place name that holds `/` or starts with `#`, and a net name that
    // does, are named whole in their steps.
    let mut h = H::over(vec![NetEntry::new("odd", odd)]);
    h.result("load", json!({"net": "odd", "threads": 4}));
    let state = h.result("get_state", json!({}));
    let crated = held(&state, "#Bay/1");
    assert_eq!(crated["name"], "#a/b");
    assert_eq!(crated["path"], json!([step("#Bay/1", "0", "#a/b")]));
    let bare = held(&state, "Bay/2");
    assert_eq!(bare["path"], json!([step("Bay/2", "1", "")]));

    let inner = h.result("get_state", json!({"path": crated["path"]}));
    assert_eq!(
        (&inner["net"], &inner["nested_id"]),
        (&json!("#a/b"), &crated["nested_id"])
    );
    assert_eq!(inner["marking"]["places"]["In/Out"]["count"], 1);
    let lines = h.send(
        "inject",
        json!({"place": "In/Out", "token": 9, "path": bare["path"]}),
    );
    assert_eq!(lines[0]["params"]["path"], bare["path"]);
    assert_eq!(
        lines.last().unwrap()["result"]["path"],
        bare["path"],
        "{lines:#?}"
    );

    // A firing inside is told under the same path, the enabled set its
    // launch left too, and the answer says so; its transition function's
    // thread is the loaded net's to count.
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["nested", "enabled", "nested", "nested", "enabled", "#5"]
    );
    let inside: Vec<&Value> = lines.iter().filter(|l| l["method"] == "nested").collect();
    for (line, method) in inside.iter().zip(["launched", "enabled", "landed"]) {
        assert_eq!(line["params"]["path"], crated["path"]);
        assert_eq!(line["params"]["event"]["method"], method);
    }
    for line in [inside[0], inside[2]] {
        assert_eq!(line["params"]["event"]["params"]["transition"], "Move/On");
    }
    assert_eq!(
        (
            &inside[0]["params"]["event"]["params"]["tokens"][0]["arc"],
            &inside[0]["params"]["event"]["params"]["tokens"][0]["place"]
        ),
        (&json!("input"), &json!("In/Out"))
    );
    assert_eq!(
        (
            &inside[2]["params"]["event"]["params"]["produced"][0]["arc"],
            &inside[2]["params"]["event"]["params"]["produced"][0]["place"]
        ),
        (&json!("done"), &json!("#Done"))
    );
    let answer = answered(&lines);
    assert_eq!(
        (&answer["transition"], &answer["path"]),
        (&json!("Move/On"), &crated["path"])
    );
    let log = h.result("get_log", json!({"path": crated["path"]}));
    assert_eq!(log["entries"][0]["path"], crated["path"]);
    assert_eq!(log["entries"][0]["consumed"][0]["place"], "In/Out");
}

/// A net holding the subnet place `Level`, whose subnet has the port
/// `Lobby`.
fn world() -> Result<Net, LoadError> {
    let mut level = NetBuilder::new();
    let lobby = level.place::<u32>("Lobby");
    level.port(lobby);
    let mut b = NetBuilder::new();
    b.place::<u32>("Door");
    b.subnet_place("Level", level.build()?);
    Ok(b.build()?)
}

#[test]
fn a_net_that_holds_a_subnet_place_loads_at_any_depth() {
    // PROTOCOL.md §12.7: a net that holds a subnet place, or whose tokens
    // hold a net that does, loads, and its subnets are addressed by a step
    // of the subnet form. `tests/subnets.rs` has the rest.
    let mut h = H::over(vec![
        NetEntry::new("world", |_: &Params| world()),
        NetEntry::new("shelved", |_: &Params| {
            let mut b = NetBuilder::new();
            let shelf = b.place_nested::<Net>("Shelf");
            b.seed(shelf, [world()?]);
            Ok(b.build()?)
        }),
    ]);
    h.result("load", json!({"net": "world", "threads": 4}));
    let level = h.result("get_state", json!({"path": [{"place": "Level"}]}));
    assert_eq!(level["net"], "Level");
    assert_eq!(level["topology"]["places"][0]["port"], true);
    h.result("load", json!({"net": "shelved", "threads": 4}));
    let state = h.result("get_state", json!({}));
    let token = &state["marking"]["places"]["Shelf"]["tokens"][0];
    let path = json!([step("Shelf", token["id"].as_str().unwrap(), ""), {"place": "Level"}]);
    let level = h.result("get_state", json!({ "path": path }));
    assert_eq!((&level["net"], &level["path"]), (&json!("Level"), &path));
}

#[test]
fn switches_parameters_and_runs_are_the_outer_net_s_alone() {
    let mut h = loaded_over("depot");
    let id = held(&h.result("get_state", json!({})), "Lot")["nested_id"].clone();
    for (method, params) in [
        ("switch_on", json!({"transition": "Move", "nested_id": id})),
        ("switch_off", json!({"transition": "Move", "nested_id": id})),
        (
            "set_param",
            json!({"param": "lid", "value": true, "nested_id": id}),
        ),
        ("fire", json!({"nested_id": id})),
        ("fire", json!({"path": [step("Lot", "0", "bin")]})),
        ("step", json!({"nested_id": id})),
        ("step", json!({"path": [step("Lot", "0", "bin")]})),
        ("start", json!({"path": [step("Lot", "0", "bin")]})),
        ("stop", json!({"nested_id": id})),
        ("reset", json!({"nested_id": id})),
    ] {
        assert_eq!(h.error(method, params), "invalid_params", "{method}");
    }
}

#[test]
fn an_inner_event_moves_its_own_net_s_stamp_and_not_the_outer_one() {
    let mut h = loaded_over("depot");
    let state = h.result("get_state", json!({}));
    let truck = held(&state, "Lot");
    let outer = state["marking_stamp"].clone();
    let lines = h.send(
        "inject",
        json!({"place": "In", "token": 3, "nested_id": truck["nested_id"]}),
    );
    assert_eq!(tags(&lines), ["nested", "#3"]);
    assert_eq!(
        lines[0]["params"],
        json!({"path": truck["path"], "nested_id": truck["nested_id"],
               "event": {"method": "added", "params": {"place": "In", "id": "2", "label": "3",
                                                       "marking_stamp": 1,
                                                       "running": false, "running_stamp": 0}},
               "marking_stamp": outer, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[1]["result"],
        json!({"status": "injected", "id": "2", "marking_stamp": 1,
               "path": truck["path"], "nested_id": truck["nested_id"],
               "running": false, "running_stamp": 0}),
        "the stamp of the net injected into, and its address (PROTOCOL.md §12.3)"
    );
    let lines = h.send(
        "inject",
        json!({"place": "In", "token": 4, "path": truck["path"]}),
    );
    assert_eq!(lines[0]["params"]["event"]["params"]["marking_stamp"], 2);
    assert_eq!(
        (
            &lines[1]["result"]["path"],
            &lines[1]["result"]["nested_id"]
        ),
        (&truck["path"], &truck["nested_id"]),
        "addressed by its path, it answers with both"
    );
    assert_eq!(lines[0]["params"]["marking_stamp"], outer);
    let state = h.result("get_state", json!({}));
    assert_eq!(state["marking_stamp"], outer, "the outer net did not move");
    assert_eq!(
        held(&state, "Lot")["count"],
        4,
        "the hint, read with the outer state"
    );
    assert_eq!(
        h.result("get_state", json!({"nested_id": truck["nested_id"]}))["marking_stamp"],
        2
    );
}

/// `lines` without the loaded net's `enabled` lines that tell nothing but
/// its threads in use, as a transition function inside takes a thread and
/// gives it back; each one taken out is checked to be such.
fn but_threads(lines: Vec<Value>) -> Vec<Value> {
    lines
        .into_iter()
        .filter(|line| {
            let told = line["method"] == "enabled";
            if told {
                assert_eq!(line["params"]["transitions"], json!({}), "{line}");
                assert!(line["params"]["threads"].is_object(), "{line}");
            }
            !told
        })
        .collect()
}

/// The loaded net's threads in use as an `enabled` tells them when nothing
/// else changed: a transition function inside took a thread, or gave it
/// back.
fn threads_told(in_use: Value, marking_stamp: &Value) -> Value {
    json!({"transitions": {}, "threads": {"limit": 4, "in_use": in_use},
           "marking_stamp": marking_stamp, "running": false, "running_stamp": 0})
}

#[test]
fn a_fire_fires_inside_when_the_outer_net_has_nothing() {
    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    let outer = h.result("switch_off", json!({"transition": "Drive"}))["marking_stamp"].clone();

    let lines = h.send("fire", json!({"wait": true}));
    // Both moments of the inner firing, each in a `nested` line and each
    // followed by the loaded net's threads in use, which the transition
    // function's thread moves, and its own net's enabled set: none while
    // Move is in flight, then Move again.
    assert_eq!(
        tags(&lines),
        [
            "nested", "enabled", "nested", "nested", "enabled", "nested", "#4"
        ]
    );
    assert_eq!(lines[1]["params"], threads_told(json!([[1, 1]]), &outer));
    assert_eq!(lines[4]["params"], threads_told(json!([]), &outer));
    let mut lines: Vec<Value> = lines
        .into_iter()
        .filter(|line| line["method"] != "enabled")
        .collect();
    let launched = launched_at(&mut lines[0]["params"]["event"]["params"]);
    assert_eq!(
        lines[0]["params"],
        json!({"path": truck["path"], "nested_id": truck["nested_id"],
               "event": {"method": "launched", "params": {
                   "firing": 1, "transition": "Move",
                   "tokens": [{"arc": "input", "place": "In", "id": "0", "does": "take"}],
                   "marking_stamp": 1, "running": false, "running_stamp": 0}},
               "marking_stamp": outer, "running": false, "running_stamp": 0})
    );
    let enabled = |transitions: Value, stamp: u64| {
        json!({"path": truck["path"], "nested_id": truck["nested_id"],
               "event": {"method": "enabled", "params": {
                   "transitions": transitions, "marking_stamp": stamp,
                   "running": false, "running_stamp": 0}},
               "marking_stamp": outer, "running": false, "running_stamp": 0})
    };
    assert_eq!(
        lines[1]["params"],
        enabled(json!({"Move": degree(0, false)}), 1),
        "as the launch left it"
    );
    let mut nested = lines[2]["params"].clone();
    assert!(
        took(&mut nested["event"]["params"]) >= 0.0,
        "the time the function took"
    );
    assert_eq!(
        nested,
        json!({"path": truck["path"], "nested_id": truck["nested_id"],
               "event": {"method": "landed", "params": {
                   "firing": 1, "transition": "Move",
                   "produced": [{"arc": "output", "place": "Out", "id": "2", "label": "1"}],
                   "marking_stamp": 2, "running": false, "running_stamp": 0}},
               "marking_stamp": outer, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[3]["params"],
        enabled(json!({"Move": degree(1, false)}), 2),
        "as the landing left it"
    );
    assert_eq!(
        lines[4]["result"],
        json!({"firings": [{"firing": 1, "transition": "Move", "path": truck["path"],
                            "nested_id": truck["nested_id"], "status": "landed",
                            "produced": [{"arc": "output", "place": "Out", "id": "2",
                                          "label": "1"}]}],
               "marking_stamp": outer, "running": false, "running_stamp": 0})
    );
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["nested", "enabled", "nested", "nested", "enabled", "#5"]
    );
    assert_eq!(lines[2]["params"]["event"]["method"], "enabled");
    assert_eq!(
        lines[2]["params"]["event"]["params"]["transitions"],
        json!({"Move": degree(0, false)}),
        "the last job taken at the launch, and none left at the landing: told once"
    );
    assert_eq!(lines[3]["params"]["event"]["method"], "landed");
    assert_eq!(lines[3]["params"]["event"]["params"]["firing"], 2);
    assert_eq!(answered(&lines)["firing"], 2, "the inner net's own count");
    // The yard's bin holds 5, but the yard is passive.
    assert_eq!(
        h.result("fire", json!({"wait": true})),
        json!({"firings": [], "marking_stamp": outer, "running": false, "running_stamp": 0})
    );

    let inner = h.result("get_state", json!({"nested_id": truck["nested_id"]}));
    assert_eq!(
        inner["progress"]["counts"],
        json!({"reserved": 2, "launched": 2, "landed": 2, "failed": 0})
    );
    assert_eq!(inner["progress"]["last_landed"], "Move");
    assert_eq!(landed_by_name(&inner), json!({"Move": 2}));
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["progress"],
        json!({"counts": {"reserved": 0, "launched": 0, "landed": 0, "failed": 0}, "last_landed": null, "last_progress_at": null}),
        "progress is per net: the firings inside its tokens are not the outer net's"
    );
    assert_eq!(landed_by_name(&state), json!({}));
    assert_eq!(
        h.result("get_log", json!({}))["entries"][0]["started_at"],
        launched,
        "logged from the time the bin launched it"
    );
}

#[test]
fn progress_is_per_net() {
    // PROTOCOL.md §5.4: a net's progress counts the firings of its own
    // transitions, by their own names, and a firing in an inner net is
    // counted in that net's progress alone.
    let mut h = loaded_still_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    h.send("switch_off", json!({"transition": "Drive"}));
    assert_eq!(
        answered(&h.send("fire", json!({"wait": true})))["nested_id"],
        truck["nested_id"]
    );
    h.send("switch_on", json!({"transition": "Drive"}));
    assert_eq!(
        answered(&h.send("fire", json!({"wait": true})))["transition"],
        "Drive"
    );
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["progress"],
        json!({"counts": {"reserved": 1, "launched": 1, "landed": 1, "failed": 0}, "last_landed": "Drive",
               "last_progress_at": "2026-10-03T09:35:02.413Z"}),
        "the outer net's own firing, and not the bin's"
    );
    assert_eq!(landed_by_name(&state), json!({"Drive": 1}));
    let inner = h.result("get_state", json!({"nested_id": truck["nested_id"]}));
    assert_eq!(
        inner["progress"],
        json!({"counts": {"reserved": 1, "launched": 1, "landed": 1, "failed": 0}, "last_landed": "Move",
               "last_progress_at": "2026-10-03T09:35:02.413Z"}),
        "the inner net counts its own, under its own names"
    );
    assert_eq!(landed_by_name(&inner), json!({"Move": 1}));
    // A failed inner firing is counted as failed by the inner net alone,
    // and is no progress in either.
    h.send(
        "inject",
        json!({"place": "In", "token": 13, "nested_id": truck["nested_id"]}),
    );
    h.send("switch_off", json!({"transition": "Crush"}));
    h.send("fire", json!({"wait": true}));
    let failed = h.send("fire", json!({"wait": true}));
    assert_eq!(answered(&failed)["status"], "failed", "{failed:#?}");
    assert_eq!(
        h.result("get_state", json!({}))["progress"],
        json!({"counts": {"reserved": 1, "launched": 1, "landed": 1, "failed": 0}, "last_landed": "Drive",
               "last_progress_at": "2026-10-03T09:35:02.413Z"})
    );
    let inner = h.result("get_state", json!({"nested_id": truck["nested_id"]}));
    assert_eq!(
        inner["progress"]["counts"],
        json!({"reserved": 3, "launched": 3, "landed": 2, "failed": 1})
    );
    assert_eq!(inner["progress"]["last_landed"], "Move");
}

#[test]
fn progress_is_per_net_at_two_depths() {
    // `deep`: the middle net's own `Move`, then its bin's, each counted
    // where it fired, and nothing counted out here.
    let mut h = loaded_still_over("deep");
    let middle = held(&h.result("get_state", json!({})), "Shelf");
    let leaf = held(
        &h.result("get_state", json!({"nested_id": middle["nested_id"]})),
        "Box",
    );
    let fired: Vec<Value> = (0..2)
        .map(|_| answered(&h.send("fire", json!({"wait": true})))["nested_id"].clone())
        .collect();
    assert_eq!(
        fired,
        [middle["nested_id"].clone(), leaf["nested_id"].clone()]
    );
    let progress = |h: &mut H, address: Value| h.result("get_state", address)["progress"].clone();
    let at = "2026-10-03T09:35:02.413Z";
    assert_eq!(
        progress(&mut h, json!({})),
        json!({"counts": {"reserved": 0, "launched": 0, "landed": 0, "failed": 0}, "last_landed": null, "last_progress_at": null})
    );
    let one_move = json!({"counts": {"reserved": 1, "launched": 1, "landed": 1, "failed": 0},
                          "last_landed": "Move", "last_progress_at": at});
    assert_eq!(
        progress(&mut h, json!({"nested_id": middle["nested_id"]})),
        one_move,
        "the middle net's own Move, not its bin's"
    );
    assert_eq!(progress(&mut h, json!({"path": leaf["path"]})), one_move);
}

#[test]
fn an_inner_enabled_set_follows_the_outer_one_and_only_when_it_changed() {
    let mut h = loaded_over("depot");
    h.send("switch_off", json!({"transition": "Drive"}));
    let inner_enabled = |lines: &[Value]| -> Vec<Value> {
        lines
            .iter()
            .filter(|line| line["params"]["event"]["method"] == "enabled")
            .map(|line| line["params"]["event"]["params"]["transitions"].clone())
            .collect()
    };
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        [
            "nested", "enabled", "nested", "nested", "enabled", "nested", "#3"
        ]
    );
    assert_eq!(
        inner_enabled(&lines),
        [
            json!({"Move": degree(0, false)}),
            json!({"Move": degree(1, false)})
        ],
        "none while Move is in flight, then Move again"
    );
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["nested", "enabled", "nested", "nested", "enabled", "#4"]
    );
    assert_eq!(
        inner_enabled(&lines),
        [json!({"Move": degree(0, false)})],
        "none from the launch on, told once"
    );
    let lines = h.send("inject", json!({"place": "Parcels", "token": 7}));
    assert_eq!(tags(&lines), ["added", "enabled", "#5"]);
    // `Load` takes the parcel and the truck and reaches inside: the bin is
    // told held, then the outer net's `enabled` follows the launch, which
    // took the truck; as it lands, the bin's `added` comes before its
    // `landed`, which puts the truck back under its id and lets the bin go,
    // and the bin's `enabled` after the outer net's, which tells the thread
    // given back.
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        [
            "launched", "nested", "enabled", "nested", "landed", "nested", "enabled", "nested",
            "#6"
        ]
    );
    for (at, held_by, stamp) in [
        (1, json!([{"firing": 1, "transition": "Load"}]), 5),
        (5, json!([]), 7),
    ] {
        assert_eq!(
            lines[at]["params"]["event"],
            json!({"method": "held", "params": {
                "held_by": held_by, "marking_stamp": stamp, "running": false, "running_stamp": 0}})
        );
    }
    let lines: Vec<Value> = [0, 2, 3, 4, 6, 7, 8]
        .iter()
        .map(|&at| lines[at].clone())
        .collect();
    assert_eq!(
        lines[0]["params"]["tokens"],
        json!([{"arc": "parcels", "place": "Parcels", "id": "2", "does": "take"},
               {"arc": "lot", "place": "Lot", "id": "0", "does": "take"}])
    );
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Load": degree(0, false)})
    );
    assert_eq!(lines[2]["params"]["event"]["method"], "added");
    assert_eq!(lines[2]["params"]["event"]["params"]["label"], "7");
    assert_eq!(
        lines[2]["params"]["event"]["params"]["firing"], lines[3]["params"]["firing"],
        "the function's write is the landing firing's"
    );
    let produced = &lines[3]["params"]["produced"];
    assert_eq!(produced.as_array().map(Vec::len), Some(1), "{produced}");
    assert_eq!(
        (
            &produced[0]["arc"],
            &produced[0]["place"],
            &produced[0]["id"]
        ),
        (&json!("lot"), &json!("Lot"), &json!("0"))
    );
    assert_eq!(lines[3]["params"]["firing"], 1, "the depot's first");
    assert_eq!(
        lines[4]["params"],
        json!({"transitions": {}, "threads": {"limit": 4, "in_use": []},
               "marking_stamp": 4, "running": false, "running_stamp": 0})
    );
    // Two firings, each `launched` and `landed`, one `added` in the bin,
    // and the bin held and let go: stamp 7. An `enabled` moves no
    // stamp.
    assert_eq!(
        lines[5]["params"]["event"],
        json!({"method": "enabled", "params": {"transitions": {"Move": degree(1, false)},
                                                "marking_stamp": 7,
                                                "running": false, "running_stamp": 0}})
    );
}

#[test]
fn a_net_an_inner_firing_puts_in_an_inner_place_is_known_from_that_firing_on() {
    // Spawned inside the middle net, the bin has its enabled set taken
    // silently by the firing that spawned it, before the firing's lines are
    // told, as an inner net that arrives by any other way does: the bin's
    // `added`, lifted with the spawning and told before its landing, as at
    // every level, announces no set, and its first firing announces the set
    // it left behind. A firing that moves plain tokens inside, the
    // commonest, looks for no new net; this one put a token in a place that
    // holds nets, and is looked through.
    let mut h = loaded_over("nursery");
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        [
            "nested", "enabled", "nested", "nested", "nested", "enabled", "#2"
        ]
    );
    let lines = but_threads(lines);
    assert_eq!(lines[0]["params"]["event"]["method"], "launched");
    assert_eq!(lines[0]["params"]["event"]["params"]["transition"], "Spawn");
    assert_eq!(lines[1]["params"]["event"]["method"], "enabled");
    assert_eq!(
        lines[1]["params"]["event"]["params"]["transitions"],
        json!({"Spawn": degree(0, false)}),
        "the middle net's degrees as the launch left them, and none for the bin"
    );
    assert_eq!(
        lines[1]["params"]["nested_id"],
        lines[0]["params"]["nested_id"]
    );
    assert_eq!(lines[2]["params"]["event"]["method"], "added", "the bin's");
    assert_eq!(lines[3]["params"]["event"]["method"], "landed");
    assert_eq!(lines[3]["params"]["event"]["params"]["transition"], "Spawn");
    let bin = &lines[2]["params"]["nested_id"];
    assert_eq!(
        lines[3]["params"]["event"]["params"]["produced"][0]["place"], "Box",
        "the bin's place in the middle net"
    );
    let lines = but_threads(h.send("fire", json!({"wait": true})));
    assert_eq!(tags(&lines), ["nested", "nested", "nested", "#3"]);
    for (line, method) in lines.iter().zip(["launched", "enabled", "landed"]) {
        assert_eq!(&line["params"]["nested_id"], bin);
        assert_eq!(line["params"]["event"]["method"], method);
    }
    for line in [&lines[0], &lines[2]] {
        assert_eq!(line["params"]["event"]["params"]["transition"], "Move");
    }
    assert_eq!(
        lines[1]["params"]["event"]["params"]["transitions"],
        json!({"Move": degree(0, false)}),
        "Move was enabled from the spawning on, and is not from its launch"
    );
}

#[test]
fn an_injected_tokens_inner_nets_are_known_from_the_inject_on() {
    // An inner net that arrives with an injected token has its enabled set
    // taken silently, as the marking's are at `load`, so its first firing
    // announces the set it left behind (`05_nested_nets.json`, the shuttle).
    let mut h = loaded_over("depot");
    h.send("switch_off", json!({"transition": "Drive"}));
    h.send("switch_off", json!({"transition": "Crush"}));
    h.send("fire", json!({"wait": true}));
    h.send("fire", json!({"wait": true}));
    let truck = json!({"name": "T2", "bin": {"template": "Bin", "marking": {"In": [9]},
                                            "params": {"lid": false}, "switched_on": {"Move": true},
                                            "stepping": {}}});
    let lines = h.send("inject", json!({"place": "Gate", "token": truck}));
    assert_eq!(
        tags(&lines),
        ["added", "#6"],
        "nothing announced for the bin"
    );
    let bin = held(&h.result("get_state", json!({})), "Gate");
    let lines = but_threads(h.send("fire", json!({"wait": true})));
    assert_eq!(tags(&lines), ["nested", "nested", "nested", "#8"]);
    for (line, method) in lines.iter().zip(["launched", "enabled", "landed"]) {
        assert_eq!(line["params"]["nested_id"], bin["nested_id"]);
        assert_eq!(line["params"]["event"]["method"], method);
    }
    for line in [&lines[0], &lines[2]] {
        assert_eq!(line["params"]["event"]["params"]["transition"], "Move");
        assert_eq!(
            line["params"]["event"]["params"]["firing"], 1,
            "the bin's first"
        );
    }
    assert_eq!(
        lines[1]["params"]["event"]["params"]["transitions"],
        json!({"Move": degree(0, false)}),
        "Move was enabled from the inject on, and is not from its launch"
    );
}

#[test]
fn a_moved_token_keeps_its_nested_id_and_a_consumed_one_takes_it_away() {
    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(find(&lines, "launched")["transition"], "Drive");
    let inside: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "nested")
        .map(|line| &line["params"]["event"]["method"])
        .collect();
    assert_eq!(
        inside,
        [&json!("held"), &json!("held")],
        "nothing happened inside but its being held and let go"
    );

    let state = h.result("get_state", json!({}));
    assert_eq!(state["marking"]["places"]["Lot"]["count"], 0);
    let moved = held(&state, "Gate");
    assert_eq!(moved["nested_id"], truck["nested_id"], "the stable name");
    assert_eq!(
        moved["path"],
        json!([step("Gate", "0", "bin")]),
        "a new place, its id kept: a new path"
    );
    assert_eq!(
        h.error("get_state", json!({"path": truck["path"]})),
        "unknown_net",
        "a path names a net as the marking stands"
    );
    assert_eq!(
        h.result("get_state", json!({"nested_id": truck["nested_id"]}))["path"],
        moved["path"]
    );
    let lines = h.send(
        "inject",
        json!({"place": "In", "token": 9, "nested_id": truck["nested_id"]}),
    );
    assert_eq!(lines[0]["params"]["path"], moved["path"]);

    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(find(&lines, "launched")["transition"], "Crush");
    assert_eq!(
        h.error("get_state", json!({"nested_id": truck["nested_id"]})),
        "unknown_net",
        "consumed and not put back: its inner net is gone (§12.6)"
    );
    assert_eq!(
        h.error("get_log", json!({"nested_id": truck["nested_id"]})),
        "unknown_net"
    );
}

#[test]
fn reset_makes_every_old_nested_id_unknown() {
    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    h.send(
        "inject",
        json!({"place": "In", "token": 3, "nested_id": truck["nested_id"]}),
    );
    h.send("reset", json!({}));
    assert_eq!(
        h.error("get_state", json!({"nested_id": truck["nested_id"]})),
        "unknown_net"
    );
    let fresh = held(&h.result("get_state", json!({})), "Lot");
    assert_ne!(fresh["nested_id"], truck["nested_id"]);
    assert_eq!(fresh["path"], json!([step("Lot", "0", "bin")]));
    assert_eq!(
        h.result("get_state", json!({"nested_id": fresh["nested_id"]}))["marking_stamp"],
        0,
        "a new inner net starts its own count"
    );
}

#[test]
fn a_run_fires_inner_nets_and_stops_only_when_nothing_is_enabled_anywhere() {
    let mut h = loaded_over("depot");
    h.send("switch_off", json!({"transition": "Drive"}));
    let lines = h.send("start", json!({}));
    let told = |method: &str| {
        lines
            .iter()
            .filter(|l| l["method"] == "nested" && l["params"]["event"]["method"] == method)
            .count()
    };
    assert_eq!(
        (told("launched"), told("landed")),
        (2, 2),
        "both of the truck's numbers, none of the passive yard's"
    );
    let last = lines.last().unwrap();
    assert_eq!(last["method"], "execution_stopped");
    assert_eq!(
        why::without_why(&last["params"]),
        json!({"reason": "no_enabled_transitions", "marking_stamp": last["params"]["marking_stamp"],
               "running": false, "running_stamp": 2})
    );
}

/// A read addressed into a net that a transition function holds is answered
/// at once (PROTOCOL.md §12.3): by its nested id it reaches the bin in the
/// truck `Drive` took, as it was at the launch, at its stamp, and says
/// which firing holds it; an inject by its nested id is `held_by_firing`,
/// naming that firing; a path through the taken token names no net, since a
/// path names a net as the marking stands; and an address that names
/// nothing is `unknown_net` at once, whatever is in flight.
#[test]
fn a_read_of_a_net_whose_token_a_transition_function_holds_is_answered_at_once() {
    let gate = Gate::new();
    let drive = gate.clone();
    let mut h = H::over(vec![NetEntry::new("depot", move |_: &Params| {
        depot_at(Some(drive.clone()))
    })]);
    h.load("depot");
    h.follow = false;
    let state = h.result("get_state", json!({}));
    let (truck, yard) = (held(&state, "Lot"), held(&state, "Yard"));
    let before = h.result("get_state", json!({"nested_id": truck["nested_id"]}));
    assert!(before.get("held_by").is_none(), "free before: {before}");
    let lines = h.send("fire", json!({}));
    assert_eq!(tags(&lines), ["launched", "nested", "enabled", "#4"]);
    assert_eq!(lines[1]["params"]["nested_id"], truck["nested_id"]);
    assert_eq!(
        lines[1]["params"]["event"],
        json!({"method": "held", "params": {
            "held_by": [{"firing": 1, "transition": "Drive"}],
            "marking_stamp": before["marking_stamp"].as_u64().unwrap() + 1,
            "running": false, "running_stamp": 0}}),
        "the bin's own stream tells it is held"
    );
    gate.arrivals(1);

    let lines = h.send("get_state", json!({"nested_id": truck["nested_id"]}));
    assert_eq!(tags(&lines), ["#5"], "answered at once: {lines:#?}");
    let held_bin = &lines[0]["result"];
    assert_eq!(
        held_bin["held_by"],
        json!([{"firing": 1, "transition": "Drive"}]),
        "held by the loaded net's firing, which needs no nested id"
    );
    assert_eq!(
        held_bin["path"], truck["path"],
        "the path of its token at the launch"
    );
    assert_eq!(held_bin["nested_id"], truck["nested_id"]);
    assert_eq!(
        held_bin["marking"], before["marking"],
        "as it was at the launch"
    );
    assert_eq!(
        held_bin["marking_stamp"],
        before["marking_stamp"].as_u64().unwrap() + 1,
        "one more, for its `held`"
    );
    for read in [
        "get_place_tokens",
        "get_token",
        "get_log",
        "query",
        "distinct",
    ] {
        let params = match read {
            "get_place_tokens" => json!({"place": "In", "nested_id": truck["nested_id"]}),
            "get_token" => json!({"id": "0", "nested_id": truck["nested_id"]}),
            "distinct" => json!({"key": "n", "nested_id": truck["nested_id"]}),
            _ => json!({"nested_id": truck["nested_id"]}),
        };
        let lines = h.send(read, params);
        assert_eq!(lines.len(), 1, "{read}: {lines:#?}");
        assert!(lines[0].get("result").is_some(), "{read}: {lines:#?}");
    }
    assert_eq!(
        h.error("get_state", json!({"path": truck["path"]})),
        "unknown_net",
        "a path through the taken token names no net"
    );
    assert_eq!(
        h.error("get_state", json!({"nested_id": "18446744073709551615"})),
        "unknown_net",
        "answered at once while a firing is in flight"
    );
    let lines = h.send(
        "inject",
        json!({"place": "In", "token": 4, "nested_id": truck["nested_id"]}),
    );
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert_eq!(
        lines[0]["error"],
        json!({"code": "held_by_firing", "message": format!(
            "an inject into net \"Bin\" (nested_id {}) is refused: firing 1 of \"Drive\" \
             holds it; the change can be made once that firing has landed",
            truck["nested_id"].as_str().unwrap()
        )}),
        "a held net takes no inject, and says who holds it"
    );
    let filtered = h.send(
        "set_filter",
        json!({"places": ["In"], "nested_id": truck["nested_id"]}),
    );
    assert!(
        filtered[0].get("result").is_some(),
        "the connection's view of a held net is set as any net's: {filtered:#?}"
    );
    assert!(
        h.result("get_state", json!({"nested_id": truck["nested_id"]}))["marking"]["places"]["In"]
            .get("matching")
            .is_some(),
        "and read through"
    );
    for (method, params) in [
        (
            "set_filter",
            json!({"places": ["In"], "path": truck["path"]}),
        ),
        (
            "inject",
            json!({"place": "In", "token": 4, "path": truck["path"]}),
        ),
    ] {
        assert_eq!(
            h.error(method, params),
            "unknown_net",
            "{method}: a path through the taken token names no net"
        );
    }
    let yard_state = h.result("get_state", json!({"nested_id": yard["nested_id"]}));
    assert!(yard_state.get("held_by").is_none(), "{yard_state}");

    let lines = h.let_go(&gate, 1);
    assert_eq!(
        tags(&lines),
        ["landed", "nested", "enabled"],
        "nothing waited"
    );
    let after = h.result("get_state", json!({"nested_id": truck["nested_id"]}));
    assert_eq!(after["path"], json!([step("Gate", "0", "bin")]));
    assert_eq!(
        (&lines[1]["params"]["path"], &lines[1]["params"]["event"]),
        (
            &after["path"],
            &json!({"method": "held", "params": {
                "held_by": [], "marking_stamp": after["marking_stamp"],
                "running": false, "running_stamp": 0}})
        ),
        "let go where it now rests, at the stamp a read gives"
    );
    assert!(
        after.get("held_by").is_none(),
        "free once it lands: {after}"
    );
}

#[test]
fn an_inner_failure_is_a_failed_firing_and_stops_a_run() {
    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    h.send("switch_off", json!({"transition": "Drive"}));
    h.send(
        "inject",
        json!({"place": "In", "token": 13, "nested_id": truck["nested_id"]}),
    );
    h.send("fire", json!({"wait": true}));
    h.send("fire", json!({"wait": true}));
    let lines = but_threads(h.send("fire", json!({"wait": true})));
    assert_eq!(lines[0]["params"]["event"]["method"], "launched");
    assert_eq!(
        (
            &lines[1]["params"]["event"]["method"],
            &lines[1]["params"]["event"]["params"]["transitions"]
        ),
        (&json!("enabled"), &json!({"Move": degree(0, false)})),
        "the 13 taken, Move in flight"
    );
    let failed = &lines[2]["params"];
    assert_eq!(failed["event"]["method"], "failed");
    assert_eq!(failed["event"]["params"]["firing"], 3);
    assert_eq!(failed["event"]["params"]["kind"], "transition_function");
    assert_eq!(failed["event"]["params"]["error"], "refused");
    assert_eq!(
        failed["event"]["params"]["put_back"],
        json!([{"arc": "input", "place": "In", "id": "2"}])
    );
    assert!(failed["event"]["params"].get("restored").is_none());
    assert_eq!(
        lines.last().unwrap()["result"],
        json!({"firings": [{"firing": 3, "transition": "Move", "path": truck["path"],
                            "nested_id": truck["nested_id"], "status": "failed",
                            "kind": "transition_function", "error": "refused"}],
               "marking_stamp": lines.last().unwrap()["result"]["marking_stamp"],
               "running": false, "running_stamp": 0})
    );
    let log = h.result("get_log", json!({"nested_id": truck["nested_id"]}));
    let last = log["entries"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(
        (&last["outcome"], &last["error"], &last["path"]),
        (&json!("failed"), &json!("refused"), &truck["path"])
    );
    assert_eq!(last["firing"], 3);

    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    h.send("switch_off", json!({"transition": "Drive"}));
    h.send(
        "inject",
        json!({"place": "In", "token": 13, "nested_id": truck["nested_id"]}),
    );
    let lines = h.send("start", json!({}));
    let stopped = find(&lines, "execution_stopped");
    assert_eq!(
        (
            &stopped["reason"],
            &stopped["error_type"],
            &stopped["running"]
        ),
        (&json!("transition_failed"), &json!("error"), &json!(false))
    );
}

#[test]
fn get_log_keeps_one_ring_and_filters_it_by_the_chain_of_nets() {
    let mut h = loaded_over("deep");
    let middle = held(&h.result("get_state", json!({})), "Shelf");
    assert_eq!(middle["path"], json!([step("Shelf", "0", "")]));
    let leaf = held(
        &h.result("get_state", json!({"nested_id": middle["nested_id"]})),
        "Box",
    );
    assert_eq!(
        leaf["path"],
        json!([step("Shelf", "0", ""), step("Box", "1", "")]),
        "a path through two bare nets, each step naming its net with the empty string"
    );

    // Depth two: one wrapper, the full path, the innermost net's stamp.
    let lines = h.send(
        "inject",
        json!({"place": "In", "token": 8, "path": leaf["path"]}),
    );
    assert_eq!(tags(&lines), ["nested", "#4"]);
    assert_eq!(
        (
            &lines[0]["params"]["path"],
            &lines[0]["params"]["nested_id"]
        ),
        (&leaf["path"], &leaf["nested_id"])
    );
    assert_eq!(lines[0]["params"]["event"]["params"]["marking_stamp"], 1);

    // The middle net's own `Move` first, then its inner net's.
    let lines = h.send("fire", json!({"wait": true}));
    let first = answered(&lines);
    assert_eq!(
        (&first["transition"], &first["nested_id"]),
        (&json!("Move"), &middle["nested_id"])
    );
    let lines = but_threads(h.send("fire", json!({"wait": true})));
    for (line, method) in lines.iter().zip(["launched", "enabled", "landed"]) {
        assert_eq!(line["params"]["path"], leaf["path"]);
        assert_eq!(line["params"]["event"]["method"], method);
    }
    assert_eq!(answered(&lines)["nested_id"], leaf["nested_id"]);
    h.send("fire", json!({"wait": true}));
    assert_eq!(
        h.result("fire", json!({"wait": true}))["firings"],
        json!([])
    );

    let all = h.result("get_log", json!({}));
    let all = all["entries"].as_array().unwrap();
    let paths: Vec<&Value> = all.iter().map(|e| &e["path"]).collect();
    assert_eq!(paths, [&middle["path"], &leaf["path"], &leaf["path"]]);
    assert_eq!(all[0]["seq"], 1);
    let of_middle = h.result("get_log", json!({"nested_id": middle["nested_id"]}));
    assert_eq!(
        of_middle["entries"].as_array().unwrap().len(),
        3,
        "a net's entries and those of the nets inside it"
    );
    let of_leaf = h.result("get_log", json!({"path": leaf["path"]}));
    let of_leaf = of_leaf["entries"].as_array().unwrap();
    assert_eq!(of_leaf.len(), 2);
    assert!(of_leaf.iter().all(|e| e["nested_id"] == leaf["nested_id"]));
    assert_eq!(
        h.result("get_log", json!({"path": leaf["path"], "after": 2}))["entries"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

// ----- keys, queries and the connection's projection (PROTOCOL.md §13) -----------

/// An animal: its keys are its `name`, its `class` and its `legs`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Animal {
    name: String,
    class: String,
    legs: i64,
}

fn animal(name: &str, class: &str, legs: i64) -> Animal {
    Animal {
        name: name.to_owned(),
        class: class.to_owned(),
        legs,
    }
}

/// `zoo`: `Pen` holds Robin (Bird), Fox (Mammal), Owl (Bird) and Hare
/// (Mammal), tokens 0 to 3; `Yard` is empty; both are serializable, keyed
/// by `name`, `class` and `legs`, and ports, where the tests inject. `Notes` holds one string (token 4) and
/// declares no keys. `Move` takes the front animal of `Pen` into `Yard`,
/// and `Bolt` takes it and fails, putting it back; the control `molt` turns
/// the front animal of `Pen` into the other class in place, a caller's
/// replace. Parameters
/// `wanted`, a class, `"Bird"`, and `sighted`, a class or null, null: a
/// `String` and an `Option<String>`, so that a filter can compare the key
/// `class` with either.
fn zoo(_: &Params) -> Result<Net, LoadError> {
    zoo_at(None)
}

/// [`zoo`], with the transition function of `Move` held at `gate` when
/// there is one.
fn zoo_at(gate: Option<Gate>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let pen = b.place::<Animal>("Pen");
    let yard = b.place::<Animal>("Yard");
    let notes = b.place::<String>("Notes");
    for place in [pen, yard] {
        b.serializable(place);
        b.port(place);
        b.key(place, "name", |a: &Animal| a.name.clone());
        b.key(place, "class", |a: &Animal| a.class.clone());
        b.key(place, "legs", |a: &Animal| a.legs);
    }
    b.seed(
        pen,
        [
            animal("Robin", "Bird", 2),
            animal("Fox", "Mammal", 4),
            animal("Owl", "Bird", 2),
            animal("Hare", "Mammal", 4),
        ],
    );
    b.seed(notes, ["counted in spring".to_owned()]);
    b.param("wanted", "Bird".to_owned());
    b.param("sighted", None::<String>);
    b.transition(
        "Move",
        (TakeArc::new(pen).named("pen"),),
        (yard.named("yard").passing_on("pen"),),
        move |a: Lent<Animal>| {
            if let Some(gate) = &gate {
                gate.pass();
            }
            (a.pass_on(),)
        },
    );
    b.transition(
        "Bolt",
        (TakeArc::new(pen).named("pen"),),
        (yard.named("yard"),),
        |_: Lent<Animal>| -> Result<(Animal,), Refused> { Err(Refused) },
    );
    b.control(Control::button("molt", "Molt", move |_, net| {
        let front = net.tokens(pen.id()).next().map(|(token, _)| token);
        Ok(front.map(|token| {
            let mut a = net
                .token::<Animal>(pen.id(), token)
                .expect("an animal")
                .clone();
            a.class = if a.class == "Bird" { "Mammal" } else { "Bird" }.to_owned();
            Command::replace(pen, token, a)
        }))
    }));
    Ok(b.build()?)
}

/// The zoo loaded, every transition but `only` switched off.
fn zoo_with(only: &[&str]) -> H {
    zoo_over(NetEntry::new("zoo", zoo), only)
}

/// The zoo `entry` builds loaded, every transition but `only` switched
/// off.
fn zoo_over(entry: NetEntry, only: &[&str]) -> H {
    let mut h = H::over(vec![entry]);
    h.load("zoo");
    for transition in ["Move", "Bolt"] {
        if !only.contains(&transition) {
            h.send("switch_off", json!({ "transition": transition }));
        }
    }
    h
}

fn birds() -> Value {
    json!({"function": "equal", "key": "class", "value": "Bird"})
}

/// The ids of a place's listed tokens in a state.
fn ids(state: &Value, place: &str) -> Vec<String> {
    state["marking"]["places"][place]["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| token["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn keys_go_on_the_wire_where_a_place_declares_them() {
    let mut h = zoo_with(&["Move"]);
    let state = h.result("get_state", json!({}));
    let places = &state["topology"]["places"];
    assert_eq!(
        places[0]["keys"],
        json!([{"name": "name", "kind": "string"}, {"name": "class", "kind": "string"},
               {"name": "legs", "kind": "whole"}])
    );
    assert!(places[2].get("keys").is_none(), "Notes declares none");
    let pen = &state["marking"]["places"]["Pen"];
    assert!(pen.get("matching").is_none(), "no filter, no matching");
    assert_eq!(
        pen["tokens"][0]["keys"],
        json!({"name": "Robin", "class": "Bird", "legs": 2})
    );
    assert!(
        state["marking"]["places"]["Notes"]["tokens"][0]
            .get("keys")
            .is_none()
    );

    let lines = h.send(
        "inject",
        json!({"place": "Yard", "token": {"name": "Wren", "class": "Bird", "legs": 2}}),
    );
    assert_eq!(
        find(&lines, "added")["keys"],
        json!({"name": "Wren", "class": "Bird", "legs": 2})
    );
    // A caller's replace, which no firing makes, turns Robin into a mammal.
    let lines = h.send("press", json!({"control": "molt"}));
    assert_eq!(tags(&lines), ["mutated", "#5"]);
    assert_eq!(
        find(&lines, "mutated")["keys"],
        json!({"name": "Robin", "class": "Mammal", "legs": 2}),
        "the keys as they stand after the change"
    );
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        find(&lines, "landed")["produced"],
        json!([{"arc": "yard", "place": "Yard", "id": "0",
                "label": "Animal { name: \"Robin\", class: \"Mammal\", legs: 2 }",
                "keys": {"name": "Robin", "class": "Mammal", "legs": 2}}]),
        "the keys and no fill; Robin passed on under its id"
    );
    let token = h.result("get_token", json!({"id": "0"}));
    assert!(
        token.get("keys").is_none(),
        "get_token's answer is not a token entry"
    );
}

/// A token passed on is named on the wire under one id: in the `launched`
/// that takes it, the `landed` that puts it down and the marking after.
#[test]
fn a_token_passed_on_is_named_under_one_id_on_the_wire() {
    let mut h = zoo_with(&["Move"]);
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        find(&lines, "launched")["tokens"],
        json!([{"arc": "pen", "place": "Pen", "id": "0", "does": "take"}])
    );
    let produced = &find(&lines, "landed")["produced"];
    assert_eq!(
        [
            &produced[0]["arc"],
            &produced[0]["place"],
            &produced[0]["id"]
        ],
        [&json!("yard"), &json!("Yard"), &json!("0")],
        "{produced}"
    );
    let state = h.result("get_state", json!({}));
    assert_eq!(ids(&state, "Yard").last().map(String::as_str), Some("0"));
}

/// `Readings`, keyed by `gauge` (a string) and `value` (a number with a
/// fraction), holding three readings, and `Notes`, keyed by `topic`.
fn readings(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let readings = b.place::<(String, f64)>("Readings");
    let notes = b.place::<String>("Notes");
    b.key(readings, "gauge", |(gauge, _): &(String, f64)| {
        gauge.clone()
    });
    b.key(readings, "value", |(_, value): &(String, f64)| *value);
    b.key(notes, "topic", |note: &String| note.clone());
    b.seed(
        readings,
        [
            ("Boiler".to_owned(), 1.5),
            ("Boiler".to_owned(), -0.0),
            ("Tank".to_owned(), 1.5),
        ],
    );
    b.seed(notes, ["value".to_owned()]);
    Ok(b.build()?)
}

/// A key that is a number with a fraction is compared by order only: a
/// `query` or a `set_filter` whose filter asks one for equality, on a place
/// the query covers, is `invalid_params`, and a refused `set_filter` keeps
/// the filter the connection had; an order comparison on it is answered;
/// `distinct` lists its values as JSON numbers (PROTOCOL.md §13.2).
#[test]
fn equality_on_a_key_with_a_fraction_is_refused_and_distinct_lists_numbers() {
    let mut h = H::over(vec![NetEntry::new("readings", readings)]);
    let lines = h.send("load", json!({"net": "readings", "threads": 4}));
    assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
    // Whole numbers in the filter, which the wire reads, on the key with
    // a fraction: the refusal is about the key, whatever the values.
    let fraction = json!({"function": "one_of", "key": "value", "values": [1, 2]});
    let unequal = json!({"function": "not_equal", "key": "value", "value": 1});
    let boiler = json!({"function": "equal", "key": "gauge", "value": "Boiler"});

    assert_eq!(
        h.error("query", json!({ "filter": fraction })),
        "invalid_params"
    );
    assert_eq!(
        h.error("query", json!({ "filter": unequal })),
        "invalid_params"
    );
    assert_eq!(h.result("query", json!({ "filter": boiler }))["count"], 2);
    assert_eq!(
        h.result(
            "query",
            json!({"filter": {"function": "greater_than", "key": "value", "value": 1}})
        )["count"],
        2,
        "1.5 twice, compared by order, a whole number standing for a fraction"
    );
    assert_eq!(
        h.result(
            "query",
            json!({"filter": {"function": "equal", "key": "value", "value": 1},
                   "places": ["Notes"]})
        )["count"],
        0,
        "a place the query does not cover is not asked"
    );

    h.result("set_filter", json!({ "filter": boiler }));
    assert_eq!(
        h.error("set_filter", json!({ "filter": fraction })),
        "invalid_params"
    );
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["marking"]["places"]["Readings"]["matching"], 2,
        "the filter the connection had stands"
    );

    assert_eq!(
        h.result("distinct", json!({"key": "value"}))["values"],
        json!([1.5, 0.0])
    );
}

#[test]
fn under_a_filter_reads_list_and_count_the_matching_tokens() {
    let mut h = zoo_with(&[]);
    let before = h.result("get_state", json!({}))["marking_stamp"].clone();
    let set = h.result("set_filter", json!({ "filter": birds() }));
    assert_eq!(
        set,
        json!({ "marking_stamp": before, "running": false, "running_stamp": 0}),
        "it moves nothing"
    );
    let state = h.result("get_state", json!({}));
    let pen = &state["marking"]["places"]["Pen"];
    assert_eq!((&pen["count"], &pen["matching"]), (&json!(4), &json!(2)));
    assert_eq!(ids(&state, "Pen"), ["0", "2"]);
    assert_eq!(
        state["marking"]["places"]["Notes"],
        json!({"count": 1, "matching": 0, "tokens": []}),
        "a place that does not declare the key contributes nothing"
    );
    assert_eq!(state["marking_stamp"], before, "stamps are the net's");
    assert_eq!(
        ids(&h.result("get_state", json!({"token_limit": 1})), "Pen"),
        ["0"]
    );
    assert_eq!(h.error("get_token", json!({"id": "1"})), "unknown_token");
    assert_eq!(h.result("get_token", json!({"id": "2"}))["place"], "Pen");

    // Cleared: everything again, and no `matching`.
    assert_eq!(
        h.result("set_filter", json!({})),
        json!({ "marking_stamp": before, "running": false, "running_stamp": 0})
    );
    let state = h.result("get_state", json!({}));
    assert_eq!(ids(&state, "Pen"), ["0", "1", "2", "3"]);
    assert!(state["marking"]["places"]["Pen"].get("matching").is_none());
    assert_eq!(h.result("get_token", json!({"id": "1"}))["place"], "Pen");

    assert_eq!(
        h.error(
            "set_filter",
            json!({"filter": {"function": "equal", "key": "class"}})
        ),
        "invalid_params"
    );
    assert_eq!(
        h.error("set_filter", json!({"places": ["Moon"]})),
        "unknown_place"
    );
    assert_eq!(
        h.error(
            "set_filter",
            json!({"filter": birds(), "nested_id": "18446744073709551615"})
        ),
        "unknown_net"
    );
}

#[test]
fn under_a_filter_firings_list_the_matching_tokens_and_hidden_stands_in() {
    let mut h = zoo_with(&["Move"]);
    h.send("set_filter", json!({ "filter": birds() }));
    // Robin, shown, goes to the yard.
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "landed", "enabled", "#4"]
    );
    assert_eq!(
        lines[0]["params"]["tokens"],
        json!([{"arc": "pen", "place": "Pen", "id": "0", "does": "take"}])
    );
    assert_eq!(
        (
            &lines[2]["params"]["produced"][0]["arc"],
            &lines[2]["params"]["produced"][0]["place"]
        ),
        (&json!("yard"), &json!("Yard"))
    );
    // Fox, hidden: both pieces still go out, with empty lists.
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "landed", "enabled", "#5"]
    );
    assert_eq!(lines[0]["params"]["tokens"], json!([]));
    assert_eq!(lines[2]["params"]["produced"], json!([]));
    assert_eq!(
        (&lines[0]["params"]["firing"], &lines[2]["params"]["firing"]),
        (&json!(2), &json!(2))
    );
    let v = lines[2]["params"]["marking_stamp"].as_u64().unwrap();
    assert_eq!(
        lines[0]["params"]["marking_stamp"].as_u64().unwrap() + 1,
        v,
        "they move the stamp as ever"
    );

    // An injected mammal is `hidden`, a bird `added`; each moves the stamp.
    let lines = h.send(
        "inject",
        json!({"place": "Pen", "token": {"name": "Mole", "class": "Mammal", "legs": 4}}),
    );
    assert_eq!(
        lines[0],
        json!({"method": "hidden", "params": {"kind": "added", "place": "Pen",
               "marking_stamp": v + 1, "running": false, "running_stamp": 0}})
    );
    assert_eq!(lines[1]["result"]["marking_stamp"], v + 1);
    let lines = h.send(
        "inject",
        json!({"place": "Pen", "token": {"name": "Kite", "class": "Bird", "legs": 2}}),
    );
    assert_eq!(find(&lines, "added")["marking_stamp"], v + 2);
    assert_eq!(find(&lines, "added")["keys"]["name"], "Kite");
}

/// A caller's replace, which changes a token in place (`molt`, as no
/// firing does), crossing a connection's filter.
#[test]
fn a_replace_that_crosses_the_filter_is_added_or_removed() {
    let mut h = zoo_with(&[]);
    h.send("set_filter", json!({ "filter": birds() }));
    // Robin turns into a mammal: out of view, although it did not move.
    let lines = h.send("press", json!({"control": "molt"}));
    assert_eq!(tags(&lines), ["removed", "#5"]);
    assert_eq!(lines[0]["params"]["place"], "Pen");
    assert_eq!(lines[0]["params"]["id"], "0");
    assert_eq!(
        h.result("get_state", json!({}))["marking"]["places"]["Pen"]["matching"],
        1
    );
    // And back into a bird: into view, keys and all.
    let lines = h.send("press", json!({"control": "molt"}));
    assert_eq!(tags(&lines), ["added", "#7"]);
    assert_eq!(lines[0]["params"]["id"], "0");
    assert_eq!(
        lines[0]["params"]["keys"],
        json!({"name": "Robin", "class": "Bird", "legs": 2})
    );
    // Hidden before and after: `hidden`.
    h.send(
        "set_filter",
        json!({"filter": {"function": "equal", "key": "class", "value": "Fish"}}),
    );
    let lines = h.send("press", json!({"control": "molt"}));
    assert_eq!(tags(&lines), ["hidden", "#9"]);
    assert_eq!(lines[0]["params"]["kind"], "mutated");
    // Shown before and after: `mutated`.
    h.send(
        "set_filter",
        json!({"filter": {"function": "equal", "key": "legs", "value": 2}}),
    );
    let lines = h.send("press", json!({"control": "molt"}));
    assert_eq!(tags(&lines), ["mutated", "#11"]);
    assert_eq!(lines[0]["params"]["id"], "0");
}

#[test]
fn a_parameter_a_filter_names_brings_tokens_into_and_out_of_view() {
    let mut h = zoo_with(&[]);
    h.send(
        "set_filter",
        json!({"filter": {"function": "equal", "key": "class", "parameter": "wanted"}}),
    );
    assert_eq!(ids(&h.result("get_state", json!({})), "Pen"), ["0", "2"]);
    let lines = h.send("set_param", json!({"param": "wanted", "value": "Mammal"}));
    assert_eq!(
        tags(&lines),
        [
            "param_changed",
            "removed",
            "removed",
            "added",
            "added",
            "#6"
        ]
    );
    let told: Vec<(&Value, &Value)> = lines[1..5]
        .iter()
        .map(|line| (&line["method"], &line["params"]["id"]))
        .collect();
    assert_eq!(
        told,
        [
            (&json!("removed"), &json!("0")),
            (&json!("removed"), &json!("2")),
            (&json!("added"), &json!("1")),
            (&json!("added"), &json!("3")),
        ],
        "out of view first, then into view, each in id order"
    );
    assert_eq!(lines[3]["params"]["keys"]["name"], "Fox");
    let v = stamps(&lines);
    assert!(
        v.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "each a state notification: {v:?}"
    );
    assert_eq!(lines[5]["result"]["marking_stamp"], v[4]);
    assert_eq!(ids(&h.result("get_state", json!({})), "Pen"), ["1", "3"]);

    // A filter that names no parameter: the change brings nothing.
    h.send("set_filter", json!({ "filter": birds() }));
    let lines = h.send("set_param", json!({"param": "wanted", "value": "Fish"}));
    assert_eq!(tags(&lines), ["param_changed", "#9"]);
}

/// What a batch of lines tells of tokens coming into view or going out of
/// it, as `(method, id)`, in order.
fn moved(lines: &[Value]) -> Vec<(&str, &str)> {
    lines
        .iter()
        .filter(|line| line["method"] == "added" || line["method"] == "removed")
        .map(|line| {
            (
                line["method"].as_str().unwrap(),
                line["params"]["id"].as_str().unwrap(),
            )
        })
        .collect()
}

/// A connection's filter whose parameter a `set_param` has since set to null,
/// an `Option` that holds `None`, which no key can be compared with, shows no
/// token until the value serves, `not_equal` too (PROTOCOL.md §13.4): every
/// reading says so, the tokens go and come back as `removed` and `added`, and
/// a token that arrives meanwhile is hidden. The set is answered.
#[test]
fn a_connection_s_filter_shows_no_token_while_its_parameter_is_null() {
    let of = |function: &str| json!({"filter": {"function": function, "key": "class", "parameter": "sighted"}});
    let set = |h: &mut H, value: Value| {
        let lines = h.send("set_param", json!({"param": "sighted", "value": value}));
        assert_eq!(tags(&lines)[0], "param_changed");
        lines
    };
    for (function, shown) in [("not_equal", ["1", "3"]), ("equal", ["0", "2"])] {
        let mut h = zoo_with(&[]);
        set(&mut h, json!("Bird"));
        h.result("set_filter", of(function));
        let lines = set(&mut h, json!(null));
        assert_eq!(moved(&lines), shown.map(|id| ("removed", id)), "{function}");

        let state = h.result("get_state", json!({}));
        assert!(ids(&state, "Pen").is_empty(), "{function}");
        let pen = &state["marking"]["places"]["Pen"];
        assert_eq!((&pen["count"], &pen["matching"]), (&json!(4), &json!(0)));
        let page = h.result("get_place_tokens", json!({"place": "Pen"}));
        assert_eq!(
            (&page["tokens"], &page["matching"]),
            (&json!([]), &json!(0))
        );
        assert_eq!(h.result("query", json!({}))["count"], 0, "{function}");
        for id in ["0", "1"] {
            assert_eq!(h.error("get_token", json!({"id": id})), "unknown_token");
        }

        // The net goes on as ever.
        let lines = h.send(
            "inject",
            json!({"place": "Pen", "token": {"name": "Wren", "class": "Bird", "legs": 2}}),
        );
        assert_eq!(tags(&lines)[0], "hidden", "{function}");
        assert!(moved(&lines).is_empty(), "{function}");
        h.send("switch_on", json!({"transition": "Move"}));
        let lines = h.send("fire", json!({"transition": "Move"}));
        assert!(tags(&lines).contains(&"landed".to_owned()), "{function}");

        let state = h.result("get_state", json!({}));
        assert_eq!(state["marking"]["places"]["Yard"]["count"], 1);
        let lines = set(&mut h, json!("Mammal"));
        let mut back: Vec<&str> = moved(&lines)
            .into_iter()
            .map(|(method, id)| {
                assert_eq!(method, "added", "{function}");
                id
            })
            .collect();
        back.sort_unstable();
        let expected: &[&str] = match function {
            "not_equal" => &["0", "2", "5"],
            _ => &["1", "3"],
        };
        assert_eq!(back, expected, "{function}");
    }
}

/// A new `set_filter` or `query` that names a parameter that is null is
/// refused, as one whose parameter holds a value of another kind is, and the
/// filter set before stands; where no place declares the key it compares,
/// it is asked of none and refused by none (PROTOCOL.md §13.3, §13.4).
#[test]
fn a_new_filter_on_a_parameter_that_is_null_is_refused() {
    let mut h = zoo_with(&[]);
    h.result("set_filter", json!({"filter": birds()}));
    for function in ["not_equal", "equal", "less_than"] {
        let asked = json!({"filter": {"function": "all_of", "filters": [
            {"function": "present", "key": "class"},
            {"function": function, "key": "class", "parameter": "sighted"},
            {"function": "at_most", "key": "name", "parameter": "sighted"},
        ]}});
        for method in ["set_filter", "query"] {
            let lines = h.send(method, asked.clone());
            let refused = &lines[0]["error"];
            assert_eq!(
                (&refused["code"], &refused["message"]),
                (
                    &json!("invalid_params"),
                    &json!(format!(
                        "filter {function:?} compares key \"class\" of place \"Pen\", a \
                         string, with parameter \"sighted\", which is null"
                    ))
                ),
                "{method}"
            );
        }
    }
    assert_eq!(ids(&h.result("get_state", json!({})), "Pen"), ["0", "2"]);
    // Asked of no place: none declares `colour`, and `Notes` no key.
    let of_class = json!({"function": "equal", "key": "class", "parameter": "sighted"});
    let of_colour = json!({"function": "present", "key": "colour"});
    for nowhere in [
        json!({"filter": {"function": "all_of", "filters": [of_class, of_colour]}}),
        json!({"filter": of_class, "places": ["Notes"]}),
    ] {
        assert_eq!(h.result("query", nowhere)["count"], 0);
    }
}

#[test]
fn get_place_tokens_pages_the_matching_tokens() {
    let mut h = zoo_with(&[]);
    for name in ["Wren", "Jay"] {
        h.send(
            "inject",
            json!({"place": "Pen", "token": {"name": name, "class": "Bird", "legs": 2}}),
        );
    }
    h.send("set_filter", json!({ "filter": birds() }));
    let page = |h: &mut H, offset: u64, limit: u64| {
        h.result(
            "get_place_tokens",
            json!({"place": "Pen", "offset": offset, "limit": limit}),
        )
    };
    let first = page(&mut h, 0, 3);
    assert_eq!(
        (&first["count"], &first["matching"], &first["has_more"]),
        (&json!(6), &json!(4), &json!(true))
    );
    let listed: Vec<&Value> = first["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["id"])
        .collect();
    assert_eq!(listed, [&json!("0"), &json!("2"), &json!("5")]);
    let second = page(&mut h, 3, 3);
    assert_eq!(second["tokens"].as_array().unwrap().len(), 1);
    assert_eq!(second["tokens"][0]["id"], "6");
    assert_eq!(second["has_more"], false, "relative to the matching tokens");
    assert_eq!(page(&mut h, 4, 3)["tokens"], json!([]));

    h.send("set_filter", json!({"places": ["Yard"]}));
    let elsewhere = page(&mut h, 0, 3);
    assert_eq!(
        (
            &elsewhere["matching"],
            &elsewhere["tokens"],
            &elsewhere["has_more"]
        ),
        (&json!(0), &json!([]), &json!(false)),
        "a place the filter does not look in"
    );
    h.send("set_filter", json!({}));
    let all = page(&mut h, 0, 3);
    assert!(all.get("matching").is_none());
    assert_eq!(all["has_more"], true, "relative to every token again");
}

#[test]
fn query_uses_its_own_filter_or_else_the_connection_s() {
    let mut h = zoo_with(&[]);
    let all = h.result("query", json!({}));
    assert_eq!(all["count"], 5, "no filter anywhere: every token");
    assert_eq!(
        all["matches"][0],
        json!({"place": "Pen",
               "token": {"id": "0", "label": "Animal { name: \"Robin\", class: \"Bird\", legs: 2 }",
                         "keys": {"name": "Robin", "class": "Bird", "legs": 2}},
               "json": {"name": "Robin", "class": "Bird", "legs": 2}})
    );
    assert_eq!(
        all["matches"][4],
        json!({"place": "Notes", "token": {"id": "4", "label": "\"counted in spring\""}}),
        "no keys and no JSON where the place has none"
    );

    h.send("set_filter", json!({ "filter": birds() }));
    let connection = h.result("query", json!({}));
    assert_eq!(connection["count"], 2);
    let mammals = h.result(
        "query",
        json!({"filter": {"function": "equal", "key": "class", "value": "Mammal"}}),
    );
    assert_eq!(mammals["count"], 2, "its own filter alone");
    assert_eq!(mammals["matches"][0]["token"]["keys"]["name"], "Fox");
    assert_eq!(
        h.result("query", json!({"prefix": ""}))["count"],
        5,
        "a prefix of its own, which every name begins with, and no filter: everything"
    );
    assert_eq!(
        h.result("query", json!({"places": ["Yard"]}))["count"],
        0,
        "places of its own, and no filter: the connection's filter is not asked"
    );
    let capped = h.result("query", json!({"token_limit": 1}));
    assert_eq!(
        (
            &capped["count"],
            capped["matches"].as_array().unwrap().len()
        ),
        (&json!(2), 1)
    );
    assert_eq!(
        h.result(
            "query",
            json!({"filter": {"function": "equal", "key": "class", "parameter": "wanted"}})
        )["count"],
        2,
        "a filter on a parameter reads it now"
    );
    assert_eq!(
        h.result("get_state", json!({}))["marking"]["places"]["Pen"]["matching"],
        2,
        "the connection's filter is as it was"
    );
    assert_eq!(
        h.error(
            "query",
            json!({"filter": {"function": "equal", "key": "class"}})
        ),
        "invalid_params"
    );
    assert_eq!(
        h.error("query", json!({"filter": {"function": "is_bird"}})),
        "invalid_params",
        "a function this runner does not have"
    );
    assert_eq!(
        h.error("query", json!({"places": ["Moon"]})),
        "unknown_place"
    );
    assert_eq!(
        h.error("query", json!({"token_limit": "all"})),
        "invalid_params"
    );
}

#[test]
fn distinct_lists_values_in_order_of_first_appearance() {
    let mut h = zoo_with(&[]);
    let v = h.result("get_state", json!({}))["marking_stamp"].clone();
    assert_eq!(
        h.result("distinct", json!({"key": "class"})),
        json!({"marking_stamp": v, "key": "class", "values": ["Bird", "Mammal"],
               "running": false, "running_stamp": 0})
    );
    h.send(
        "inject",
        json!({"place": "Yard", "token": {"name": "Carp", "class": "Fish", "legs": 0}}),
    );
    assert_eq!(
        h.result("distinct", json!({"key": "legs"}))["values"],
        json!([2, 4, 0])
    );
    assert_eq!(
        h.result("distinct", json!({"key": "legs", "places": ["Yard"]}))["values"],
        json!([0])
    );
    assert_eq!(
        h.result("distinct", json!({"key": "colour"}))["values"],
        json!([]),
        "a key nobody declares"
    );
    h.send("set_filter", json!({ "filter": birds() }));
    assert_eq!(
        h.result("distinct", json!({"key": "class"}))["values"],
        json!(["Bird", "Mammal", "Fish"]),
        "over the net, as PROTOCOL.md §13.3 has it, not the projection"
    );
    assert_eq!(
        h.error("distinct", json!({"key": "class", "places": ["Moon"]})),
        "unknown_place"
    );
    assert_eq!(
        h.error("distinct", json!({"key": "class", "places": "Pen"})),
        "invalid_params"
    );
    assert_eq!(h.error("distinct", json!({})), "invalid_params");
}

#[test]
fn a_failed_firing_tells_what_was_shown_and_shows_it_again() {
    let mut h = zoo_with(&["Bolt"]);
    h.send("set_filter", json!({ "filter": birds() }));
    let lines = h.send("fire", json!({"wait": true}));
    let robin = json!({"arc": "pen", "place": "Pen", "id": "0"});
    assert_eq!(
        find(&lines, "launched")["tokens"],
        json!([{"arc": "pen", "place": "Pen", "id": "0", "does": "take"}])
    );
    let failed = find(&lines, "failed");
    assert_eq!(failed["put_back"], json!([robin]));
    assert_eq!(failed["kind"], "transition_function");
    assert!(
        failed.get("restored").is_none(),
        "a failed firing's tokens are always back, so nothing tells it"
    );
    // Back, and still shown: the next firing names it.
    h.send("switch_off", json!({"transition": "Bolt"}));
    h.send("switch_on", json!({"transition": "Move"}));
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        find(&lines, "launched")["tokens"],
        json!([{"arc": "pen", "place": "Pen", "id": "0", "does": "take"}])
    );
    // A hidden token's failure names nothing.
    h.send("switch_off", json!({"transition": "Move"}));
    h.send("switch_on", json!({"transition": "Bolt"}));
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(find(&lines, "launched")["tokens"], json!([]));
    assert_eq!(find(&lines, "failed")["put_back"], json!([]));
    assert_eq!(find(&lines, "failed")["kind"], "transition_function");
}

/// `set_filter`, like `query` and `distinct`, is answered while a
/// transition function runs, and what is told after it goes through the
/// filter it set: the landing of a firing launched before it too.
#[test]
fn set_filter_and_query_are_answered_while_a_transition_function_runs() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut h = zoo_over(
        NetEntry::new("zoo", move |_: &Params| zoo_at(Some(held.clone()))),
        &["Move"],
    );
    h.follow = false;
    // Robin, at the front, molts into a mammal, which the filter below
    // hides.
    assert_eq!(
        tags(&h.send("press", json!({"control": "molt"}))),
        ["mutated", "#3"]
    );
    let lines = h.send("fire", json!({}));
    assert_eq!(tags(&lines), ["launched", "enabled", "#4"]);
    assert_eq!(
        lines[0]["params"]["tokens"],
        json!([{"arc": "pen", "place": "Pen", "id": "0", "does": "take"}]),
        "launched with no filter, Robin is named"
    );
    gate.arrivals(1);
    let lines = h.send("query", json!({}));
    assert_eq!(
        tags(&lines),
        ["#5"],
        "a read, answered while the function runs"
    );
    assert_eq!(
        lines[0]["result"]["count"], 4,
        "Robin is in the function's hands: three animals and the note"
    );
    assert_eq!(tags(&h.send("distinct", json!({"key": "class"}))), ["#6"]);
    assert_eq!(
        tags(&h.send("set_filter", json!({ "filter": birds() }))),
        ["#7"]
    );
    let lines = h.let_go(&gate, 1);
    assert_eq!(tags(&lines), ["landed", "enabled"]);
    assert_eq!(
        lines[0]["params"]["produced"],
        json!([]),
        "Robin, a mammal now, lands hidden by the filter set while it was in flight"
    );
    let yard = &h.result("get_state", json!({}))["marking"]["places"]["Yard"];
    assert_eq!((&yard["count"], &yard["matching"]), (&json!(1), &json!(0)));
}

#[test]
fn load_and_reset_clear_the_filter() {
    let mut h = zoo_with(&[]);
    h.send("set_filter", json!({ "filter": birds() }));
    h.send("reset", json!({}));
    let state = h.result("get_state", json!({}));
    assert!(state["marking"]["places"]["Pen"].get("matching").is_none());
    assert_eq!(ids(&state, "Pen"), ["0", "1", "2", "3"]);
}

#[test]
fn a_filter_on_an_inner_net_projects_that_net_alone() {
    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    h.send("switch_off", json!({"transition": "Drive"}));
    let set = h.result(
        "set_filter",
        json!({"nested_id": truck["nested_id"], "places": ["Out"]}),
    );
    assert_eq!(
        set,
        json!({"marking_stamp": 0, "running": false, "running_stamp": 0}),
        "the inner net's stamp"
    );
    let inner = h.result("get_state", json!({"nested_id": truck["nested_id"]}));
    assert_eq!(
        inner["marking"]["places"]["In"],
        json!({"count": 2, "matching": 0, "tokens": []})
    );
    let outer = h.result("get_state", json!({}));
    assert!(
        outer["marking"]["places"]["Lot"].get("matching").is_none(),
        "the outer net's view is its own"
    );
    assert_eq!(outer["marking"]["places"]["Lot"]["tokens"][0]["id"], "0");

    // Inside, `Move` takes from `In` (hidden) and gives to `Out` (shown).
    // Its transition function takes a thread of the loaded net's thread
    // limit, which the loaded net's own `enabled` tells.
    let lines = h.send("fire", json!({"wait": true}));
    let event = &lines[0]["params"]["event"];
    assert_eq!(event["method"], "launched");
    assert_eq!(event["params"]["tokens"], json!([]));
    assert_eq!(
        (
            &lines[1]["method"],
            &lines[1]["params"]["threads"]["in_use"]
        ),
        (&json!("enabled"), &json!([[1, 1]]))
    );
    assert_eq!(lines[2]["params"]["event"]["method"], "enabled");
    let event = &lines[3]["params"]["event"];
    assert_eq!(event["method"], "landed");
    assert_eq!(
        event["params"]["produced"],
        json!([{"arc": "output", "place": "Out", "id": "2", "label": "1"}])
    );
    let lines = h.send(
        "inject",
        json!({"place": "In", "token": 9, "path": truck["path"]}),
    );
    assert_eq!(
        lines[0]["params"]["event"],
        json!({"method": "hidden", "params": {"kind": "added", "place": "In",
               "marking_stamp": 3, "running": false, "running_stamp": 0}})
    );
    let lines = h.send(
        "inject",
        json!({"place": "Out", "token": 7, "path": truck["path"]}),
    );
    assert_eq!(lines[0]["params"]["event"]["method"], "added");
    assert_eq!(
        h.result("query", json!({"nested_id": truck["nested_id"]}))["count"],
        2,
        "the inner net's own filter"
    );
    h.result("set_filter", json!({"nested_id": truck["nested_id"]}));
    let inner = h.result("get_state", json!({"path": truck["path"]}));
    assert!(inner["marking"]["places"]["In"].get("matching").is_none());
}

#[test]
fn set_param_keeps_the_json_type_of_the_parameter() {
    let mut h = H::loaded("pipeline");
    for value in [
        json!("10"),
        json!(10.5),
        json!(true),
        json!(-1),
        json!(null),
    ] {
        assert_eq!(
            h.error("set_param", json!({"param": "limit", "value": value})),
            "invalid_params",
            "{value}: no param_changed, and nothing moves"
        );
    }
    let mut h = zoo_with(&[]);
    for value in [json!(3), json!(["Bird"]), json!({"class": "Bird"})] {
        assert_eq!(
            h.error("set_param", json!({"param": "wanted", "value": value})),
            "invalid_params",
            "{value}"
        );
    }
    assert_eq!(
        tags(&h.send("set_param", json!({"param": "wanted", "value": "Fish"}))),
        ["param_changed", "#7"]
    );
}

// ----- protocol gaps and engine policies ----------------------------------------

#[test]
fn null_for_an_optional_field_counts_as_absent() {
    // PROTOCOL.md §2, §13.3: `query {filter: null}` is `query {}`,
    // `get_state {token_limit: null}` is `get_state {}`, and so for every
    // optional field of a request. The clock stands still, so that two
    // states read one after the other are alike.
    let mut h = H::over(vec![NetEntry::new("zoo", zoo)]);
    h.load_still("zoo");
    for transition in ["Move", "Bolt"] {
        h.send("switch_off", json!({ "transition": transition }));
    }
    h.send("set_filter", json!({ "filter": birds() }));
    let connection = h.result("query", json!({}));
    assert_eq!(connection["count"], 2, "the connection's filter");
    assert_eq!(
        h.result("query", json!({"filter": null, "token_limit": null})),
        connection,
        "no filter given: the connection's, not none"
    );
    assert_eq!(
        h.result("get_state", json!({"token_limit": null})),
        h.result("get_state", json!({}))
    );
    assert_eq!(
        h.result(
            "get_place_tokens",
            json!({"place": "Pen", "offset": null, "limit": null})
        ),
        h.result("get_place_tokens", json!({"place": "Pen"}))
    );
    assert_eq!(
        h.result("distinct", json!({"key": "class", "places": null})),
        h.result("distinct", json!({"key": "class"}))
    );
    assert_eq!(
        h.result("get_log", json!({"after": null, "limit": null})),
        h.result("get_log", json!({}))
    );
    assert_eq!(
        h.result("get_state", json!({"path": null, "nested_id": null})),
        h.result("get_state", json!({})),
        "no address: the outer net"
    );
    let stamp = h.result("get_state", json!({}))["marking_stamp"].clone();
    assert_eq!(
        h.result("set_filter", json!({"filter": null})),
        json!({ "marking_stamp": stamp, "running": false, "running_stamp": 0}),
        "cleared"
    );
    assert_eq!(h.result("query", json!({}))["count"], 5);

    // Outer-only methods take a `null` address as none at all.
    // A `null` transition is the net's choice, and a `null` wait none.
    let mut h = H::loaded("pipeline");
    let lines = h.send(
        "fire",
        json!({"transition": null, "wait": null, "path": null, "nested_id": null}),
    );
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "#2", "landed", "enabled"],
        "answered at launch"
    );
    assert_eq!(lines[2]["result"]["firings"][0]["transition"], "Double");
    let lines = h.send(
        "step",
        json!({"wait": null, "path": null, "nested_id": null}),
    );
    let answer = lines
        .iter()
        .find(|line| line["id"] == "3")
        .expect("an answer");
    assert_eq!(
        answer["result"]["firings"].as_array().map(Vec::len),
        Some(2),
        "Double and Tally"
    );
    let stamp = h.result("get_state", json!({}))["marking_stamp"].clone();
    assert_eq!(
        h.result(
            "set_param",
            json!({"param": "limit", "value": 3, "path": null})
        )["marking_stamp"],
        stamp.as_u64().unwrap() + 1
    );
    // And `null` params are `{}`.
    let lines = h.send("get_state", Value::Null);
    assert_eq!(lines.last().unwrap()["result"]["net"], "pipeline");
    let mut h = H::new();
    let lines = h.send(
        "load",
        json!({"net": "pipeline", "params": null, "module": null}),
    );
    assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
}

/// `hatchery`: `Spawn` takes an order from `Orders`, its port, and puts a
/// new truck on `Lot`, its bin built there and then, holding the order: a
/// token whose net nobody has seen before it lands.
fn hatchery(_: &Params) -> Result<Net, LoadError> {
    let mut templates = Templates::new();
    templates.register("Bin", bin);
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let orders = b.place::<u32>("Orders");
    let lot = b.place_nested::<Truck>("Lot");
    b.serializable(orders);
    b.serializable(lot);
    b.port(orders);
    b.transition(
        "Spawn",
        (TakeArc::new(orders).named("orders"),),
        (lot.named("lot"),),
        move |n: Lent<u32>| {
            (Truck {
                name: format!("T{n}"),
                bin: filled(&templates, &[*n]),
            },)
        },
    );
    Ok(b.build()?)
}

#[test]
fn a_produced_tokens_inner_nets_are_known_from_its_landing_on() {
    // PROTOCOL.md §7.2, §12.3: an inner net's baseline enabled set is taken
    // when the runtime first knows of it, here at the landing of the outer
    // firing that produced its token. Nothing is sent for the baseline; the
    // first `enabled` reports the first change from it.
    let mut h = H::over(vec![NetEntry::new("hatchery", hatchery)]);
    h.send("load", json!({"net": "hatchery", "threads": 4}));
    h.send("inject", json!({"place": "Orders", "token": 4}));
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "nested", "landed", "enabled", "#3"],
        "the bin's own `added`, and no `enabled` for it"
    );
    assert_eq!(
        lines[4]["params"],
        threads_told(json!([]), &lines[3]["params"]["marking_stamp"]),
        "the outer net's, for the thread given back"
    );
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Spawn": degree(0, false)}),
        "the outer net's"
    );
    let bin = held(&h.result("get_state", json!({})), "Lot");
    let inner = h.result("get_state", json!({"nested_id": bin["nested_id"]}));
    assert_eq!(inner["transitions"]["Move"]["enabled"], true);

    let lines = but_threads(h.send("fire", json!({"wait": true})));
    assert_eq!(tags(&lines), ["nested", "nested", "nested", "#6"]);
    assert_eq!(lines[0]["params"]["event"]["method"], "launched");
    assert_eq!(lines[1]["params"]["event"]["method"], "enabled");
    assert_eq!(
        lines[1]["params"]["event"]["params"]["transitions"],
        json!({"Move": degree(0, false)}),
        "Move was enabled from the landing on, and is not from its launch"
    );
    assert_eq!(lines[2]["params"]["event"]["method"], "landed");
}

/// The transit net, the conformance net of PROTOCOL.md §11, included as
/// the example binary includes it.
#[path = "../../petritype/examples/transit/net.rs"]
#[allow(dead_code)]
mod transit_net;

#[test]
fn a_parameter_value_decodes_by_its_registered_type() {
    // PROTOCOL.md §6.4: `destination` is `Destination(Option<Location>)`,
    // so a station or `null`, in either order, and never a number.
    let mut h = H::over(vec![NetEntry::new("transit", |_: &Params| {
        transit_net::build_city()
            .map(|city| city.net)
            .map_err(|error| LoadError::Other(error.to_string()))
    })]);
    h.send("load", json!({"net": "transit", "threads": 4}));
    for value in [json!("Airport"), json!(null), json!("Harbour"), json!(null)] {
        let lines = h.send("set_param", json!({"param": "destination", "value": value}));
        assert_eq!(tags(&lines)[0], "param_changed", "{value}: {lines:#?}");
        assert!(lines.last().unwrap().get("result").is_some(), "{value}");
    }
    for value in [json!(3), json!("Nowhere"), json!(["Airport"])] {
        assert_eq!(
            h.error("set_param", json!({"param": "destination", "value": value})),
            "invalid_params",
            "{value}"
        );
    }
}

/// `rivals`: `Left` and `Right` compete for `Pool`, which holds six tokens,
/// under round robin.
fn rivals(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let pool = b.place::<u32>("Pool");
    let out = b.place::<u32>("Out");
    b.seed(pool, 0..6);
    b.transition(
        "Left",
        (TakeArc::new(pool).named("pool"),),
        (out.named("out").passing_on("pool"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.transition(
        "Right",
        (TakeArc::new(pool).named("pool"),),
        (out.named("out").passing_on("pool"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.tie_break(TieBreak::RoundRobin);
    Ok(b.build()?)
}

/// `carousel`: `Spin` can always fire, putting back what it takes, and
/// `Desk` holds one bare worker, `Todo` (two jobs) `-Work-> Done`. The load
/// parameter `stepping` is the desk's rule, by its protocol name; the
/// core's default, inner first, as built.
fn carousel(params: &Params) -> Result<Net, LoadError> {
    carousel_at(params, None)
}

/// [`carousel`], with the transition function of `Spin` held at `gate` when
/// there is one.
fn carousel_at(params: &Params, gate: Option<Gate>) -> Result<Net, LoadError> {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1, 2]);
    inner.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let worker = inner.build()?;
    let mut b = NetBuilder::new();
    let wheel = b.place::<u32>("Wheel");
    let desk = b.place_nested::<Net>("Desk");
    b.seed(wheel, [0]);
    b.seed(desk, [worker]);
    b.transition(
        "Spin",
        (TakeArc::new(wheel).named("wheel"),),
        (wheel.named("wheel"),),
        move |n: Lent<u32>| {
            if let Some(gate) = &gate {
                gate.pass();
            }
            (*n + 1,)
        },
    );
    b.stepping(desk, rule(params.get("stepping").and_then(Value::as_str)));
    Ok(b.build()?)
}

/// A stepping rule by its protocol name, inner first for none.
fn rule(name: Option<&str>) -> Stepping {
    match name {
        Some("take_turns") => Stepping::TakeTurns,
        Some("outer_first") => Stepping::OuterFirst,
        Some("passive") => Stepping::Passive,
        _ => Stepping::InnerFirst,
    }
}

fn policies_registry() -> Vec<NetEntry> {
    vec![
        NetEntry::new("rivals", rivals),
        NetEntry::new("carousel", carousel)
            .param(ParamSpec::new("stepping", "String").default("inner_first")),
    ]
}

/// What each firing in `lines` was, by its landing: an outer one by its
/// transition, an inner one as `inside/` and its transition.
fn firings(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|line| match line["method"].as_str()? {
            "landed" => Some(line["params"]["transition"].as_str()?.to_owned()),
            "nested" if line["params"]["event"]["method"] == "landed" => Some(format!(
                "inside/{}",
                line["params"]["event"]["params"]["transition"].as_str()?
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn a_fire_follows_the_loaded_net_s_tie_break_and_stepping_rules() {
    // Round robin: the choice the runner launches moves the cursor.
    let mut h = H::over(policies_registry());
    h.send("load", json!({"net": "rivals", "threads": 4}));
    let chosen: Vec<Value> = (0..4)
        .map(|_| fired(&mut h)["transition"].clone())
        .collect();
    assert_eq!(chosen, ["Left", "Right", "Left", "Right"]);

    // Inner first, the default: the worker until it is at rest, then the
    // outer net's choice.
    h.send("load", json!({"net": "carousel", "threads": 4}));
    let first = fired(&mut h);
    assert_eq!(
        (&first["transition"], &first["path"]),
        (&json!("Work"), &json!([step("Desk", "1", "")]))
    );
    let rest: Vec<Value> = (0..3)
        .map(|_| fired(&mut h)["transition"].clone())
        .collect();
    assert_eq!(rest, ["Work", "Spin", "Spin"]);

    // Outer first, and passive: the outer net's choice, every time.
    for stepping in ["outer_first", "passive"] {
        h.send(
            "load",
            json!({"net": "carousel", "params": {"stepping": stepping}, "threads": 4}),
        );
        let chosen: Vec<Value> = (0..4)
            .map(|_| fired(&mut h)["transition"].clone())
            .collect();
        assert_eq!(chosen, ["Spin"; 4], "{stepping}");
    }

    // Take turns: the outer net, then the worker, in turn.
    h.send(
        "load",
        json!({"net": "carousel", "params": {"stepping": "take_turns"}, "threads": 4}),
    );
    let first = fired(&mut h);
    assert_eq!(first["transition"], "Spin");
    assert!(first.get("path").is_none(), "an outer firing");
    let second = fired(&mut h);
    assert_eq!(
        (&second["transition"], &second["path"]),
        (&json!("Work"), &json!([step("Desk", "1", "")]))
    );
    let rest: Vec<Value> = (0..4)
        .map(|_| fired(&mut h)["transition"].clone())
        .collect();
    assert_eq!(rest, ["Spin", "Work", "Spin", "Spin"]);

    // A reset is a new net, whose round starts at the outer net.
    h.send(
        "load",
        json!({"net": "carousel", "params": {"stepping": "take_turns"}, "threads": 4}),
    );
    assert_eq!(fired(&mut h)["transition"], "Spin");
    h.send("reset", json!({}));
    assert_eq!(
        fired(&mut h)["transition"],
        "Spin",
        "not the worker, whose turn it was"
    );
}

#[test]
fn a_run_follows_the_loaded_net_s_stepping_rules() {
    for (stepping, expected) in [
        (
            "inner_first",
            vec!["inside/Work", "inside/Work", "Spin", "Spin", "Spin", "Spin"],
        ),
        (
            "take_turns",
            vec!["Spin", "inside/Work", "Spin", "inside/Work", "Spin", "Spin"],
        ),
        ("outer_first", vec!["Spin"; 6]),
        ("passive", vec!["Spin"; 6]),
    ] {
        // The wheel spins for ever: each Spin is held until the test lets
        // it go, and the worker's firings, inside, end within their turn.
        let gate = Gate::new();
        let held = gate.clone();
        let mut h = H::over(vec![
            NetEntry::new("carousel", move |params: &Params| {
                carousel_at(params, Some(held.clone()))
            })
            .param(ParamSpec::new("stepping", "String").default("inner_first")),
        ]);
        h.follow = false;
        h.send(
            "load",
            json!({"net": "carousel", "params": {"stepping": stepping}, "threads": 4}),
        );
        let mut lines = h.send("start", json!({}));
        if expected[0] == "Spin" {
            assert_eq!(tags(&lines), ["#2", "launched", "enabled"], "{stepping}");
        }
        // The worker's firings run on a thread of their own within their
        // turn, which lands them. Each return is told after, and is waited
        // for once the lines of its turn are in, so that the next return
        // heard is the Spin's.
        let inside = |lines: &[Value]| {
            firings(lines)
                .iter()
                .filter(|firing| firing.starts_with("inside/"))
                .count()
        };
        h.wakes.take(inside(&lines));
        while firings(&lines).len() < expected.len() {
            assert!(h.owner.functions_running(), "{stepping}: a Spin is held");
            let more = h.let_one(&gate);
            h.wakes.take(inside(&more));
            lines.extend(more);
        }
        assert_eq!(firings(&lines), expected, "{stepping}");
        h.send("stop", json!({}));
        let lines = h.let_go(&gate, 1);
        assert_eq!(firings(&lines), ["Spin"], "{stepping}: the last one lands");
        assert!(
            !h.owner.functions_running(),
            "{stepping}: and nothing follows"
        );
    }
}

/// The carousel's topology says the desk's rule by its protocol name
/// (PROTOCOL.md §5.1, §12.3), whichever it is, on the desk alone: a place
/// that holds no nets has no rule, and no place has a `passive` field.
#[test]
fn the_stepping_rule_is_written_on_every_place_that_holds_nets() {
    for stepping in ["inner_first", "take_turns", "outer_first", "passive"] {
        let mut h = H::over(policies_registry());
        h.send(
            "load",
            json!({"net": "carousel", "params": {"stepping": stepping}, "threads": 4}),
        );
        let state = h.result("get_state", json!({}));
        let places = &state["topology"]["places"];
        assert_eq!(
            places[0],
            json!({"name": "Wheel", "type_name": "u32", "serializable": false}),
            "{stepping}"
        );
        assert_eq!(
            places[1],
            json!({"name": "Desk", "type_name": "petritype::net::Net", "serializable": false,
                   "nested": true, "stepping": stepping}),
            "{stepping}"
        );
        let worker = held(&state, "Desk");
        let inner = h.result("get_state", json!({"path": worker["path"]}));
        assert!(
            inner["topology"]["places"]
                .as_array()
                .unwrap()
                .iter()
                .all(|place| place.get("stepping").is_none()),
            "the worker's places hold no nets"
        );
    }
    // A place built with no rule has the default, and says so.
    let mut h = H::over(vec![NetEntry::new("hatchery", hatchery)]);
    h.result("load", json!({"net": "hatchery", "threads": 4}));
    let state = h.result("get_state", json!({}));
    assert_eq!(state["topology"]["places"][1]["name"], "Lot");
    assert_eq!(state["topology"]["places"][1]["stepping"], "inner_first");
}

// ----- controls and styles -------------------------------------------------------

/// A light that flips between red and green, styled and filled by its
/// token, and the net's port, where a test injects a colour; a queue whose
/// names are keys; `Done`, keyed and styled; and one control of every kind
/// and action, the slider with code of its own given `Flip` for its node,
/// plus a handler that refuses and one that panics.
fn panel(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let light = b.place::<String>("Light");
    let queue = b.place::<String>("Queue");
    let done = b.place::<String>("Done");
    for place in [light, queue, done] {
        b.serializable(place);
    }
    b.port(light);
    b.style(light, |colour: &String| match colour.as_str() {
        "red" => Style::default().with_fill(Rgb(0xff, 0x63, 0x47)),
        "green" => Style::default().with_fill(Rgb(0x32, 0xcd, 0x32)),
        _ => Style::default(),
    });
    b.place_style(light, PlaceStyle::fill_token());
    b.key(queue, "name", |name: &String| name.clone());
    b.key(done, "name", |name: &String| name.clone());
    b.style(done, |_: &String| {
        Style::default().with_fill(Rgb(0, 0, 0xff))
    });
    b.seed(light, ["red".to_owned()]);
    let flip = b
        .transition(
            "Flip",
            (TakeArc::new(light).named("light"),),
            (light.named("light"),),
            |colour: Lent<String>| (if *colour == "red" { "green" } else { "red" }.to_owned(),),
        )
        .id();
    let serve = b
        .transition(
            "Serve",
            (TakeArc::new(queue).named("queue"),),
            (done.named("done").passing_on("queue"),),
            |name: Lent<String>| (name.pass_on(),),
        )
        .id();
    b.control(Control::fire("flip", "Flip", flip))
        .control(
            Control::inject("join", "+ Join", queue, |value, _| match value {
                Pressing::Text(name) => name,
                _ => "anon".to_owned(),
            })
            .with_kind(ControlKind::Text {
                placeholder: Some("name".into()),
            })?,
        )
        .control(Control::fire("serve", "Serve", serve))
        .control(Control::switch("serving", "Serving", serve))
        .control(
            Control::slider("speed", "Speed", 0.0, 10.0, 0.5, 1.0, |_, _| Ok(None))?
                .with_node(Node::Transition(flip))?,
        )
        .control(Control::select("mode", "Mode", ["a", "b"], "a", |_, _| {
            Ok(None)
        })?)
        .control(Control::button("refuse", "Refuse", |_, _| {
            Err("not now".to_owned())
        }))
        .control(Control::button("panic", "Panic", |_, _| panic!("boom")));
    Ok(b.build()?)
}

fn panel_loaded() -> H {
    let mut h = H::over(vec![NetEntry::new("panel", panel)]);
    h.result("load", json!({"net": "panel", "threads": 4}));
    h
}

/// `topology.controls` in declaration order, `node`, `action` and `config`
/// only where there are some (a node with no action for a control with code
/// of its own given one), `config.value` only for an initial value; the
/// place style on its place; the fill on the token entry.
#[test]
fn get_state_lists_the_controls_and_the_styles() {
    let mut h = panel_loaded();
    let s = h.result("get_state", json!({}));
    assert_eq!(
        s["topology"]["controls"],
        json!([
            {"name": "flip", "label": "Flip", "kind": "button", "node": "Flip", "action": "fire"},
            {"name": "join", "label": "+ Join", "kind": "text", "node": "Queue",
             "action": "inject", "config": {"placeholder": "name"}},
            {"name": "serve", "label": "Serve", "kind": "button", "node": "Serve", "action": "fire"},
            {"name": "serving", "label": "Serving", "kind": "toggle", "node": "Serve",
             "action": "switch", "config": {"value": true}},
            {"name": "speed", "label": "Speed", "kind": "slider", "node": "Flip",
             "config": {"value": 1.0, "start": 0.0, "stop": 10.0, "step": 0.5}},
            {"name": "mode", "label": "Mode", "kind": "select",
             "config": {"value": "a", "options": ["a", "b"]}},
            {"name": "refuse", "label": "Refuse", "kind": "button"},
            {"name": "panic", "label": "Panic", "kind": "button"},
        ])
    );
    let places = &s["topology"]["places"];
    assert_eq!(places[0]["style"], json!({"fill": "token"}));
    assert!(places[1].get("style").is_none() && places[2].get("style").is_none());
    let light = &s["marking"]["places"]["Light"]["tokens"][0];
    assert_eq!(light["fill"], "#ff6347");

    // A net without controls or styles writes neither.
    let mut h = H::loaded("pipeline");
    let s = h.result("get_state", json!({}));
    assert!(s["topology"].get("controls").is_none());
    assert!(
        s["topology"]["places"]
            .as_array()
            .unwrap()
            .iter()
            .all(|place| place.get("style").is_none())
    );
    let tokens = s["marking"]["places"]["Inbox"]["tokens"]
        .as_array()
        .unwrap();
    assert!(tokens.iter().all(|token| token.get("fill").is_none()));
}

/// A press of a control that fires is a `fire` of its transition: its
/// launch told first, then its answer at launch with the stamp after it,
/// then the landing once the transition function returns; the firing is
/// logged and counted as any firing is. A press of any other control tells
/// its events first, as ordinary notifications, then its answer.
#[test]
fn press_runs_the_control_and_tells_its_events_first() {
    let mut h = panel_loaded();
    let lines = h.send("press", json!({"control": "flip"}));
    // Both moments of the firing the press made, each with the enabled set
    // it left: none while Flip has the light, then Flip again.
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "#2", "landed", "enabled"]
    );
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Flip": degree(0, false)})
    );
    assert_eq!(
        lines[4]["params"]["transitions"],
        json!({"Flip": degree(1, false)})
    );
    let launched = find(&lines, "launched");
    assert_eq!(
        (&launched["firing"], &launched["transition"]),
        (&json!(1), &json!("Flip"))
    );
    let landed = find(&lines, "landed");
    assert_eq!(
        (&landed["firing"], &landed["transition"]),
        (&json!(1), &json!("Flip"))
    );
    let produced = landed["produced"][0].as_object().unwrap();
    assert_eq!(produced["fill"], "#32cd32");
    assert!(!produced.contains_key("keys"), "a fill and no keys");
    assert_eq!(
        lines[2]["result"],
        json!({"status": "pressed", "firings": [{"firing": 1, "transition": "Flip"}],
               "marking_stamp": launched["marking_stamp"], "running": false, "running_stamp": 0})
    );
    let log = h.result("get_log", json!({}));
    assert_eq!(log["entries"][0]["transition"], "Flip");
    assert_eq!(log["entries"][0]["firing"], 1);
    assert_eq!(log["entries"][0]["outcome"], "landed");
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["progress"]["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 1, "failed": 0})
    );
    assert_eq!(landed_by_name(&state), json!({"Flip": 1}));
    assert_eq!(state["progress"]["last_landed"], "Flip");

    // An inject control: an `added` with its keys, `enabled` as it changed.
    let lines = h.send("press", json!({"control": "join", "value": "Ada"}));
    assert_eq!(tags(&lines), ["added", "enabled", "#5"]);
    let added = find(&lines, "added");
    assert_eq!(
        (&added["place"], &added["keys"]),
        (&json!("Queue"), &json!({"name": "Ada"}))
    );
    assert!(added.get("fill").is_none(), "Queue has no style");
    assert_eq!(
        find(&lines, "enabled")["transitions"],
        json!({"Serve": degree(1, false)}),
        "Flip was enabled already, and is not told again"
    );

    // Into a place keyed and styled: the fill and the keys.
    let lines = h.send("press", json!({"control": "serve"}));
    let produced = &find(&lines, "landed")["produced"][0];
    assert_eq!(
        (&produced["fill"], &produced["keys"]),
        (&json!("#0000ff"), &json!({"name": "Ada"}))
    );
}

#[test]
fn an_inject_into_a_styled_place_carries_its_fill() {
    let mut h = panel_loaded();
    let lines = h.send("inject", json!({"place": "Light", "token": "green"}));
    assert_eq!(find(&lines, "added")["fill"], "#32cd32");
    let lines = h.send("inject", json!({"place": "Light", "token": "blue"}));
    assert!(
        find(&lines, "added").get("fill").is_none(),
        "a style without a fill sends none"
    );
}

/// `nothing` with the control's reason, and the net untouched; a press of
/// a control whose transition is not enabled is refused as its `fire` is.
#[test]
fn a_press_that_does_nothing_says_why() {
    let mut h = panel_loaded();
    let lines = h.send("press", json!({"control": "serve"}));
    assert_eq!(tags(&lines), ["#2"], "no event");
    assert_eq!(lines[0]["error"]["code"], "not_enabled", "{lines:?}");
    let message = lines[0]["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("\"Serve\"") && message.ends_with("is not enabled: no binding"),
        "{message}"
    );
    assert!(
        !message.contains("TransitionId"),
        "a transition is named by its name alone: {message}"
    );
    assert_eq!(h.result("get_state", json!({}))["marking_stamp"], 0);
    assert_eq!(
        h.result("press", json!({"control": "mode", "value": "b"})),
        json!({"status": "nothing", "reason": "mode has nothing to do", "marking_stamp": 0,
               "running": false, "running_stamp": 0})
    );
}

#[test]
fn a_toggle_sends_its_state_and_the_switch_follows() {
    let mut h = panel_loaded();
    let lines = h.send("press", json!({"control": "serving", "value": false}));
    assert_eq!(tags(&lines), ["switched", "#2"]);
    assert_eq!(find(&lines, "switched")["switched_on"], false);
    assert_eq!(
        h.result("press", json!({"control": "speed", "value": 10}))["status"],
        "nothing",
        "an integer is a number, and the stop is in range"
    );
}

#[test]
fn press_errors() {
    let mut h = panel_loaded();
    for (params, code) in [
        (json!({}), "invalid_params"),
        (json!({"control": 3}), "invalid_params"),
        (json!({"control": "nope"}), "unknown_control"),
        (json!({"control": "flip", "value": true}), "invalid_params"),
        (json!({"control": "join", "value": 7}), "invalid_params"),
        (json!({"control": "join"}), "invalid_params"),
        (
            json!({"control": "join", "value": ["Ada"]}),
            "invalid_params",
        ),
        (
            json!({"control": "serving", "value": "on"}),
            "invalid_params",
        ),
        (json!({"control": "speed", "value": 10.5}), "invalid_params"),
        (json!({"control": "mode", "value": "c"}), "invalid_params"),
        (
            json!({"control": "flip", "path": [step("Light", "0", "")]}),
            "invalid_params",
        ),
        (json!({"control": "refuse"}), "internal"),
        (json!({"control": "panic"}), "internal"),
    ] {
        assert_eq!(h.error("press", params.clone()), code, "{params}");
    }
    // A button pressed with `null` is pressed with no value.
    assert_eq!(
        h.answer("press", json!({"control": "flip", "value": null}))["status"],
        "pressed"
    );
}

#[test]
fn a_refused_press_says_what_the_handler_said() {
    let mut h = panel_loaded();
    let lines = h.send("press", json!({"control": "refuse"}));
    assert_eq!(lines[0]["error"]["message"], "not now");
    let lines = h.send("press", json!({"control": "panic"}));
    let message = lines[0]["error"]["message"].as_str().unwrap();
    assert!(message.contains("boom"), "{message}");
    // The net goes on after a handler panicked.
    assert_eq!(
        h.answer("press", json!({"control": "flip"}))["status"],
        "pressed"
    );
}

/// A bay: a bare net whose port `Slot` holds `n`.
fn bay(n: u32) -> Net {
    let mut b = NetBuilder::new();
    let slot = b.place::<u32>("Slot");
    b.port(slot);
    b.seed(slot, [n]);
    b.build().expect("a bay")
}

/// `Bays`, a place of nets holding the bay of 1; the control `swap` puts
/// the bay of 9 in place of the front bay, and `renew` sets `Bays` to the
/// bay of 5.
fn garage(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let bays = b.place_nested::<Net>("Bays");
    b.seed(bays, [bay(1)]);
    b.control(Control::button("swap", "Swap", move |_, net| {
        let front = net.tokens(bays.id()).next().map(|(token, _)| token);
        Ok(front.map(|token| Command::replace(bays, token, bay(9))))
    }));
    b.control(Control::button("renew", "Renew", move |_, _| {
        Ok(Some(Command::set_tokens(bays, [bay(5)])))
    }));
    Ok(b.build()?)
}

/// The nested id of the net in the front token of `Bays`.
fn front_bay(h: &mut H) -> String {
    h.result("get_state", json!({}))["marking"]["places"]["Bays"]["tokens"][0]["nets"][0]
        ["nested_id"]
        .as_str()
        .expect("a nested id")
        .to_owned()
}

/// A control's command that puts a net in place of another inside a token
/// is in the log, a `mutated`, or `removed` and `added`, and the owner
/// follows it from there: the new net is read by its nested id, and the
/// old one is gone.
#[test]
fn a_net_a_control_puts_in_place_of_another_is_followed() {
    let mut h = H::over(vec![NetEntry::new("garage", garage)]);
    h.load("garage");
    for (control, told, slot) in [
        ("swap", vec!["mutated"], 9),
        ("renew", vec!["removed", "added"], 5),
    ] {
        let old = front_bay(&mut h);
        let lines = h.send("press", json!({"control": control}));
        let methods: Vec<String> = tags(&lines)
            .into_iter()
            .filter(|tag| !tag.starts_with('#'))
            .collect();
        assert_eq!(methods, told, "{control}: {lines:?}");
        let new = front_bay(&mut h);
        assert_ne!(new, old, "{control}");
        let inner = h.result("get_state", json!({"nested_id": new}));
        assert_eq!(
            inner["marking"]["places"]["Slot"]["tokens"][0]["label"],
            slot.to_string(),
            "{control}"
        );
        assert_eq!(
            h.error("get_state", json!({"nested_id": old})),
            "unknown_net",
            "{control}"
        );
    }
}

// ----- how long an inline transition function took -----------------------------

/// How long each transition function below takes, at least.
const NAP: Duration = Duration::from_millis(10);

/// [`NAP`] as the wire's `duration_ms`.
fn nap_ms() -> f64 {
    NAP.as_secs_f64() * 1000.0
}

/// `In -Nap-> Out`, with `items` in `In`: `Nap` sleeps for [`NAP`], then
/// passes its number on, or refuses 13.
fn napping(items: &[u32]) -> Net {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.seed(input, items.iter().copied());
    b.transition(
        "Nap",
        (TakeArc::new(input).named("input"),),
        (output.named("output"),),
        |n: Lent<u32>| -> Result<(u32,), Refused> {
            std::thread::sleep(NAP);
            if *n == 13 { Err(Refused) } else { Ok((*n,)) }
        },
    );
    b.build().expect("the napping net builds")
}

/// Functions inside, which the call that fires them waits for, and one of
/// the loaded net, each taking [`NAP`]: `cot`, a napping net in a token of
/// `Cots`, with 1 then 13 in it; `den`, the same net as the subnet of the
/// subnet place `Den`; and `tender`, whose `Tend` takes a number from
/// `Ticks` (1, then 13) and reads the `Chart`, sleeping, and refuses 13,
/// with the control `tend` that fires it.
fn sleepy_registry() -> Vec<NetEntry> {
    vec![
        NetEntry::new("cot", |_: &Params| {
            let mut b = NetBuilder::new();
            let cots = b.place_nested::<Net>("Cots");
            b.seed(cots, [napping(&[1, 13])]);
            Ok(b.build()?)
        }),
        NetEntry::new("den", |_: &Params| {
            let mut b = NetBuilder::new();
            b.subnet_place("Den", napping(&[1, 13]));
            Ok(b.build()?)
        }),
        NetEntry::new("tender", |_: &Params| {
            let mut b = NetBuilder::new();
            let ticks = b.place::<u32>("Ticks");
            let chart = b.place::<String>("Chart");
            let done = b.place::<u32>("Done");
            b.seed(ticks, [1, 13]);
            b.seed(chart, ["Rest".to_owned()]);
            let tend = b
                .transition(
                    "Tend",
                    (
                        TakeArc::new(ticks).named("ticks"),
                        ReadArc::new(chart).named("chart"),
                    ),
                    (done.named("done"),),
                    |n: Lent<u32>, _: &String| -> Result<(u32,), Refused> {
                        std::thread::sleep(NAP);
                        if *n == 13 { Err(Refused) } else { Ok((*n,)) }
                    },
                )
                .id();
            b.control(Control::fire("tend", "Tend", tend));
            Ok(b.build()?)
        }),
    ]
}

fn sleepy(net: &str) -> H {
    let mut h = H::over(sleepy_registry());
    h.result("load", json!({"net": net, "threads": 4}));
    h
}

/// The params of the event inside the `nested` line whose event is
/// `method`.
fn nested_event<'a>(lines: &'a [Value], method: &str) -> &'a Value {
    &lines
        .iter()
        .find(|line| line["method"] == "nested" && line["params"]["event"]["method"] == method)
        .unwrap_or_else(|| panic!("no nested {method} in {lines:#?}"))["params"]["event"]["params"]
}

/// The `duration_ms` of a line's params or a log entry.
fn ms(value: &Value) -> f64 {
    value["duration_ms"]
        .as_f64()
        .unwrap_or_else(|| panic!("no duration_ms in {value}"))
}

/// A firing inside a token's net and one inside a subnet are waited for
/// within the `fire` or the tick that fired them: each `landed` and log entry
/// carries the time the transition function took, and so does the log entry
/// of one that failed.
#[test]
fn a_firing_inside_carries_the_time_its_transition_function_took() {
    for net in ["cot", "den"] {
        let mut h = sleepy(net);
        let lines = h.send("fire", json!({"wait": true}));
        let landed = nested_event(&lines, "landed");
        assert!(ms(landed) >= nap_ms(), "{net}: {landed}");
        let lines = h.send("fire", json!({"wait": true}));
        nested_event(&lines, "failed");
        let log = h.result("get_log", json!({}));
        let entries = log["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2, "{net}: {log}");
        assert_eq!(
            (&entries[0]["outcome"], &entries[1]["outcome"]),
            (&json!("landed"), &json!("failed")),
            "{net}"
        );
        for entry in entries {
            assert!(ms(entry) >= nap_ms(), "{net}: {entry}");
        }

        // A run fires inside the same way, one firing a tick.
        let mut h = sleepy(net);
        let lines = h.send("start", json!({}));
        assert!(ms(nested_event(&lines, "landed")) >= nap_ms(), "{net}");
        let log = h.result("get_log", json!({}));
        let entries = log["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2, "{net}: {log}");
        for entry in entries {
            assert!(ms(entry) >= nap_ms(), "{net}: {entry}");
        }
    }
}

/// An outer transition function with a read arc runs off the owner's thread
/// as every outer function does: it is told as `launched`, then `landed` or
/// `failed`, and logged as fired or failed.
#[test]
fn an_outer_transition_function_with_a_read_arc_is_launched_and_landed() {
    let mut h = sleepy("tender");
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "landed", "enabled", "#2"]
    );
    assert_eq!(
        lines[0]["params"]["tokens"],
        json!([{"arc": "ticks", "place": "Ticks", "id": "0", "does": "take"},
               {"arc": "chart", "place": "Chart", "id": "2", "does": "read"}])
    );
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "failed", "enabled", "#3"]
    );
    assert_eq!(
        lines[0]["params"]["tokens"],
        json!([{"arc": "ticks", "place": "Ticks", "id": "1", "does": "take"},
               {"arc": "chart", "place": "Chart", "id": "2", "does": "read"}])
    );
    assert_eq!(
        (&lines[2]["params"]["kind"], &lines[2]["params"]["put_back"]),
        (
            &json!("transition_function"),
            &json!([{"arc": "ticks", "place": "Ticks", "id": "1"}])
        ),
        "the chart, only read, is not put back"
    );
    let log = h.result("get_log", json!({}));
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(
        (&entries[0]["outcome"], &entries[1]["outcome"]),
        (&json!("landed"), &json!("failed"))
    );
    // The chart only read: neither entry names it.
    for entry in entries {
        assert_eq!(
            entry["consumed"].as_array().map(Vec::len),
            Some(1),
            "{entry}"
        );
    }
}

/// A press that fires is a `fire` of its transition, answered at launch:
/// the landing that follows carries the time the transition function took,
/// as any firing's does.
#[test]
fn a_pressed_firing_carries_the_time_its_transition_function_took() {
    let mut h = sleepy("tender");
    let lines = h.send("press", json!({"control": "tend"}));
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "#2", "landed", "enabled"]
    );
    assert!(ms(find(&lines, "landed")) >= nap_ms(), "{lines:#?}");
}

// ----- the net's own code panicking ---------------------------------------------

/// A parameter whose `Clone` panics: a parameter arc copies it while its
/// transition launches, before the transition function runs.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Brittle;

impl Clone for Brittle {
    fn clone(&self) -> Self {
        panic!("brittle")
    }
}

/// `In -Move-> Out`, holding 1 and 2, with a selector that panics.
fn unselecting(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.seed(input, [1, 2]);
    b.transition(
        "Move",
        (TakeArc::new(input).named("input"),),
        (output.named("output").passing_on("input"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.selector(Selector::function("unselecting", (), |_: &[Offered]| {
        panic!("no choice today")
    }));
    Ok(b.build()?)
}

/// `In -Move-> Out`, holding 1 and 2, whose guard panics.
fn unguarded(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.seed(input, [1, 2]);
    b.transition(
        "Move",
        (TakeArc::new(input).named("input"),),
        (output.named("output").passing_on("input"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .guard(Guard::function(
        "no_guard_today",
        ("input",),
        |_: &u32| -> bool { panic!("no guard today") },
    ));
    Ok(b.build()?)
}

/// `In -Read-> Out`, holding 1, where `Read` is handed a `Brittle`
/// parameter and so panics as it launches.
fn brittle(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.seed(input, [1]);
    b.param("brittle", Brittle);
    b.transition(
        "Read",
        (
            TakeArc::new(input).named("input"),
            Param::<Brittle>::named("brittle"),
        ),
        (output.named("output").passing_on("input"),),
        |n: Lent<u32>, _: Brittle| (n.pass_on(),),
    );
    Ok(b.build()?)
}

/// An owner of the three nets above, `name` loaded, with its status cell.
fn panicking(name: &str) -> H {
    let mut h = H::over(vec![
        NetEntry::new("unselecting", unselecting),
        NetEntry::new("unguarded", unguarded),
        NetEntry::new("brittle", brittle),
    ]);
    let lines = h.send("load", json!({"net": name, "threads": 4}));
    assert_eq!(
        lines.last().unwrap()["result"]["status"],
        "loaded",
        "{lines:?}"
    );
    h
}

/// What the net's choice, fired in `h`, is answered with: the error's code
/// and message.
fn refused_fire(h: &mut H) -> (String, String) {
    let lines = h.send("fire", json!({"wait": true}));
    let last = lines.last().expect("an answer");
    assert_eq!(last["id"], h.next.to_string(), "{lines:#?}");
    (
        last["error"]["code"].as_str().expect("an error").to_owned(),
        last["error"]["message"].as_str().unwrap().to_owned(),
    )
}

/// The net's own code panicking in a `fire` of the net's choice, in its
/// selector, its guard or the launch of the transition it chose, fails
/// before any launch: a `net_function_failed` answer naming the panic, the
/// status cell clear, nothing left in flight, and the owner serving on; a
/// run started then stops with `error_type` `panic`.
#[test]
fn the_nets_own_code_panicking_in_a_fire_is_an_error_and_the_owner_serves_on() {
    for (net, said, transition) in [
        ("unselecting", "no choice today", "Move"),
        ("unguarded", "no guard today", "Move"),
        ("brittle", "brittle", "Read"),
    ] {
        let mut h = panicking(net);
        let (code, message) = refused_fire(&mut h);
        assert_eq!(code, "net_function_failed", "{net}");
        assert_eq!(
            message,
            format!("a firing met an error before any launch: the net's own code panicked: {said}"),
            "{net}"
        );
        assert!(lock_status(&h).is_none(), "{net}: the status cell is clear");

        let state = h.result("get_state", json!({}));
        let shown = &state["transitions"][transition];
        assert_eq!(shown["in_flight"], json!([]), "{net}: {state}");
        // A guard that panics says no.
        let enabled = net != "unguarded";
        assert_eq!(shown["enabled"], enabled, "{net}: {state}");

        let lines = h.send("start", json!({}));
        let stopped = find(&lines, "execution_stopped");
        assert_eq!(stopped["reason"], "transition_failed", "{net}");
        assert_eq!(stopped["error_type"], "panic", "{net}");
        assert!(stopped["message"].as_str().unwrap().contains(said), "{net}");
        assert!(lock_status(&h).is_none(), "{net}");
        assert_eq!(h.result("get_state", json!({}))["running"], false);
        assert_eq!(h.result("describe", json!({}))["runtime"], "rust");
    }
}

/// `In -Move-> Out`, holding 1 and 13, both places keyed by the number:
/// `Out`'s key panics on 13, so the landing of the firing that moves 13
/// does, and `In`'s on 99, so an inject of 99 does. `In` is a port.
fn unlucky(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.serializable(input);
    b.serializable(output);
    b.port(input);
    let keyed = |unlucky: u32| {
        move |n: &u32| {
            assert_ne!(*n, unlucky, "no key for {unlucky}");
            *n
        }
    };
    b.key(input, "n", keyed(99));
    b.key(output, "n", keyed(13));
    b.seed(input, [1, 13]);
    b.transition(
        "Move",
        (TakeArc::new(input).named("input"),),
        (output.named("output").passing_on("input"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    Ok(b.build()?)
}

/// A key function that panics as a firing lands, on a token the transition
/// function passed on, fails that firing: nothing lands, the token is back
/// in `In` with its id, a run stops on it, and the owner serves on. One
/// that panics on a token an inject brings refuses it, `invalid_token`, and
/// puts nothing.
#[test]
fn a_key_function_panicking_fails_a_landing_and_refuses_an_inject() {
    let mut h = H::over(vec![NetEntry::new("unlucky", unlucky)]);
    h.send("load", json!({"net": "unlucky", "threads": 4}));
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(answered(&lines)["status"], "landed", "1 lands");

    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        tags(&lines),
        ["launched", "enabled", "failed", "enabled", "#3"],
        "no added"
    );
    let failed = find(&lines, "failed");
    assert_eq!(
        failed["put_back"],
        json!([{"arc": "input", "place": "In", "id": "1"}])
    );
    assert_eq!(
        failed["kind"], "result",
        "the function returned; its result could not be placed"
    );
    let error = failed["error"].as_str().unwrap();
    assert!(
        error.contains("\"Out\"") && error.contains("no key for 13"),
        "{error}"
    );
    assert_eq!(answered(&lines)["status"], "failed");
    assert_eq!(answered(&lines)["kind"], "result");
    assert!(lock_status(&h).is_none(), "the status cell is clear");
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["transitions"]["Move"]["in_flight"],
        json!([]),
        "{state}"
    );
    assert_eq!(
        state["marking"]["places"]["In"]["tokens"],
        json!([{"id": "1", "label": "13", "keys": {"n": 13}}]),
        "13 is back, with its id"
    );
    assert_eq!(state["marking"]["places"]["Out"]["count"], 1);

    let lines = h.send("inject", json!({"place": "In", "token": 99}));
    let last = lines.last().unwrap();
    assert_eq!(last["error"]["code"], "invalid_token", "{lines:#?}");
    let message = last["error"]["message"].as_str().unwrap();
    assert!(message.contains("cannot be read"), "{message}");
    assert!(message.contains("no key for 99"), "{message}");
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["marking"]["places"]["In"]["count"], 1,
        "99 put nowhere"
    );

    let lines = h.send("start", json!({}));
    let stopped = find(&lines, "execution_stopped");
    assert_eq!(stopped["reason"], "transition_failed");
    assert!(
        stopped["message"]
            .as_str()
            .unwrap()
            .contains("no key for 13")
    );
    let state = h.result("get_state", json!({}));
    assert_eq!(state["running"], false);
    assert_eq!(state["marking"]["places"]["In"]["count"], 1);
    assert_eq!(h.result("describe", json!({}))["runtime"], "rust");
}

fn lock_status(h: &H) -> Option<String> {
    longest(
        &h.status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
    .map(|(name, _)| name)
}
