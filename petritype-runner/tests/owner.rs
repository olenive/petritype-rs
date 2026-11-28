//! `Owner` driven directly, with a fixed clock: every method, every error
//! code, and the orderings the protocol promises (DESIGN §19.3.8).

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::control::{Control, ControlKind, Pressed, Value as Pressing};
use petritype::style::{PlaceStyle, Rgb, Style};
use petritype::{
    DrainEdge, Filter, Firing, Inputs, KeyValue, MutateEdge, Nested, Net, NetBuilder, Param,
    PlaceRef, ReadEdge, SnapshotEdge, Stepping, SurveyEdge, TakeEdge, TakeWhereEdge, Templates,
    TieBreak,
};
use petritype_runner::protocol::Request;
use petritype_runner::{
    Hosting, InnerAddress, Input, LoadError, NetEntry, Outgoing, Owner, ParamSpec, Params,
    StatusCell,
};
use serde_json::{Value, json};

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

/// `Inbox -Double-> Mid -Tally(mutates Total)-> Done`, plus `Bad -Fail->`,
/// `Panics -Boom->`, `Odd -Odd->` (a priority that panics), a long `Notes`
/// token and a `limit` parameter. `Inbox`, `Bad` and `Panics` are its
/// ports, where the tests inject.
fn pipeline(_: &Params) -> Result<Net, LoadError> {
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
    b.param(Limit(10));
    b.serializable_param::<Limit>("limit");
    b.transition(
        "Double",
        (TakeEdge(inbox), Param::<Limit>::new()),
        (mid,),
        |n: u32, _: Limit| (n * 2,),
    );
    b.transition(
        "Tally",
        (TakeEdge(mid), MutateEdge(total)),
        (done,),
        |n: u32, total: &mut u64| {
            *total += u64::from(n);
            (n,)
        },
    );
    b.transition(
        "Fail",
        (TakeEdge(bad),),
        (done,),
        |_: u32| -> Result<(u32,), Refused> { Err(Refused) },
    );
    b.transition("Boom", (TakeEdge(panics),), (done,), |_: u32| -> (u32,) {
        panic!("kaboom")
    });
    b.transition("Odd", (TakeEdge(odd),), (done, mid), |n: u32| (n, n))
        .priority(|_| panic!("no priority today"));
    Ok(b.build()?)
}

/// `Inbox -Echo-> Out`, empty, hosted 24/7, `Inbox` its port.
fn watcher(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.serializable(inbox);
    b.port(inbox);
    b.transition("Echo", (TakeEdge(inbox),), (out,), |n: u32| (n,));
    Ok(b.build()?)
}

/// `Ticks -Bump(mutates Counter)->`: only inline firings.
fn bumper(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let ticks = b.place::<u32>("Ticks");
    let counter = b.place::<u64>("Counter");
    b.seed(ticks, [1, 2, 3]);
    b.seed(counter, [0]);
    b.transition(
        "Bump",
        (TakeEdge(ticks), MutateEdge(counter)),
        (),
        |_: u32, c: &mut u64| *c += 1,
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

/// The fixed clock: 2026-10-03T09:35:02.413Z.
fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(1_791_020_102_413)
}

struct H {
    owner: Owner,
    status: StatusCell,
    next: u64,
    /// Run each `Launch` at once and feed it back.
    auto: bool,
    held: Vec<Firing>,
}

impl H {
    fn new() -> H {
        H::over(registry())
    }

    /// An owner over other nets than [`registry`]'s.
    fn over(nets: Vec<NetEntry>) -> H {
        H::watched(nets, Arc::new(Mutex::new(None)))
    }

    /// An owner over `nets` that writes its status in `status`, which the
    /// nets' bodies may hold a copy of.
    fn watched(nets: Vec<NetEntry>, status: StatusCell) -> H {
        H {
            owner: Owner::new(nets, Arc::clone(&status), Duration::from_secs(30)),
            status,
            next: 0,
            auto: true,
            held: Vec::new(),
        }
    }

    fn loaded(net: &str) -> H {
        let mut h = H::new();
        let lines = h.send("load", json!({ "net": net }));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:?}"
        );
        h
    }

    fn feed(&mut self, input: Input) -> Vec<Value> {
        let mut lines = Vec::new();
        for outgoing in self.owner.handle(input, now()) {
            match outgoing {
                Outgoing::Line(line) => {
                    lines.push(serde_json::from_str(&line).expect("every line is JSON"));
                }
                Outgoing::Launch(firing) => {
                    if self.auto {
                        let more = self.feed(Input::Completed(firing.run()));
                        lines.extend(more);
                    } else {
                        self.held.push(firing);
                    }
                }
                Outgoing::Exit => lines.push(json!("EXIT")),
            }
        }
        lines
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.feed(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn land(&mut self) -> Vec<Value> {
        let firing = self.held.remove(0);
        self.feed(Input::Completed(firing.run()))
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

fn find<'a>(lines: &'a [Value], method: &str) -> &'a Value {
    &lines
        .iter()
        .find(|line| line["method"] == method)
        .unwrap_or_else(|| panic!("no {method} in {lines:#?}"))["params"]
}

fn versions(lines: &[Value]) -> Vec<u64> {
    lines
        .iter()
        .filter_map(|l| l["params"]["marking_version"].as_u64())
        .collect()
}

/// Takes the `duration_ms` out of a notification's params or a log entry
/// and returns it: the time a body that ran inline took, read off a real
/// clock, which a test bounds from below and never pins.
fn took(params: &mut Value) -> f64 {
    params
        .as_object_mut()
        .and_then(|params| params.remove("duration_ms"))
        .and_then(|ms| ms.as_f64())
        .unwrap_or_else(|| panic!("no duration_ms in {params}"))
}

// ----- describe and the errors before load -----------------------------------

#[test]
fn describe_works_before_load() {
    let mut h = H::new();
    let d = h.result("describe", json!({}));
    assert_eq!(d["protocol_version"], 2);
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
        "step",
        "start",
        "stop",
        "reset",
        "inject",
        "enable",
        "disable",
        "set_param",
        "get_log",
        "query",
        "distinct",
        "set_filter",
        "press",
    ] {
        assert_eq!(h.error(method, json!({})), "not_loaded", "{method}");
    }
    assert_eq!(tags(&h.send("shutdown", json!({}))), ["#17", "EXIT"]);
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
        json!({"step": "build", "message": "building pipeline", "marking_version": 0, "running": false})
    );
    assert_eq!(
        lines[1]["params"],
        json!({"generation": 1, "reason": "load", "marking_version": 0, "running": false})
    );
    assert_eq!(
        lines[2]["result"],
        json!({"status": "loaded", "generation": 1, "marking_version": 0})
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
    let lines = h.send("load", json!({"net": "panicky"}));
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
    h.send("load", json!({"net": "broken"}));
    let state = h.result("get_state", json!({}));
    assert_eq!(state["net"], "pipeline");
    assert_eq!(state["generation"], 1);
}

#[test]
fn generation_and_marking_version_across_load_and_reset() {
    let mut h = H::loaded("pipeline");
    h.send("step", json!({})); // launched, distributed: version 2
    h.send("disable", json!({"transition": "Fail"})); // toggled: 3
    let state = h.result("get_state", json!({}));
    assert_eq!(
        (
            state["generation"].clone(),
            state["marking_version"].clone()
        ),
        (json!(1), json!(3))
    );

    let lines = h.send("reset", json!({}));
    assert_eq!(tags(&lines), ["reloaded", "#5"]);
    assert_eq!(
        lines[0]["params"],
        json!({"generation": 2, "reason": "reset", "marking_version": 3, "running": false})
    );
    assert_eq!(
        lines[1]["result"],
        json!({"status": "reset", "generation": 2, "marking_version": 3})
    );
    let state = h.result("get_state", json!({}));
    assert_eq!(state["marking"]["places"]["Inbox"]["count"], 2, "rebuilt");
    assert_eq!(state["transitions"]["Fail"]["enabled"], true, "rebuilt");
    assert_eq!(state["progress"]["step_count"], 0);

    h.send("step", json!({}));
    let lines = h.send("load", json!({"net": "watcher"}));
    assert_eq!(lines[1]["params"]["generation"], 3);
    assert_eq!(
        lines[2]["result"],
        json!({"status": "loaded", "generation": 3, "marking_version": 5})
    );
}

// ----- reads ------------------------------------------------------------------

#[test]
fn get_state_has_the_protocol_shape() {
    let mut h = H::loaded("pipeline");
    let s = h.result("get_state", json!({}));
    assert_eq!(s["protocol_version"], 2);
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
        json!({"name": "Double", "detail": {"params": ["owner::Limit"], "detachable": true}})
    );
    assert_eq!(
        s["topology"]["transitions"][1]["detail"]["detachable"],
        false
    );
    let edges = s["topology"]["edges"].as_array().unwrap();
    assert_eq!(
        edges[0],
        json!({"place": "Inbox", "transition": "Double", "direction": "in", "kind": "take"})
    );
    assert_eq!(
        edges[1],
        json!({"place": "Mid", "transition": "Double", "direction": "out"}),
        "one output: no slot"
    );
    assert!(edges.contains(
        &json!({"place": "Total", "transition": "Tally", "direction": "in", "kind": "mutate"})
    ));
    assert!(
        edges
            .contains(&json!({"place": "Mid", "transition": "Odd", "direction": "out", "slot": 1}))
    );
    assert!(
        edges.contains(
            &json!({"place": "Done", "transition": "Odd", "direction": "out", "slot": 0})
        )
    );

    assert_eq!(
        s["transitions"]["Double"],
        json!({"enabled": true, "fireable": true, "in_flight": false, "priority": 0.0})
    );
    assert_eq!(
        s["transitions"]["Odd"],
        json!({"enabled": true, "fireable": false, "in_flight": false}),
        "a priority that panics is omitted"
    );
    assert_eq!(
        s["marking"]["places"]["Inbox"],
        json!({"count": 2, "tokens": [{"id": "0", "label": "1"}, {"id": "1", "label": "2"}]})
    );
    assert_eq!(
        s["progress"],
        json!({"step_count": 0, "last_fired": null, "fired_counts": {}, "last_progress_at": null})
    );
}

/// `Tickets -Serve(surveys Notices, drains Bin)-> Served`: a transition
/// whose two zero-or-more edges read places that start empty (slice 22).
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
        (TakeEdge(tickets), SurveyEdge(notices), DrainEdge(bin)),
        (served,),
        |_: u32, read: Vec<String>, taken: Vec<u32>| (read.len() + taken.len(),),
    );
    Ok(b.build()?)
}

/// The two kinds go out as `"survey"` and `"drain"` (PROTOCOL.md §5.1),
/// with no `filter`; neither holds `Serve` back on an empty place, and a
/// firing lists what the drain took, nothing from an empty one, and nothing
/// the survey read.
#[test]
fn drain_and_survey_edges_go_out_with_their_kinds() {
    let mut h = H::over(vec![NetEntry::new("desk", desk)]);
    h.result("load", json!({"net": "desk"}));
    let s = h.result("get_state", json!({}));
    let edges = s["topology"]["edges"].as_array().unwrap();
    assert_eq!(
        edges[..3],
        [
            json!({"place": "Tickets", "transition": "Serve", "direction": "in", "kind": "take"}),
            json!({"place": "Notices", "transition": "Serve", "direction": "in", "kind": "survey"}),
            json!({"place": "Bin", "transition": "Serve", "direction": "in", "kind": "drain"}),
        ]
    );
    assert_eq!(
        s["topology"]["transitions"][0]["detail"]["detachable"],
        true
    );

    let lines = h.send("inject", json!({"place": "Tickets", "token": 1}));
    assert_eq!(
        find(&lines, "fireable")["transitions"],
        json!(["Serve"]),
        "an empty Notices and an empty Bin hold nothing back"
    );
    let lines = h.send("step", json!({}));
    let launched = find(&lines, "launched");
    assert_eq!(
        launched["consumed"].as_array().unwrap().len(),
        1,
        "{launched}"
    );
    assert_eq!(launched["consumed"][0][0], "Tickets");

    h.send(
        "inject",
        json!({"place": "Notices", "token": "closing early"}),
    );
    h.send("inject", json!({"place": "Bin", "token": 7}));
    h.send("inject", json!({"place": "Tickets", "token": 2}));
    let lines = h.send("step", json!({}));
    let consumed: Vec<&str> = find(&lines, "launched")["consumed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry[0].as_str().unwrap())
        .collect();
    assert_eq!(consumed, ["Tickets", "Bin"], "the notice was only read");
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

/// A lady and a gentleman, bound to their edges by name.
#[derive(Inputs)]
struct Couple {
    lady: Dancer,
    gentleman: Dancer,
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
/// band for the edges that consume nothing; and `Out`. The case declares
/// its one transition, `T`.
fn hall() -> Hall {
    let mut b = NetBuilder::new();
    let floor = b.place::<Dancer>("Floor");
    let radicals = b.place::<u32>("Radicals");
    let ledger = b.place::<u32>("Ledger");
    let clock = b.place::<u32>("Clock");
    let band = b.place::<String>("Band");
    let out = b.place::<String>("Out");
    b.keys(floor, ["role"], |d: &Dancer| [KeyValue::from(d.role)]);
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
    Filter::new().key_in("role", [name])
}

fn couple(a: Dancer, c: Dancer) -> (String,) {
    (format!("{} and {}", a.name, c.name),)
}

/// One case of the order: its net, its transition's consuming edges as
/// `(kind, the role a filter names)` in the order declared, and the tokens
/// a firing takes, edge by edge, each by its place and its place in the
/// seed.
struct Order {
    case: &'static str,
    net: fn(&Params) -> Result<Net, LoadError>,
    edges: &'static [(&'static str, Option<&'static str>)],
    taken: &'static [(&'static str, usize)],
}

const LADY_THEN_GENTLEMAN: &[(&str, Option<&str>)] = &[
    ("take_where", Some("lady")),
    ("take_where", Some("gentleman")),
];

/// A reader may rely on the order of a topology's edges (PROTOCOL.md §5.1,
/// since 2026-11-28): the same on every read, after a reset and in a net
/// built afresh, and a transition's consuming edges in the order its
/// firing's `consumed` names their tokens, through the awkward cases: a
/// keyed take after a plain one and before it, a struct of edges whose
/// literal names its fields in another order, three takes, a failed firing
/// that puts its tokens back, and edges that consume nothing declared
/// between the takes.
#[test]
fn a_transitions_consuming_edges_name_their_tokens_in_the_order_the_topology_lists_them() {
    let cases = [
        Order {
            case: "a plain take before a keyed take",
            net: |_| {
                let mut h = hall();
                let edges = (TakeEdge(h.floor), TakeWhereEdge(h.floor, role("lady")));
                h.b.transition("T", edges, (h.out,), couple);
                Ok(h.b.build()?)
            },
            edges: &[("take", None), ("take_where", Some("lady"))],
            taken: &[("Floor", 0), ("Floor", 1)],
        },
        Order {
            case: "a keyed take before a plain take",
            net: |_| {
                let mut h = hall();
                let edges = (TakeWhereEdge(h.floor, role("lady")), TakeEdge(h.floor));
                h.b.transition("T", edges, (h.out,), couple);
                Ok(h.b.build()?)
            },
            edges: &[("take_where", Some("lady")), ("take", None)],
            taken: &[("Floor", 1), ("Floor", 0)],
        },
        Order {
            case: "a struct of edges written in another order than its fields",
            net: |_| {
                let mut h = hall();
                let edges = (CoupleEdges {
                    gentleman: TakeWhereEdge(h.floor, role("gentleman")),
                    lady: TakeWhereEdge(h.floor, role("lady")),
                },);
                h.b.transition("T", edges, (h.out,), |c: Couple| {
                    (format!("{} and {}", c.lady.name, c.gentleman.name),)
                });
                Ok(h.b.build()?)
            },
            edges: LADY_THEN_GENTLEMAN,
            taken: &[("Floor", 1), ("Floor", 0)],
        },
        Order {
            case: "three plain takes",
            net: |_| {
                let mut h = hall();
                let r = h.radicals;
                h.b.transition(
                    "T",
                    (TakeEdge(r), TakeEdge(r), TakeEdge(r)),
                    (h.out,),
                    |a: u32, b: u32, c: u32| (format!("{a}-{b}-{c}"),),
                );
                Ok(h.b.build()?)
            },
            edges: &[("take", None), ("take", None), ("take", None)],
            taken: &[("Radicals", 0), ("Radicals", 1), ("Radicals", 2)],
        },
        Order {
            case: "a failed firing that puts its tokens back",
            net: |_| {
                let mut h = hall();
                let edges = (
                    TakeWhereEdge(h.floor, role("lady")),
                    TakeWhereEdge(h.floor, role("gentleman")),
                );
                h.b.transition("T", edges, (h.out,), |_: Dancer, _: Dancer| {
                    Err::<(String,), _>(Refused)
                })
                .restore_tokens_on_failure();
                Ok(h.b.build()?)
            },
            edges: LADY_THEN_GENTLEMAN,
            taken: &[("Floor", 1), ("Floor", 0)],
        },
        Order {
            case: "edges that consume nothing declared between the takes",
            net: |_| {
                let mut h = hall();
                let edges = (
                    TakeWhereEdge(h.floor, role("lady")),
                    MutateEdge(h.ledger),
                    SnapshotEdge(h.clock),
                    ReadEdge(h.band),
                    TakeWhereEdge(h.floor, role("gentleman")),
                );
                h.b.transition(
                    "T",
                    edges,
                    (h.out,),
                    |l: Dancer, n: &mut u32, hour: u32, tune: &String, g: Dancer| {
                        *n += 1;
                        (format!("{} and {} at {hour} to {tune}", l.name, g.name),)
                    },
                );
                Ok(h.b.build()?)
            },
            edges: LADY_THEN_GENTLEMAN,
            taken: &[("Floor", 1), ("Floor", 0)],
        },
    ];
    let consuming = ["take", "take_where", "take_all", "drain"];
    for order in cases {
        let case = order.case;
        let loaded = || {
            let mut h = H::over(vec![NetEntry::new("hall", order.net)]);
            h.result("load", json!({"net": "hall"}));
            h
        };
        let mut h = loaded();
        let before = h.result("get_state", json!({}));
        let edges = before["topology"]["edges"].clone();
        let declared: Vec<(&str, Option<&str>)> = edges
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["direction"] == "in" && consuming.contains(&e["kind"].as_str().unwrap()))
            .map(|e| {
                let role = e["filter"]["clauses"][0]["values"][0].as_str();
                (e["kind"].as_str().unwrap(), role)
            })
            .collect();
        assert_eq!(
            declared, order.edges,
            "{case}: the consuming edges, as declared"
        );

        let taken: Vec<Value> = order
            .taken
            .iter()
            .map(|&(place, at)| {
                json!([
                    place,
                    before["marking"]["places"][place]["tokens"][at]["id"]
                ])
            })
            .collect();
        let lines = h.send("step", json!({}));
        let told: Vec<&Value> = lines
            .iter()
            .filter(|line| {
                ["launched", "fired", "failed"].contains(&line["method"].as_str().unwrap_or(""))
            })
            .collect();
        let fails = case.starts_with("a failed");
        assert_eq!(told.len(), if fails { 2 } else { 1 }, "{case}: {lines:#?}");
        for line in told {
            assert_eq!(line["params"]["consumed"], json!(taken), "{case}: {line}");
        }

        let read = |h: &mut H| h.result("get_state", json!({}))["topology"]["edges"].clone();
        assert_eq!(read(&mut h), edges, "{case}: the next read");
        h.result("reset", json!({}));
        assert_eq!(read(&mut h), edges, "{case}: after a reset");
        assert_eq!(read(&mut loaded()), edges, "{case}: built afresh");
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
        json!({"place": "Inbox", "marking_version": 0, "count": 2, "offset": 1, "limit": 5,
               "tokens": [{"id": "1", "label": "2"}], "has_more": false})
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
        json!({"id": "1", "place": "Inbox", "type_name": "u32", "kind": "json", "value": 2})
    );
    let t = h.result("get_token", json!({"id": "2"}));
    assert_eq!(
        t,
        json!({"id": "2", "place": "Total", "type_name": "u64", "kind": "text", "text": "0"})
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
    b.seed(readings, [2.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY]);
    Ok(b.build()?)
}

#[test]
fn a_token_that_holds_a_nan_or_an_infinity_is_text_and_has_no_json() {
    let mut h = H::over(vec![NetEntry::new("gauges", gauges)]);
    h.send("load", json!({"net": "gauges"}));
    let t = h.result("get_token", json!({"id": "0"}));
    assert_eq!(t["kind"], "json");
    assert_eq!(t["value"], 2.5);
    for (id, text) in [("1", "NaN"), ("2", "inf"), ("3", "-inf")] {
        let t = h.result("get_token", json!({ "id": id }));
        assert_eq!(
            t,
            json!({"id": id, "place": "Readings", "type_name": "f64", "kind": "text", "text": text}),
            "no JSON form, where it was json with a null"
        );
    }
    let found = h.result("query", json!({}));
    let json: Vec<Option<&Value>> = found["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|found| found.get("json"))
        .collect();
    assert_eq!(json, [Some(&json!(2.5)), None, None, None]);
}

// ----- the firing cycle ------------------------------------------------------

#[test]
fn step_reports_launched_and_distributed_before_its_response() {
    let mut h = H::loaded("pipeline");
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["launched", "distributed", "fireable", "#2"]);
    assert_eq!(
        lines[0]["params"],
        json!({"transition": "Double", "consumed": [["Inbox", "0"]], "marking_version": 1, "running": false})
    );
    assert_eq!(
        lines[1]["params"],
        json!({"transition": "Double", "produced": [["Mid", "4", "2"]], "duration_ms": 0.0,
               "marking_version": 2, "running": false})
    );
    assert_eq!(
        lines[2]["params"]["transitions"],
        json!(["Double", "Tally"])
    );
    assert_eq!(
        lines[3]["result"],
        json!({"fired": true, "transition": "Double", "marking_version": 2, "running": false})
    );
    assert_eq!(*h.status.lock().unwrap(), None, "cleared on landing");
}

#[test]
fn step_with_nothing_fireable_fires_nothing() {
    let mut h = H::loaded("watcher");
    let lines = h.send("step", json!({}));
    assert_eq!(
        lines,
        [json!({"id": "2", "result": {"fired": false, "marking_version": 0, "running": false}})]
    );
}

#[test]
fn an_inline_firing_is_answered_in_one_handle_as_fired() {
    let mut h = H::loaded("bumper");
    h.auto = false;
    let lines = h.send("step", json!({}));
    assert!(h.held.is_empty(), "nothing to run elsewhere");
    assert_eq!(tags(&lines), ["mutated", "fired", "#2"]);
    assert_eq!(
        lines[0]["params"],
        json!({"place": "Counter", "id": "3", "label": "1", "marking_version": 1, "running": false})
    );
    let mut fired = lines[1]["params"].clone();
    assert!(took(&mut fired) >= 0.0, "the time the body took");
    assert_eq!(
        fired,
        json!({"transition": "Bump", "consumed": [["Ticks", "0"]], "produced": [],
               "marking_version": 2, "running": false})
    );
    assert_eq!(lines[2]["result"]["fired"], true);
}

/// What the status cell held each time a body looked at it, in order.
type Sightings = Arc<Mutex<Vec<Option<(String, SystemTime, Option<InnerAddress>)>>>>;

/// A body's look at the status cell, written in `seen`.
fn look(status: &StatusCell, seen: &Sightings) -> impl Fn() + Clone + Send + Sync + 'static {
    let (status, seen) = (Arc::clone(status), Arc::clone(seen));
    move || seen.lock().unwrap().push(status.lock().unwrap().clone())
}

/// One thing to do, `Todo -<transition>-> Done`, whose body looks at the
/// status cell and, when `fails`, then fails.
fn chore(transition: &str, look: impl Fn() + Send + Sync + 'static, fails: bool) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.seed(todo, [1]);
    b.transition(
        transition,
        (TakeEdge(todo),),
        (done,),
        move |n: u32| -> Result<(u32,), Refused> {
            look();
            if fails { Err(Refused) } else { Ok((n,)) }
        },
    );
    b.build().expect("a chore")
}

/// The `watched` net, whose every body looks at the status cell: `Work` in
/// the net on the `Desk`, `Climb` in the subnet `Level`, `Stow` in the
/// subnet `Hold` of the ship on the `Quay`, all inner first, and the outer
/// `Tally`, with a mutate edge. With `fails`, `Work` fails.
fn watched(status: &StatusCell, seen: &Sightings, fails: bool) -> NetEntry {
    let look = look(status, seen);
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
        let look = look.clone();
        b.transition(
            "Tally",
            (TakeEdge(inbox), MutateEdge(count)),
            (),
            move |_: u32, count: &mut u64| {
                look();
                *count += 1;
            },
        );
        Ok(b.build()?)
    })
}

#[test]
fn the_status_names_a_body_in_an_inner_net_with_its_address_while_it_runs() {
    let status = StatusCell::default();
    let seen = Sightings::default();
    let mut h = H::watched(vec![watched(&status, &seen, false)], Arc::clone(&status));
    h.result("load", json!({"net": "watched"}));

    for (n, transition) in ["Work", "Climb", "Stow", "Tally"].into_iter().enumerate() {
        let step = h.result("step", json!({}));
        assert_eq!(step["transition"], transition);
        let sightings = seen.lock().unwrap().clone();
        assert_eq!(sightings.len(), n + 1, "one look per body");
        let (name, started_at, address) = sightings[n].clone().expect("a body runs");
        assert_eq!(name, transition);
        assert_eq!(started_at, now(), "the time the step was handed");
        match address {
            // The address the step's result gives the same firing.
            Some(address) => {
                assert_eq!(serde_json::to_value(&address.path).unwrap(), step["path"]);
                assert_eq!(address.nested_id, step["nested_id"]);
            }
            None => {
                assert_eq!(
                    transition, "Tally",
                    "a body of the loaded net has no address"
                );
                assert!(step.get("path").is_none());
            }
        }
        assert_eq!(
            *h.status.lock().unwrap(),
            None,
            "cleared once {transition} landed"
        );
    }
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
fn the_status_names_each_inner_body_of_a_run_and_is_clear_after_a_failure() {
    let status = StatusCell::default();
    let seen = Sightings::default();
    let mut h = H::watched(vec![watched(&status, &seen, false)], Arc::clone(&status));
    h.result("load", json!({"net": "watched"}));
    h.send("start", json!({}));
    while h.owner.wants_tick() {
        h.tick();
    }
    let names: Vec<(String, bool)> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|sighting| {
            let (name, _, address) = sighting.clone().expect("a body runs");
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
    assert_eq!(*h.status.lock().unwrap(), None);

    // A body that fails lands too, and the status is cleared.
    let status = StatusCell::default();
    let seen = Sightings::default();
    let mut h = H::watched(vec![watched(&status, &seen, true)], Arc::clone(&status));
    h.result("load", json!({"net": "watched"}));
    let step = h.result("step", json!({}));
    assert_eq!(step["failed"], true);
    let sighting = seen.lock().unwrap()[0].clone().expect("Work runs");
    assert_eq!(sighting.0, "Work");
    let address = sighting.2.expect("in the desk's net");
    assert_eq!(serde_json::to_value(&address.path).unwrap(), step["path"]);
    assert_eq!(*h.status.lock().unwrap(), None, "cleared once Work failed");
}

#[test]
fn reads_are_answered_while_a_body_runs_and_the_rest_wait() {
    let mut h = H::loaded("pipeline");
    h.auto = false;
    let lines = h.send("step", json!({})); // #2
    assert_eq!(tags(&lines), ["launched"]);
    assert_eq!(h.held.len(), 1);
    assert_eq!(
        h.status.lock().unwrap().as_ref().map(|s| s.0.clone()),
        Some("Double".into())
    );
    assert_eq!(
        h.status.lock().unwrap().as_ref().map(|s| s.2.clone()),
        Some(None),
        "a body of the loaded net has no inner address"
    );

    let s = h.result("get_state", json!({})); // #3, at once
    assert_eq!(s["transitions"]["Double"]["in_flight"], true);
    assert_eq!(s["marking"]["places"]["Inbox"]["count"], 1);
    assert_eq!(tags(&h.send("get_log", json!({}))), ["#4"]);
    assert_eq!(tags(&h.send("get_token", json!({"id": "1"}))), ["#5"]);
    assert_eq!(
        tags(&h.send("get_place_tokens", json!({"place": "Inbox"}))),
        ["#6"]
    );
    assert!(
        h.send("disable", json!({"transition": "Fail"})).is_empty(),
        "#7 waits"
    );
    assert!(
        h.send("step", json!({})).is_empty(),
        "#8, a second step, waits"
    );
    assert!(
        h.send("describe", json!({})).len() == 1,
        "#9 reads nothing of the net"
    );

    let lines = h.land();
    // The first step lands and is answered; then #7; then #8 launches
    // Double again (highest priority, declared first) and waits.
    assert_eq!(
        tags(&lines),
        ["distributed", "fireable", "#2", "toggled", "#7", "launched"]
    );
    assert_eq!(versions(&lines), [2, 2, 3, 4]);
    let lines = h.land();
    assert_eq!(tags(&lines), ["distributed", "fireable", "#8"]);
    assert_eq!(lines[2]["result"]["transition"], "Double");
}

/// `reset` and `load` build a new net, and import no marking into the one
/// a body is airborne in: each waits for the landing, as every request but
/// a read does, and then builds its generation.
#[test]
fn reset_and_load_wait_for_a_body_to_land_and_then_build_anew() {
    let mut h = H::loaded("pipeline");
    h.auto = false;
    assert_eq!(tags(&h.send("step", json!({}))), ["launched"]); // #2
    assert!(h.send("reset", json!({})).is_empty(), "#3 waits");
    assert!(
        h.send("load", json!({"net": "pipeline"})).is_empty(),
        "#4 waits"
    );

    let lines = h.land();
    assert_eq!(
        tags(&lines),
        [
            "distributed",
            "fireable",
            "#2",
            "reloaded",
            "#3",
            "load_progress",
            "reloaded",
            "#4"
        ]
    );
    assert_eq!(lines[4]["result"]["generation"], 2);
    assert_eq!(lines[7]["result"]["generation"], 3);
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["marking"]["places"]["Inbox"]["count"], 2,
        "built anew"
    );
    assert_eq!(state["transitions"]["Double"]["in_flight"], false);
}

#[test]
fn start_runs_to_quiescence_and_stops() {
    let mut h = H::loaded("pipeline");
    let lines = h.send("start", json!({}));
    let t = tags(&lines);
    assert_eq!(t[0], "#2", "answered before the run's notifications");
    assert_eq!(
        lines[0]["result"],
        json!({"status": "started", "marking_version": 0, "running": true})
    );
    let mut all = lines;
    while h.owner.wants_tick() {
        all.extend(h.tick());
    }
    assert_eq!(tags(&all).last().unwrap(), "execution_stopped");
    let last = versions(&all).into_iter().max().unwrap();
    assert_eq!(
        all.last().unwrap()["params"],
        json!({"reason": "no_fireable_transitions", "marking_version": last, "running": false})
    );
    let fired: Vec<_> = all
        .iter()
        .filter(|l| l["method"] == "distributed" || l["method"] == "fired")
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
    assert_eq!(s["progress"]["step_count"], 4);
    assert_eq!(s["progress"]["last_fired"], "Tally");
    assert_eq!(
        s["progress"]["fired_counts"],
        json!({"Double": 2, "Tally": 2})
    );
    assert_eq!(
        s["progress"]["last_progress_at"],
        "2026-10-03T09:35:02.413Z"
    );
    // Notifications rose by exactly one each.
    let v = versions(
        &all.into_iter()
            .filter(|l| {
                l.get("method").is_some_and(|m| {
                    !["fireable", "execution_stopped"].contains(&m.as_str().unwrap())
                })
            })
            .collect::<Vec<_>>(),
    );
    assert_eq!(v, (1..=v.len() as u64).collect::<Vec<_>>());
}

#[test]
fn an_inline_run_asks_for_a_tick_between_firings() {
    let mut h = H::loaded("bumper");
    let lines = h.send("start", json!({}));
    assert_eq!(tags(&lines), ["#2", "mutated", "fired"]);
    assert!(h.owner.wants_tick());
    let stop = h.send("stop", json!({}));
    assert_eq!(stop[0]["result"]["status"], "stopped");
    assert!(!h.owner.wants_tick(), "stopped");
    assert!(h.tick().is_empty());
    h.send("start", json!({}));
    h.tick();
    let lines = h.tick();
    assert_eq!(tags(&lines), ["execution_stopped"]);
}

#[test]
fn stop_is_answered_while_a_body_runs_and_the_body_lands_normally() {
    let mut h = H::loaded("pipeline");
    h.auto = false;
    let lines = h.send("start", json!({}));
    assert_eq!(tags(&lines), ["#2", "launched"]);
    let lines = h.send("stop", json!({}));
    assert_eq!(
        lines,
        [
            json!({"id": "3", "result": {"status": "stopped", "marking_version": 1, "running": false}})
        ]
    );
    let lines = h.land();
    assert_eq!(tags(&lines), ["distributed", "fireable"]);
    assert_eq!(lines[0]["params"]["running"], false);
    assert!(h.held.is_empty(), "no next firing");
    assert!(h.tick().is_empty());
}

#[test]
fn a_continuous_net_idles_once_per_spell() {
    let mut h = H::loaded("watcher");
    let lines = h.send("start", json!({}));
    assert_eq!(tags(&lines), ["#2", "idle"]);
    assert_eq!(
        lines[1]["params"],
        json!({"idle_since": "2026-10-03T09:35:02.413Z", "marking_version": 0, "running": true})
    );
    assert!(h.tick().is_empty(), "same spell");
    assert!(h.tick().is_empty(), "same spell");

    let lines = h.send("inject", json!({"place": "Inbox", "token": 7}));
    assert_eq!(
        tags(&lines),
        [
            "added",
            "fireable",
            "#3",
            "launched",
            "distributed",
            "fireable",
            "idle"
        ]
    );
    assert_eq!(lines.last().unwrap()["params"]["running"], true);
    assert!(h.tick().is_empty());
    let s = h.result("get_state", json!({}));
    assert_eq!(s["running"], true);
    assert_eq!(s["marking"]["places"]["Out"]["count"], 1);
}

#[test]
fn a_failing_body_stops_a_run() {
    let mut h = H::loaded("pipeline");
    for t in ["Double", "Tally"] {
        h.send("disable", json!({ "transition": t }));
    }
    h.send("inject", json!({"place": "Bad", "token": 1}));
    let lines = h.send("start", json!({}));
    assert_eq!(
        tags(&lines),
        ["#5", "launched", "failed", "fireable", "execution_stopped"]
    );
    assert_eq!(
        lines[2]["params"],
        json!({"transition": "Fail", "error": "refused", "restored": false,
               "consumed": [["Bad", "4"]], "marking_version": 5, "running": true})
    );
    assert_eq!(
        lines[4]["params"],
        json!({"reason": "transition_failed", "error_type": "error", "message": "refused",
               "marking_version": 5, "running": false})
    );
    let log = h.result("get_log", json!({}));
    assert_eq!(
        log["entries"][0],
        json!({"seq": 1, "transition": "Fail", "started_at": "2026-10-03T09:35:02.413Z",
               "duration_ms": 0.0, "outcome": "failed", "consumed": [["Bad", "4"]],
               "produced": [], "error": "refused", "restored": false})
    );
    let s = h.result("get_state", json!({}));
    assert_eq!(s["progress"]["step_count"], 0, "a failure is not progress");
}

/// `In` holding one token and feeding `T1` to `T4`, whose priorities are
/// NaN, infinity, minus infinity and 3.5, each putting into `Out`: the
/// Python runner's `wild-priorities`.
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
        b.transition(name, (TakeEdge(inbox),), (out,), |n: u32| (n,))
            .priority(move |_| priority);
    }
    Ok(b.build()?)
}

#[test]
fn nan_and_infinite_priorities_are_left_out_and_a_nan_is_an_error() {
    let mut h = H::over(vec![NetEntry::new("wild-priorities", wild_priorities)]);
    h.send("load", json!({"net": "wild-priorities"}));
    let lines = h.send("get_state", json!({}));
    let transitions = &lines[0]["result"]["transitions"];
    for name in ["T1", "T2", "T3"] {
        assert_eq!(
            transitions[name],
            json!({"enabled": true, "fireable": true, "in_flight": false}),
            "{name}: no priority that JSON cannot carry, and no null"
        );
    }
    assert_eq!(transitions["T4"]["priority"], 3.5);

    // A NaN priority is an error, where it counted as 0.0 and T2 fired.
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["#3"], "nothing fired, nothing told");
    assert_eq!(lines[0]["error"]["code"], "internal");
    let message = lines[0]["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("\"T1\"") && message.contains("is NaN"),
        "{message}"
    );
    let s = h.result("get_state", json!({}));
    assert_eq!(s["marking"]["places"]["In"]["count"], 1);
    assert_eq!(s["progress"]["step_count"], 0);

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

#[test]
fn a_panicking_body_stops_a_run_as_a_panic() {
    let mut h = H::loaded("pipeline");
    for t in ["Double", "Tally"] {
        h.send("disable", json!({ "transition": t }));
    }
    h.send("inject", json!({"place": "Panics", "token": 1}));
    let lines = h.send("start", json!({}));
    let stopped = find(&lines, "execution_stopped");
    assert_eq!(stopped["error_type"], "panic");
    assert!(stopped["message"].as_str().unwrap().contains("kaboom"));
}

#[test]
fn a_failing_step_is_answered_as_fired() {
    let mut h = H::loaded("pipeline");
    for t in ["Double", "Tally"] {
        h.send("disable", json!({ "transition": t }));
    }
    h.send("inject", json!({"place": "Bad", "token": 1}));
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["launched", "failed", "fireable", "#5"]);
    assert_eq!(lines[3]["result"]["fired"], true);
    assert_eq!(lines[3]["result"]["transition"], "Fail");
}

// ----- input -------------------------------------------------------------------

#[test]
fn inject_adds_a_token_and_answers_with_its_id() {
    let mut h = H::loaded("pipeline");
    let lines = h.send("inject", json!({"place": "Inbox", "token": 5}));
    assert_eq!(tags(&lines), ["added", "#2"]);
    assert_eq!(
        lines[0]["params"],
        json!({"place": "Inbox", "id": "4", "label": "5", "marking_version": 1, "running": false})
    );
    assert_eq!(
        lines[1]["result"],
        json!({"status": "injected", "id": "4", "marking_version": 1})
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

#[test]
fn enable_and_disable_toggle_only_on_change_and_fireable_only_on_change() {
    let mut h = H::loaded("pipeline");
    let lines = h.send("disable", json!({"transition": "Double"}));
    assert_eq!(tags(&lines), ["toggled", "fireable", "#2"]);
    assert_eq!(
        lines[0]["params"],
        json!({"transition": "Double", "enabled": false, "marking_version": 1, "running": false})
    );
    assert_eq!(lines[1]["params"]["transitions"], json!([]));
    assert_eq!(lines[2]["result"], json!({"marking_version": 1}));
    let lines = h.send("disable", json!({"transition": "Double"}));
    assert_eq!(
        lines,
        [json!({"id": "3", "result": {"marking_version": 1}})]
    );

    // Off and on again: toggled twice, but the fireable set is sent each
    // time it differs from the last one sent.
    let lines = h.send("disable", json!({"transition": "Fail"}));
    assert_eq!(
        tags(&lines),
        ["toggled", "#4"],
        "Fail was not fireable anyway"
    );
    let lines = h.send("enable", json!({"transition": "Double"}));
    assert_eq!(tags(&lines), ["toggled", "fireable", "#5"]);
    assert_eq!(lines[1]["params"]["transitions"], json!(["Double"]));
    assert_eq!(
        h.error("enable", json!({"transition": "Nope"})),
        "unknown_transition"
    );
    assert_eq!(h.error("enable", json!({})), "invalid_params");
}

#[test]
fn set_param_reports_param_changed_under_the_request_name() {
    let mut h = H::loaded("pipeline");
    let lines = h.send(
        "set_param",
        json!({"param": "limit", "value": 3, "transition": "X"}),
    );
    assert_eq!(tags(&lines), ["param_changed", "#2"]);
    assert_eq!(
        lines[0]["params"],
        json!({"param": "limit", "marking_version": 1, "running": false})
    );
    assert_eq!(lines[1]["result"], json!({"marking_version": 1}));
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
    h.send("step", json!({}));
    h.send("step", json!({}));
    h.send("step", json!({}));
    let log = h.result("get_log", json!({}));
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(
        entries[0],
        json!({"seq": 1, "transition": "Double", "started_at": "2026-10-03T09:35:02.413Z",
               "duration_ms": 0.0, "outcome": "fired", "consumed": [["Inbox", "0"]],
               "produced": [["Mid", "4"]]})
    );
    assert_eq!(entries[2]["transition"], "Tally");
    let log = h.result("get_log", json!({"after": 1, "limit": 1}));
    assert_eq!(log["entries"].as_array().unwrap().len(), 1);
    assert_eq!(log["entries"][0]["seq"], 2);
    assert_eq!(h.error("get_log", json!({"after": -1})), "invalid_params");
}

#[test]
fn shutdown_answers_then_exits_even_with_a_body_airborne() {
    let mut h = H::loaded("pipeline");
    h.auto = false;
    h.send("step", json!({}));
    let lines = h.send("shutdown", json!({}));
    assert_eq!(
        lines,
        [
            json!({"id": "3", "result": {"status": "ok"}}),
            json!("EXIT")
        ]
    );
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
    b.param(Lid(false));
    b.serializable_param::<Lid>("lid");
    b.transition(
        "Move",
        (TakeEdge(input),),
        (output,),
        |n: u32| -> Result<(u32,), Refused> { if n == 13 { Err(Refused) } else { Ok((n,)) } },
    )
    .guard(|net: &Net| !net.param::<Lid>().is_some_and(|lid| lid.0));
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
/// takes a parcel into the front truck's bin (a mutate edge, so
/// inline), `Drive` moves a truck from `Lot` to `Gate` (a new token id, the
/// same bin), and `Crush` consumes one at `Gate`, and its bin with it.
/// `Lot` and `Gate` are outer first, so a step drives a truck before its
/// bin moves anything. The depot is declared open, since the tests inject
/// into its bins by path and by nested id: a closed net shields the nets
/// inside it.
fn depot(_: &Params) -> Result<Net, LoadError> {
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
        (TakeEdge(parcels), MutateEdge(lot).reaching(["In"])),
        (),
        |n: u32, truck: &mut Truck| {
            let input = truck.bin.place_ref::<u32>("In").expect("a bin has an In");
            truck.bin.put(input, n);
        },
    );
    b.transition("Drive", (TakeEdge(lot),), (gate,), |truck: Truck| (truck,));
    b.transition("Crush", (TakeEdge(gate),), (), |_: Truck| {});
    b.open();
    Ok(b.build()?)
}

/// `deep`, two levels down: `Shelf` holds a bare net (the middle one) with
/// `In` holding 2 (token 0) and, in its `Box` (token 1), a bare bin
/// holding 1. Nothing fires out here. `Shelf` and `Box` are outer first, so
/// the middle net's own `Move` goes before its bin's. Both nets around the
/// bin are declared open, since the tests inject into it by path.
fn deep(_: &Params) -> Result<Net, LoadError> {
    let mut templates = Templates::new();
    templates.register("Bin", bin);
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.serializable(input);
    b.serializable(output);
    b.seed(input, [2]);
    b.transition("Move", (TakeEdge(input),), (output,), |n: u32| (n,));
    let boxes = b.place_nested::<Net>("Box");
    b.seed(boxes, [filled(&templates, &[1])]);
    b.stepping(boxes, Stepping::OuterFirst);
    b.open();
    let middle = b.build()?;
    let mut b = NetBuilder::new();
    let shelf = b.place_nested::<Net>("Shelf");
    b.seed(shelf, [middle]);
    b.stepping(shelf, Stepping::OuterFirst);
    b.open();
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
    b.transition("Spawn", (TakeEdge(seeds),), (boxes,), move |n: u32| {
        (filled(&made, &[n]),)
    });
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
    let lines = h.send("load", json!({ "net": net }));
    assert_eq!(
        lines.last().unwrap()["result"]["status"],
        "loaded",
        "{lines:?}"
    );
    h
}

/// The first `nets` entry of the front token of `place` in a state.
fn held(state: &Value, place: &str) -> Value {
    state["marking"]["places"][place]["tokens"][0]["nets"][0].clone()
}

/// Ticks a running owner until it stops asking for one.
fn run_out(h: &mut H, mut lines: Vec<Value>) -> Vec<Value> {
    while h.owner.wants_tick() {
        lines.extend(h.tick());
    }
    lines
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
               "template": "Bin", "count": 2})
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
               "params": {"lid": false}, "enabled": {"Move": true}}}),
        "the saved form of PROTOCOL.md §12.5"
    );
    assert!(token.get("path").is_none() && token.get("nested_id").is_none());
}

#[test]
fn a_path_and_a_nested_id_name_the_same_inner_net() {
    let mut h = loaded_over("depot");
    let state = h.result("get_state", json!({}));
    let truck = held(&state, "Lot");
    let by_id = h.result("get_state", json!({"nested_id": truck["nested_id"]}));
    let by_path = h.result("get_state", json!({"path": truck["path"]}));
    assert_eq!(by_id, by_path);
    assert_eq!(
        (
            &by_id["net"],
            &by_id["generation"],
            &by_id["marking_version"]
        ),
        (&json!("bin"), &json!(1), &json!(0)),
        "its name in its token, its first generation, its own version"
    );
    assert_eq!(
        (&by_id["path"], &by_id["nested_id"], &by_id["template"]),
        (&truck["path"], &truck["nested_id"], &json!("Bin"))
    );
    assert_eq!(by_id["marking"]["places"]["In"]["count"], 2);
    assert_eq!(by_id["transitions"]["Move"]["fireable"], true);
    assert_eq!(by_id["progress"]["step_count"], 0);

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
        json!({"place": "In", "marking_version": 0, "count": 2, "offset": 0, "limit": 200,
               "tokens": [{"id": "0", "label": "1"}, {"id": "1", "label": "2"}],
               "has_more": false, "path": truck["path"], "nested_id": truck["nested_id"]})
    );
    assert_eq!(
        h.result("get_token", json!({"id": "1", "path": truck["path"]})),
        json!({"id": "1", "place": "In", "type_name": "u32", "kind": "json", "value": 2,
               "path": truck["path"], "nested_id": truck["nested_id"]})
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
    let mut h = loaded_over("depot");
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
        json!({"status": "injected", "id": "2", "marking_version": 1})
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
        h.error("get_state", json!({"nested_id": "999999"})),
        "unknown_net"
    );
    // The id is read as a number, and only as it is spelled: another
    // spelling of the same number names no net, and neither does a number
    // past `u32::MAX` that no net has (the id is a `u64` since 0.4.0).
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
        h.error("get_log", json!({"nested_id": "999999"})),
        "unknown_net"
    );
    assert_eq!(
        h.error(
            "inject",
            json!({"place": "In", "token": 1, "nested_id": "999999"})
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
/// under an empty name. Declared open, since the test injects inside by
/// path.
fn odd(_: &Params) -> Result<Net, LoadError> {
    fn inside(n: u32) -> Net {
        let mut b = NetBuilder::new();
        let input = b.place::<u32>("In/Out");
        let done = b.place::<u32>("#Done");
        b.serializable(input);
        b.port(input);
        b.seed(input, [n]);
        b.transition("Move/On", (TakeEdge(input),), (done,), |n: u32| (n,));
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
    b.open();
    Ok(b.build()?)
}

#[test]
fn every_name_can_be_spelt_in_a_path() {
    // PROTOCOL.md §12.1: no character in a name has a special meaning, so a
    // place name that holds `/` or starts with `#`, and a net name that
    // does, are named whole in their steps.
    let mut h = H::over(vec![NetEntry::new("odd", odd)]);
    h.result("load", json!({"net": "odd"}));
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

    // A firing inside is told under the same path, and the step says so.
    let lines = h.send("step", json!({}));
    assert_eq!(lines[0]["params"]["path"], crated["path"]);
    assert_eq!(
        lines[0]["params"]["event"]["params"]["transition"],
        "Move/On"
    );
    assert_eq!(
        lines[0]["params"]["event"]["params"]["produced"][0][0],
        "#Done"
    );
    let answer = &lines.last().unwrap()["result"];
    assert_eq!(
        (&answer["transition"], &answer["path"]),
        (&json!("Move/On"), &crated["path"])
    );
    let log = h.result("get_log", json!({"path": crated["path"]}));
    assert_eq!(log["entries"][0]["path"], crated["path"]);
    assert_eq!(log["entries"][0]["consumed"][0][0], "In/Out");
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
    h.result("load", json!({"net": "world"}));
    let level = h.result("get_state", json!({"path": [{"place": "Level"}]}));
    assert_eq!(level["net"], "Level");
    assert_eq!(level["topology"]["places"][0]["port"], true);
    h.result("load", json!({"net": "shelved"}));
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
        ("enable", json!({"transition": "Move", "nested_id": id})),
        ("disable", json!({"transition": "Move", "nested_id": id})),
        (
            "set_param",
            json!({"param": "lid", "value": true, "nested_id": id}),
        ),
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
fn an_inner_event_moves_its_own_net_s_version_and_not_the_outer_one() {
    let mut h = loaded_over("depot");
    let state = h.result("get_state", json!({}));
    let truck = held(&state, "Lot");
    let outer = state["marking_version"].clone();
    let lines = h.send(
        "inject",
        json!({"place": "In", "token": 3, "nested_id": truck["nested_id"]}),
    );
    assert_eq!(tags(&lines), ["nested", "#3"]);
    assert_eq!(
        lines[0]["params"],
        json!({"path": truck["path"], "nested_id": truck["nested_id"],
               "event": {"method": "added", "params": {"place": "In", "id": "2", "label": "3",
                                                       "marking_version": 1, "running": false}},
               "marking_version": outer, "running": false})
    );
    assert_eq!(
        lines[1]["result"],
        json!({"status": "injected", "id": "2", "marking_version": 1,
               "path": truck["path"], "nested_id": truck["nested_id"]}),
        "the version of the net injected into, and its address (PROTOCOL.md §12.3)"
    );
    let lines = h.send(
        "inject",
        json!({"place": "In", "token": 4, "path": truck["path"]}),
    );
    assert_eq!(lines[0]["params"]["event"]["params"]["marking_version"], 2);
    assert_eq!(
        (
            &lines[1]["result"]["path"],
            &lines[1]["result"]["nested_id"]
        ),
        (&truck["path"], &truck["nested_id"]),
        "addressed by its path, it answers with both"
    );
    assert_eq!(lines[0]["params"]["marking_version"], outer);
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["marking_version"], outer,
        "the outer net did not move"
    );
    assert_eq!(
        held(&state, "Lot")["count"],
        4,
        "the hint, read with the outer state"
    );
    assert_eq!(
        h.result("get_state", json!({"nested_id": truck["nested_id"]}))["marking_version"],
        2
    );
}

#[test]
fn a_step_fires_inside_when_the_outer_net_has_nothing() {
    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    let outer = h.result("disable", json!({"transition": "Drive"}))["marking_version"].clone();

    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["nested", "#4"]);
    let mut nested = lines[0]["params"].clone();
    assert!(
        took(&mut nested["event"]["params"]) >= 0.0,
        "the time the body took"
    );
    assert_eq!(
        nested,
        json!({"path": truck["path"], "nested_id": truck["nested_id"],
               "event": {"method": "fired", "params": {
                   "transition": "Move", "consumed": [["In", "0"]], "produced": [["Out", "2", "1"]],
                   "marking_version": 1, "running": false}},
               "marking_version": outer, "running": false})
    );
    assert_eq!(
        lines[1]["result"],
        json!({"fired": true, "transition": "Move", "path": truck["path"],
               "nested_id": truck["nested_id"], "marking_version": outer, "running": false})
    );
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["nested", "nested", "#5"]);
    assert_eq!(lines[1]["params"]["event"]["method"], "fireable");
    assert_eq!(
        lines[1]["params"]["event"]["params"]["transitions"],
        json!([])
    );
    // The yard's bin holds 5, but the yard is passive.
    assert_eq!(
        h.result("step", json!({})),
        json!({"fired": false, "marking_version": outer, "running": false})
    );

    let inner = h.result("get_state", json!({"nested_id": truck["nested_id"]}));
    assert_eq!(inner["progress"]["step_count"], 2);
    assert_eq!(inner["progress"]["last_fired"], "Move");
    assert_eq!(inner["progress"]["fired_counts"], json!({"Move": 2}));
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["progress"],
        json!({"step_count": 0, "last_fired": null, "fired_counts": {}, "last_progress_at": null}),
        "progress is per net: the firings inside its tokens are not the outer net's"
    );
}

#[test]
fn progress_is_per_net() {
    // PROTOCOL.md §5.4: a net's progress counts the firings of its own
    // transitions, by their own names, and a firing in an inner net is
    // counted in that net's progress alone.
    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    h.send("disable", json!({"transition": "Drive"}));
    assert_eq!(h.result("step", json!({}))["nested_id"], truck["nested_id"]);
    h.send("enable", json!({"transition": "Drive"}));
    assert_eq!(h.result("step", json!({}))["transition"], "Drive");
    let progress = h.result("get_state", json!({}))["progress"].clone();
    assert_eq!(
        progress,
        json!({"step_count": 1, "last_fired": "Drive", "fired_counts": {"Drive": 1},
               "last_progress_at": "2026-10-03T09:35:02.413Z"}),
        "the outer net's own firing, and not the bin's"
    );
    let inner = h.result("get_state", json!({"nested_id": truck["nested_id"]}));
    assert_eq!(
        inner["progress"],
        json!({"step_count": 1, "last_fired": "Move", "fired_counts": {"Move": 1},
               "last_progress_at": "2026-10-03T09:35:02.413Z"}),
        "the inner net counts its own, under its own names"
    );
    // A failed inner firing is counted by neither.
    h.send(
        "inject",
        json!({"place": "In", "token": 13, "nested_id": truck["nested_id"]}),
    );
    h.send("disable", json!({"transition": "Crush"}));
    h.send("step", json!({}));
    let failed = h.send("step", json!({}));
    assert_eq!(
        failed.last().unwrap()["result"]["failed"],
        true,
        "{failed:#?}"
    );
    assert_eq!(
        h.result("get_state", json!({}))["progress"]["step_count"],
        1
    );
    assert_eq!(
        h.result("get_state", json!({"nested_id": truck["nested_id"]}))["progress"]["step_count"],
        2
    );
}

#[test]
fn progress_is_per_net_at_two_depths() {
    // `deep`: the middle net's own `Move`, then its bin's, each counted
    // where it fired, and nothing counted out here.
    let mut h = loaded_over("deep");
    let middle = held(&h.result("get_state", json!({})), "Shelf");
    let leaf = held(
        &h.result("get_state", json!({"nested_id": middle["nested_id"]})),
        "Box",
    );
    let fired: Vec<Value> = (0..2)
        .map(|_| h.result("step", json!({}))["nested_id"].clone())
        .collect();
    assert_eq!(
        fired,
        [middle["nested_id"].clone(), leaf["nested_id"].clone()]
    );
    let progress = |h: &mut H, address: Value| h.result("get_state", address)["progress"].clone();
    let at = "2026-10-03T09:35:02.413Z";
    assert_eq!(
        progress(&mut h, json!({})),
        json!({"step_count": 0, "last_fired": null, "fired_counts": {}, "last_progress_at": null})
    );
    let one_move = json!({"step_count": 1, "last_fired": "Move", "fired_counts": {"Move": 1},
                          "last_progress_at": at});
    assert_eq!(
        progress(&mut h, json!({"nested_id": middle["nested_id"]})),
        one_move,
        "the middle net's own Move, not its bin's"
    );
    assert_eq!(progress(&mut h, json!({"path": leaf["path"]})), one_move);
}

#[test]
fn an_inner_fireable_set_follows_the_outer_one_and_only_when_it_changed() {
    let mut h = loaded_over("depot");
    h.send("disable", json!({"transition": "Drive"}));
    assert_eq!(
        tags(&h.send("step", json!({}))),
        ["nested", "#3"],
        "still Move"
    );
    assert_eq!(tags(&h.send("step", json!({}))), ["nested", "nested", "#4"]);
    let lines = h.send("inject", json!({"place": "Parcels", "token": 7}));
    assert_eq!(tags(&lines), ["added", "fireable", "#5"]);
    // `Load` reaches inside: its inner `added` comes before its `mutated`,
    // and the bin's `fireable` after the outer net's.
    let lines = h.send("step", json!({}));
    assert_eq!(
        tags(&lines),
        ["nested", "mutated", "fired", "fireable", "nested", "#6"]
    );
    assert_eq!(lines[0]["params"]["event"]["method"], "added");
    assert_eq!(lines[0]["params"]["event"]["params"]["label"], "7");
    assert_eq!(lines[3]["params"]["transitions"], json!([]));
    // Two `fired` and one `added` in the bin: version 3. A `fireable` moves
    // no version.
    assert_eq!(
        lines[4]["params"]["event"],
        json!({"method": "fireable", "params": {"transitions": ["Move"], "marking_version": 3,
                                                "running": false}})
    );
}

#[test]
fn a_net_an_inner_firing_puts_in_an_inner_place_is_known_from_that_firing_on() {
    // Spawned inside the middle net, the bin has its fireable set taken
    // silently by the step that spawned it, before the step's lines are
    // told, as an inner net that arrives by any other way does: the bin's
    // `added`, lifted with the spawning, announces no set, and its first
    // firing announces the set it left behind. A step that moves plain
    // tokens inside, the commonest, looks for no new net (since
    // 2026-11-28); this one put a token in a place that holds nets, and is
    // looked through.
    let mut h = loaded_over("nursery");
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["nested", "nested", "nested", "#2"]);
    assert_eq!(lines[0]["params"]["event"]["params"]["transition"], "Spawn");
    assert_eq!(lines[1]["params"]["event"]["method"], "added", "the bin's");
    assert_eq!(
        lines[2]["params"]["event"]["params"]["transitions"],
        json!([]),
        "the middle net's set, and none for the bin"
    );
    let bin = &lines[1]["params"]["nested_id"];
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["nested", "nested", "#3"]);
    assert_eq!(&lines[0]["params"]["nested_id"], bin);
    assert_eq!(lines[0]["params"]["event"]["params"]["transition"], "Move");
    assert_eq!(&lines[1]["params"]["nested_id"], bin);
    assert_eq!(
        lines[1]["params"]["event"]["params"]["transitions"],
        json!([]),
        "Move was fireable from the spawning on"
    );
}

#[test]
fn an_injected_tokens_inner_nets_are_known_from_the_inject_on() {
    // An inner net that arrives with an injected token has its fireable set
    // taken silently, as the marking's are at `load`, so its first firing
    // announces the set it left behind (`05_nested_nets.json`, the shuttle).
    let mut h = loaded_over("depot");
    h.send("disable", json!({"transition": "Drive"}));
    h.send("disable", json!({"transition": "Crush"}));
    h.send("step", json!({}));
    h.send("step", json!({}));
    let truck = json!({"name": "T2", "bin": {"template": "Bin", "marking": {"In": [9]},
                                            "params": {}, "enabled": {}}});
    let lines = h.send("inject", json!({"place": "Gate", "token": truck}));
    assert_eq!(
        tags(&lines),
        ["added", "#6"],
        "nothing announced for the bin"
    );
    let bin = held(&h.result("get_state", json!({})), "Gate");
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["nested", "nested", "#8"]);
    assert_eq!(lines[0]["params"]["nested_id"], bin["nested_id"]);
    assert_eq!(lines[0]["params"]["event"]["params"]["transition"], "Move");
    assert_eq!(lines[1]["params"]["nested_id"], bin["nested_id"]);
    assert_eq!(
        lines[1]["params"]["event"]["params"]["transitions"],
        json!([]),
        "Move was fireable from the inject on"
    );
}

#[test]
fn a_moved_token_keeps_its_nested_id_and_a_consumed_one_takes_it_away() {
    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    let lines = h.send("step", json!({}));
    assert_eq!(find(&lines, "launched")["transition"], "Drive");
    assert!(
        !tags(&lines).contains(&"nested".to_owned()),
        "nothing happened inside"
    );

    let state = h.result("get_state", json!({}));
    assert_eq!(state["marking"]["places"]["Lot"]["count"], 0);
    let moved = held(&state, "Gate");
    assert_eq!(moved["nested_id"], truck["nested_id"], "the stable name");
    assert_eq!(
        moved["path"],
        json!([step("Gate", "2", "bin")]),
        "a new place and a new token id: a new path"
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

    let lines = h.send("step", json!({}));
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
        h.result("get_state", json!({"nested_id": fresh["nested_id"]}))["marking_version"],
        0,
        "a new inner net starts its own count"
    );
}

#[test]
fn a_run_fires_inner_nets_and_stops_only_when_nothing_is_fireable_anywhere() {
    let mut h = loaded_over("depot");
    h.send("disable", json!({"transition": "Drive"}));
    let started = h.send("start", json!({}));
    let lines = run_out(&mut h, started);
    let fired: Vec<&Value> = lines
        .iter()
        .filter(|l| l["method"] == "nested" && l["params"]["event"]["method"] == "fired")
        .collect();
    assert_eq!(
        fired.len(),
        2,
        "both of the truck's numbers, none of the passive yard's"
    );
    assert_eq!(
        lines.last().unwrap(),
        &json!({"method": "execution_stopped", "params": {
            "reason": "no_fireable_transitions", "marking_version": lines.last().unwrap()["params"]["marking_version"],
            "running": false}})
    );
}

#[test]
fn a_read_of_a_net_whose_token_a_body_holds_waits_for_the_landing() {
    let mut h = loaded_over("depot");
    let state = h.result("get_state", json!({}));
    let (truck, yard) = (held(&state, "Lot"), held(&state, "Yard"));
    h.auto = false;
    assert_eq!(tags(&h.send("step", json!({}))), ["launched"]);
    assert!(
        h.send("get_state", json!({"nested_id": truck["nested_id"]}))
            .is_empty(),
        "the truck is in the body's hands"
    );
    assert_eq!(
        tags(&h.send("get_state", json!({"nested_id": yard["nested_id"]}))),
        ["#5"],
        "a net no body holds is read at once"
    );
    let lines = h.land();
    assert_eq!(tags(&lines), ["distributed", "fireable", "#3", "#4"]);
    assert_eq!(
        lines[3]["result"]["path"],
        json!([step("Gate", "2", "bin")]),
        "{lines:#?}"
    );
}

#[test]
fn an_inner_failure_is_a_failed_step_and_stops_a_run() {
    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    h.send("disable", json!({"transition": "Drive"}));
    h.send(
        "inject",
        json!({"place": "In", "token": 13, "nested_id": truck["nested_id"]}),
    );
    h.send("step", json!({}));
    h.send("step", json!({}));
    let lines = h.send("step", json!({}));
    let failed = &lines[0]["params"];
    assert_eq!(failed["event"]["method"], "failed");
    assert_eq!(
        (
            &failed["event"]["params"]["error"],
            &failed["event"]["params"]["restored"]
        ),
        (&json!("refused"), &json!(false))
    );
    assert_eq!(
        lines.last().unwrap()["result"],
        json!({"fired": true, "transition": "Move", "failed": true, "path": truck["path"],
               "nested_id": truck["nested_id"],
               "marking_version": lines.last().unwrap()["result"]["marking_version"],
               "running": false})
    );
    let log = h.result("get_log", json!({"nested_id": truck["nested_id"]}));
    let last = log["entries"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(
        (&last["outcome"], &last["error"], &last["path"]),
        (&json!("failed"), &json!("refused"), &truck["path"])
    );

    let mut h = loaded_over("depot");
    let truck = held(&h.result("get_state", json!({})), "Lot");
    h.send("disable", json!({"transition": "Drive"}));
    h.send(
        "inject",
        json!({"place": "In", "token": 13, "nested_id": truck["nested_id"]}),
    );
    let started = h.send("start", json!({}));
    let lines = run_out(&mut h, started);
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

    // Depth two: one wrapper, the full path, the innermost net's version.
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
    assert_eq!(lines[0]["params"]["event"]["params"]["marking_version"], 1);

    // The middle net's own `Move` first, then its inner net's.
    let first = h.result("step", json!({}));
    assert_eq!(
        (&first["transition"], &first["nested_id"]),
        (&json!("Move"), &middle["nested_id"])
    );
    let lines = h.send("step", json!({}));
    assert_eq!(lines[0]["params"]["path"], leaf["path"]);
    assert_eq!(lines[0]["params"]["event"]["method"], "fired");
    assert_eq!(
        lines.last().unwrap()["result"]["nested_id"],
        leaf["nested_id"]
    );
    h.send("step", json!({}));
    assert_eq!(h.result("step", json!({}))["fired"], false);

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

/// Net parameter `wanted`, a class: what `{"key": "class", "param":
/// "wanted"}` accepts.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Wanted(String);

/// `zoo`: `Pen` holds Robin (Bird), Fox (Mammal), Owl (Bird) and Hare
/// (Mammal), tokens 0 to 3; `Yard` is empty; both are serializable, keyed
/// by `name`, `class` and `legs`, and ports, where the tests inject. `Notes` holds one string (token 4) and
/// declares no keys. `Molt` turns the front animal of `Pen` into the other
/// class (a mutate edge, so inline), `Move` takes the front animal of `Pen`
/// into `Yard`, and `Bolt` takes it and fails, putting it back. Parameter
/// `wanted`, `"Bird"`.
fn zoo(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let pen = b.place::<Animal>("Pen");
    let yard = b.place::<Animal>("Yard");
    let notes = b.place::<String>("Notes");
    for place in [pen, yard] {
        b.serializable(place);
        b.port(place);
        b.keys(place, ["name", "class", "legs"], |a: &Animal| {
            [
                a.name.as_str().into(),
                a.class.as_str().into(),
                a.legs.into(),
            ]
        });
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
    b.param(Wanted("Bird".into()));
    b.serializable_param::<Wanted>("wanted");
    b.transition("Molt", (MutateEdge(pen),), (), |a: &mut Animal| {
        a.class = if a.class == "Bird" { "Mammal" } else { "Bird" }.to_owned();
    });
    b.transition("Move", (TakeEdge(pen),), (yard,), |a: Animal| (a,));
    b.transition(
        "Bolt",
        (TakeEdge(pen),),
        (yard,),
        |_: Animal| -> Result<(Animal,), Refused> { Err(Refused) },
    )
    .restore_tokens_on_failure();
    Ok(b.build()?)
}

/// The zoo loaded, every transition but `only` switched off.
fn zoo_with(only: &[&str]) -> H {
    let mut h = H::over(vec![NetEntry::new("zoo", zoo)]);
    let lines = h.send("load", json!({"net": "zoo"}));
    assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
    for transition in ["Molt", "Move", "Bolt"] {
        if !only.contains(&transition) {
            h.send("disable", json!({ "transition": transition }));
        }
    }
    h
}

fn birds() -> Value {
    json!({"clauses": [{"key": "class", "values": ["Bird"]}]})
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
    let mut h = zoo_with(&["Molt", "Move"]);
    let state = h.result("get_state", json!({}));
    let places = &state["topology"]["places"];
    assert_eq!(places[0]["key_names"], json!(["name", "class", "legs"]));
    assert!(places[2].get("key_names").is_none(), "Notes declares none");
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
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines)[..2], ["mutated", "fired"]);
    assert_eq!(
        find(&lines, "mutated")["keys"],
        json!({"name": "Robin", "class": "Mammal", "legs": 2}),
        "the keys as they stand after the change"
    );
    h.send("disable", json!({"transition": "Molt"}));
    let lines = h.send("step", json!({}));
    assert_eq!(
        find(&lines, "distributed")["produced"],
        json!([["Yard", "6", "Animal { name: \"Robin\", class: \"Mammal\", legs: 2 }", null,
                {"name": "Robin", "class": "Mammal", "legs": 2}]]),
        "five elements, the colour null"
    );
    let token = h.result("get_token", json!({"id": "6"}));
    assert!(
        token.get("keys").is_none(),
        "get_token's answer is not a token entry"
    );
}

#[test]
fn under_a_filter_reads_list_and_count_the_matching_tokens() {
    let mut h = zoo_with(&[]);
    let before = h.result("get_state", json!({}))["marking_version"].clone();
    let set = h.result("set_filter", json!({ "filter": birds() }));
    assert_eq!(
        set,
        json!({ "marking_version": before }),
        "it moves nothing"
    );
    let state = h.result("get_state", json!({}));
    let pen = &state["marking"]["places"]["Pen"];
    assert_eq!((&pen["count"], &pen["matching"]), (&json!(4), &json!(2)));
    assert_eq!(ids(&state, "Pen"), ["0", "2"]);
    assert_eq!(
        state["marking"]["places"]["Notes"],
        json!({"count": 1, "matching": 0, "tokens": []}),
        "a place without keys matches no clause"
    );
    assert_eq!(state["marking_version"], before, "versions are the net's");
    assert_eq!(
        ids(&h.result("get_state", json!({"token_limit": 1})), "Pen"),
        ["0"]
    );
    assert_eq!(h.error("get_token", json!({"id": "1"})), "unknown_token");
    assert_eq!(h.result("get_token", json!({"id": "2"}))["place"], "Pen");

    // Cleared: everything again, and no `matching`.
    assert_eq!(
        h.result("set_filter", json!({})),
        json!({ "marking_version": before })
    );
    let state = h.result("get_state", json!({}));
    assert_eq!(ids(&state, "Pen"), ["0", "1", "2", "3"]);
    assert!(state["marking"]["places"]["Pen"].get("matching").is_none());
    assert_eq!(h.result("get_token", json!({"id": "1"}))["place"], "Pen");

    assert_eq!(
        h.error(
            "set_filter",
            json!({"filter": {"clauses": [{"key": "class"}]}})
        ),
        "invalid_params"
    );
    assert_eq!(
        h.error("set_filter", json!({"filter": {"places": ["Moon"]}})),
        "unknown_place"
    );
    assert_eq!(
        h.error("set_filter", json!({"filter": birds(), "nested_id": "77"})),
        "unknown_net"
    );
}

#[test]
fn under_a_filter_firings_list_the_matching_tokens_and_hidden_stands_in() {
    let mut h = zoo_with(&["Move"]);
    h.send("set_filter", json!({ "filter": birds() }));
    // Robin, shown, goes to the yard.
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["launched", "distributed", "#5"]);
    assert_eq!(lines[0]["params"]["consumed"], json!([["Pen", "0"]]));
    assert_eq!(lines[1]["params"]["produced"][0][0], "Yard");
    // Fox, hidden: both pieces still go out, with empty lists.
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["launched", "distributed", "#6"]);
    assert_eq!(lines[0]["params"]["consumed"], json!([]));
    assert_eq!(lines[1]["params"]["produced"], json!([]));
    let v = lines[1]["params"]["marking_version"].as_u64().unwrap();
    assert_eq!(
        lines[0]["params"]["marking_version"].as_u64().unwrap() + 1,
        v,
        "they move the version as ever"
    );

    // An injected mammal is `hidden`, a bird `added`; each moves the version.
    let lines = h.send(
        "inject",
        json!({"place": "Pen", "token": {"name": "Mole", "class": "Mammal", "legs": 4}}),
    );
    assert_eq!(
        lines[0],
        json!({"method": "hidden", "params": {"kind": "added", "place": "Pen",
               "marking_version": v + 1, "running": false}})
    );
    assert_eq!(lines[1]["result"]["marking_version"], v + 1);
    let lines = h.send(
        "inject",
        json!({"place": "Pen", "token": {"name": "Kite", "class": "Bird", "legs": 2}}),
    );
    assert_eq!(find(&lines, "added")["marking_version"], v + 2);
    assert_eq!(find(&lines, "added")["keys"]["name"], "Kite");
}

#[test]
fn a_mutation_that_crosses_the_filter_is_added_or_removed() {
    let mut h = zoo_with(&["Molt"]);
    h.send("set_filter", json!({ "filter": birds() }));
    // Robin turns into a mammal: out of view, although it did not move.
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["removed", "fired", "#5"]);
    assert_eq!(lines[0]["params"]["place"], "Pen");
    assert_eq!(lines[0]["params"]["id"], "0");
    assert_eq!(
        (
            &lines[1]["params"]["consumed"],
            &lines[1]["params"]["produced"]
        ),
        (&json!([]), &json!([]))
    );
    assert_eq!(
        h.result("get_state", json!({}))["marking"]["places"]["Pen"]["matching"],
        1
    );
    // And back into a bird: into view, keys and all.
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["added", "fired", "#7"]);
    assert_eq!(
        lines[0]["params"]["keys"],
        json!({"name": "Robin", "class": "Bird", "legs": 2})
    );
    // Hidden before and after: `hidden`.
    h.send(
        "set_filter",
        json!({"filter": {"clauses": [{"key": "class", "values": ["Fish"]}]}}),
    );
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["hidden", "fired", "#9"]);
    assert_eq!(lines[0]["params"]["kind"], "mutated");
    // Shown before and after: `mutated`.
    h.send(
        "set_filter",
        json!({"filter": {"clauses": [{"key": "legs", "values": [2]}]}}),
    );
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["mutated", "fired", "#11"]);
}

#[test]
fn a_parameter_a_clause_names_brings_tokens_into_and_out_of_view() {
    let mut h = zoo_with(&[]);
    h.send(
        "set_filter",
        json!({"filter": {"clauses": [{"key": "class", "param": "wanted"}]}}),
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
            "#7"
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
    let v = versions(&lines);
    assert!(
        v.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "each a state notification: {v:?}"
    );
    assert_eq!(lines[5]["result"]["marking_version"], v[4]);
    assert_eq!(ids(&h.result("get_state", json!({})), "Pen"), ["1", "3"]);

    // A filter that names no parameter: the change brings nothing.
    h.send("set_filter", json!({ "filter": birds() }));
    let lines = h.send("set_param", json!({"param": "wanted", "value": "Fish"}));
    assert_eq!(tags(&lines), ["param_changed", "#10"]);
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

    h.send("set_filter", json!({"filter": {"places": ["Yard"]}}));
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
        json!({"filter": {"clauses": [{"key": "class", "values": ["Mammal"]}]}}),
    );
    assert_eq!(mammals["count"], 2, "its own filter alone");
    assert_eq!(mammals["matches"][0]["token"]["keys"]["name"], "Fox");
    assert_eq!(
        h.result("query", json!({"filter": {}}))["count"],
        5,
        "an empty filter of its own keeps everything"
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
            json!({"filter": {"clauses": [{"key": "class", "param": "wanted"}]}})
        )["count"],
        2,
        "a clause on a parameter reads it now"
    );
    assert_eq!(
        h.result("get_state", json!({}))["marking"]["places"]["Pen"]["matching"],
        2,
        "the connection's filter is as it was"
    );
    assert_eq!(
        h.error("query", json!({"filter": {"clauses": [{"key": "class"}]}})),
        "invalid_params"
    );
    assert_eq!(
        h.error("query", json!({"filter": {"places": ["Moon"]}})),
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
    let v = h.result("get_state", json!({}))["marking_version"].clone();
    assert_eq!(
        h.result("distinct", json!({"key": "class"})),
        json!({"marking_version": v, "key": "class", "values": ["Bird", "Mammal"]})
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
    let lines = h.send("step", json!({}));
    assert_eq!(find(&lines, "launched")["consumed"], json!([["Pen", "0"]]));
    let failed = find(&lines, "failed");
    assert_eq!(
        (&failed["consumed"], &failed["restored"]),
        (&json!([["Pen", "0"]]), &json!(true))
    );
    // Back, and still shown: the next firing names it.
    h.send("disable", json!({"transition": "Bolt"}));
    h.send("enable", json!({"transition": "Move"}));
    let lines = h.send("step", json!({}));
    assert_eq!(find(&lines, "launched")["consumed"], json!([["Pen", "0"]]));
    // A hidden token's failure names nothing.
    h.send("disable", json!({"transition": "Move"}));
    h.send("enable", json!({"transition": "Bolt"}));
    let lines = h.send("step", json!({}));
    assert_eq!(find(&lines, "launched")["consumed"], json!([]));
    assert_eq!(find(&lines, "failed")["consumed"], json!([]));
}

#[test]
fn set_filter_waits_for_a_landing_and_query_does_not() {
    let mut h = zoo_with(&["Move"]);
    h.auto = false;
    assert_eq!(tags(&h.send("step", json!({}))), ["launched"]);
    let lines = h.send("query", json!({}));
    assert_eq!(tags(&lines), ["#5"], "a read, answered while the body runs");
    assert_eq!(
        lines[0]["result"]["count"], 4,
        "Robin is in the body's hands"
    );
    assert_eq!(tags(&h.send("distinct", json!({"key": "class"}))), ["#6"]);
    assert!(
        h.send("set_filter", json!({ "filter": birds() }))
            .is_empty()
    );
    let lines = h.land();
    assert_eq!(tags(&lines), ["distributed", "#4", "#7"]);
    assert_eq!(
        lines[0]["params"]["produced"][0][0], "Yard",
        "the firing was told through the filter it began under"
    );
    assert_eq!(
        h.result("get_state", json!({}))["marking"]["places"]["Yard"]["matching"],
        1
    );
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
    h.send("disable", json!({"transition": "Drive"}));
    let set = h.result(
        "set_filter",
        json!({"nested_id": truck["nested_id"], "filter": {"places": ["Out"]}}),
    );
    assert_eq!(
        set,
        json!({"marking_version": 0}),
        "the inner net's version"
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
    let lines = h.send("step", json!({}));
    let event = &lines[0]["params"]["event"];
    assert_eq!(event["method"], "fired");
    assert_eq!(event["params"]["consumed"], json!([]));
    assert_eq!(event["params"]["produced"], json!([["Out", "2", "1"]]));
    let lines = h.send(
        "inject",
        json!({"place": "In", "token": 9, "path": truck["path"]}),
    );
    assert_eq!(
        lines[0]["params"]["event"],
        json!({"method": "hidden", "params": {"kind": "added", "place": "In",
               "marking_version": 2, "running": false}})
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
        ["param_changed", "#8"]
    );
}

// ----- protocol gaps and engine policies (2026-10-12) -------------------------

#[test]
fn null_for_an_optional_field_counts_as_absent() {
    // PROTOCOL.md §2, §13.3: `query {filter: null}` is `query {}`,
    // `get_state {token_limit: null}` is `get_state {}`, and so for every
    // optional field of a request.
    let mut h = zoo_with(&[]);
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
    let version = h.result("get_state", json!({}))["marking_version"].clone();
    assert_eq!(
        h.result("set_filter", json!({"filter": null})),
        json!({ "marking_version": version }),
        "cleared"
    );
    assert_eq!(h.result("query", json!({}))["count"], 5);

    // Outer-only methods take a `null` address as none at all.
    let mut h = H::loaded("pipeline");
    let stepped = h.result("step", json!({"path": null, "nested_id": null}));
    assert_eq!(stepped["fired"], true);
    assert_eq!(
        h.result(
            "set_param",
            json!({"param": "limit", "value": 3, "path": null})
        )["marking_version"],
        3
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
    b.transition("Spawn", (TakeEdge(orders),), (lot,), move |n: u32| {
        (Truck {
            name: format!("T{n}"),
            bin: filled(&templates, &[n]),
        },)
    });
    Ok(b.build()?)
}

#[test]
fn a_produced_tokens_inner_nets_are_known_from_its_landing_on() {
    // PROTOCOL.md §7.2, §12.3: an inner net's baseline fireable set is taken
    // when the runtime first knows of it, here at the landing of the outer
    // firing that produced its token. Nothing is sent for the baseline; the
    // first `fireable` reports the first change from it.
    let mut h = H::over(vec![NetEntry::new("hatchery", hatchery)]);
    h.send("load", json!({"net": "hatchery"}));
    h.send("inject", json!({"place": "Orders", "token": 4}));
    let lines = h.send("step", json!({}));
    assert_eq!(
        tags(&lines),
        ["launched", "nested", "distributed", "fireable", "#3"],
        "the bin's own `added`, and no `fireable` for it"
    );
    let bin = held(&h.result("get_state", json!({})), "Lot");
    let inner = h.result("get_state", json!({"nested_id": bin["nested_id"]}));
    assert_eq!(inner["transitions"]["Move"]["fireable"], true);

    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["nested", "nested", "#6"]);
    assert_eq!(lines[0]["params"]["event"]["method"], "fired");
    assert_eq!(
        lines[1]["params"]["event"]["params"]["transitions"],
        json!([]),
        "Move was fireable from the landing on"
    );
}

/// `swapper`: `Lot` holds the truck T1, its bin empty; `Swap` takes a
/// number from `Go`, its port, and puts a new bin holding it in place of
/// the truck's, through a mutate edge: a net nobody has seen before the
/// firing lands, in a token that stays where it is.
fn swapper(_: &Params) -> Result<Net, LoadError> {
    let mut templates = Templates::new();
    templates.register("Bin", bin);
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let go = b.place::<u32>("Go");
    let lot = b.place_nested::<Truck>("Lot");
    b.serializable(go);
    b.serializable(lot);
    b.port(go);
    b.seed(
        lot,
        [Truck {
            name: "T1".into(),
            bin: filled(&templates, &[]),
        }],
    );
    b.transition(
        "Swap",
        (TakeEdge(go), MutateEdge(lot)),
        (),
        move |n: u32, truck: &mut Truck| truck.bin = filled(&templates, &[n]),
    );
    Ok(b.build()?)
}

#[test]
fn a_net_swapped_into_a_lent_token_is_known_from_its_landing_on() {
    // As for a produced token (PROTOCOL.md §7.2, §12.3, the Python runner
    // alike): the new net's baseline is taken at the landing of the firing
    // that put it there, nothing is sent for it, and the first `fireable`
    // reports the first change. No token line carries `nets` (§12.2).
    let mut h = H::over(vec![NetEntry::new("swapper", swapper)]);
    h.send("load", json!({"net": "swapper"}));
    let old = held(&h.result("get_state", json!({})), "Lot")["nested_id"].clone();
    h.send("inject", json!({"place": "Go", "token": 4}));
    let lines = h.send("step", json!({}));
    // The body put 4 into the new bin before it swapped it in: that is the
    // new net's own first event, told under its own id, and no `fireable`
    // follows for it.
    assert_eq!(
        tags(&lines),
        ["nested", "mutated", "fired", "fireable", "#4"]
    );
    assert_eq!(lines[0]["params"]["event"]["method"], "added");
    assert!(lines[1]["params"].get("nets").is_none());
    let bin = held(&h.result("get_state", json!({})), "Lot");
    assert_ne!(bin["nested_id"], old, "a new net");
    assert_eq!(lines[0]["params"]["nested_id"], bin["nested_id"]);
    let inner = h.result("get_state", json!({"nested_id": bin["nested_id"]}));
    assert_eq!(inner["transitions"]["Move"]["fireable"], true);

    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["nested", "nested", "#7"]);
    assert_eq!(lines[0]["params"]["event"]["method"], "fired");
    assert_eq!(
        lines[1]["params"]["event"]["params"]["transitions"],
        json!([]),
        "Move was fireable from the landing on"
    );
}

/// The transit net, the conformance net of PROTOCOL.md §11, included as
/// the example binary includes it.
#[path = "../../petritype/examples/transit/net.rs"]
#[allow(dead_code)]
mod transit_net;

#[test]
fn a_parameter_value_decodes_by_its_registered_type() {
    // PROTOCOL.md §6.4, §11: `destination` is `Destination(Option<Location>)`,
    // so a station or `null`, in either order, and never a number.
    let mut h = H::over(vec![NetEntry::new("transit", |_: &Params| {
        transit_net::build_city()
            .map(|city| city.net)
            .map_err(|error| LoadError::Other(error.to_string()))
    })]);
    h.send("load", json!({"net": "transit"}));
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
    b.transition("Left", (TakeEdge(pool),), (out,), |n: u32| (n,));
    b.transition("Right", (TakeEdge(pool),), (out,), |n: u32| (n,));
    b.tie_break(TieBreak::RoundRobin);
    Ok(b.build()?)
}

/// `carousel`: `Spin` can always fire, putting back what it takes, and
/// `Desk` holds one bare worker, `Todo` (two jobs) `-Work-> Done`. The load
/// parameter `stepping` is the desk's rule, by its protocol name; the
/// core's default, inner first, as built.
fn carousel(params: &Params) -> Result<Net, LoadError> {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1, 2]);
    inner.transition("Work", (TakeEdge(todo),), (done,), |n: u32| (n,));
    let worker = inner.build()?;
    let mut b = NetBuilder::new();
    let wheel = b.place::<u32>("Wheel");
    let desk = b.place_nested::<Net>("Desk");
    b.seed(wheel, [0]);
    b.seed(desk, [worker]);
    b.transition("Spin", (TakeEdge(wheel),), (wheel,), |n: u32| (n + 1,));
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

/// What each firing in `lines` was: an outer one by its transition, an
/// inner one as `inside/` and its transition.
fn firings(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|line| match line["method"].as_str()? {
            "distributed" | "fired" => Some(line["params"]["transition"].as_str()?.to_owned()),
            "nested" if line["params"]["event"]["method"] == "fired" => Some(format!(
                "inside/{}",
                line["params"]["event"]["params"]["transition"].as_str()?
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn a_step_follows_the_loaded_net_s_tie_break_and_stepping_rules() {
    // Round robin: the staged choice moves the cursor as `step` would.
    let mut h = H::over(policies_registry());
    h.send("load", json!({"net": "rivals"}));
    let chosen: Vec<Value> = (0..4)
        .map(|_| h.result("step", json!({}))["transition"].clone())
        .collect();
    assert_eq!(chosen, ["Left", "Right", "Left", "Right"]);

    // Inner first, the default: the worker until it is at rest, inline,
    // then the outer net's choice.
    h.send("load", json!({"net": "carousel"}));
    let first = h.result("step", json!({}));
    assert_eq!(
        (&first["transition"], &first["path"]),
        (&json!("Work"), &json!([step("Desk", "1", "")]))
    );
    let rest: Vec<Value> = (0..3)
        .map(|_| h.result("step", json!({}))["transition"].clone())
        .collect();
    assert_eq!(rest, ["Work", "Spin", "Spin"]);

    // Outer first, and passive: the outer net's choice, every time.
    for stepping in ["outer_first", "passive"] {
        h.send(
            "load",
            json!({"net": "carousel", "params": {"stepping": stepping}}),
        );
        let chosen: Vec<Value> = (0..4)
            .map(|_| h.result("step", json!({}))["transition"].clone())
            .collect();
        assert_eq!(chosen, ["Spin"; 4], "{stepping}");
    }

    // Take turns: the outer net, then the worker, in turn.
    h.send(
        "load",
        json!({"net": "carousel", "params": {"stepping": "take_turns"}}),
    );
    let first = h.result("step", json!({}));
    assert_eq!(first["transition"], "Spin");
    assert!(first.get("path").is_none(), "an outer firing");
    let second = h.result("step", json!({}));
    assert_eq!(
        (&second["transition"], &second["path"]),
        (&json!("Work"), &json!([step("Desk", "1", "")]))
    );
    let rest: Vec<Value> = (0..4)
        .map(|_| h.result("step", json!({}))["transition"].clone())
        .collect();
    assert_eq!(rest, ["Spin", "Work", "Spin", "Spin"]);

    // A reset is a new net, whose round starts at the outer net.
    h.send(
        "load",
        json!({"net": "carousel", "params": {"stepping": "take_turns"}}),
    );
    assert_eq!(h.result("step", json!({}))["transition"], "Spin");
    h.send("reset", json!({}));
    assert_eq!(
        h.result("step", json!({}))["transition"],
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
        let mut h = H::over(policies_registry());
        h.send(
            "load",
            json!({"net": "carousel", "params": {"stepping": stepping}}),
        );
        h.auto = false;
        let mut lines = h.send("start", json!({}));
        if expected[0] == "Spin" {
            assert_eq!(tags(&lines), ["#2", "launched"], "{stepping}");
        }
        while firings(&lines).len() < expected.len() {
            if h.held.is_empty() {
                assert!(h.owner.wants_tick(), "a running net asks to go on");
                lines.extend(h.tick());
            } else {
                lines.extend(h.land());
            }
        }
        assert_eq!(firings(&lines), expected, "{stepping}");
        h.send("stop", json!({}));
        while !h.held.is_empty() {
            h.land();
        }
    }
}

/// The carousel's topology says the desk's rule by its protocol name
/// (PROTOCOL.md §5.1, §12.3), whichever it is, on the desk alone: a place
/// that holds no nets has no rule, and `passive` is not a field any more.
#[test]
fn the_stepping_rule_is_written_on_every_place_that_holds_nets() {
    for stepping in ["inner_first", "take_turns", "outer_first", "passive"] {
        let mut h = H::over(policies_registry());
        h.send(
            "load",
            json!({"net": "carousel", "params": {"stepping": stepping}}),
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
    h.result("load", json!({"net": "hatchery"}));
    let state = h.result("get_state", json!({}));
    assert_eq!(state["topology"]["places"][1]["name"], "Lot");
    assert_eq!(state["topology"]["places"][1]["stepping"], "inner_first");
}

// ----- controls and styles (net-declared controls, 2026-10-16) -----------------

/// A light that flips between red and green, styled and filled by its
/// token, and the net's port, where a test injects a colour; a queue whose
/// names are keys; `Done`, keyed and styled; and one control of every kind
/// and action, plus a handler that refuses and one that panics.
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
        "red" => Style::default().with_colour(Rgb(0xff, 0x63, 0x47)),
        "green" => Style::default().with_colour(Rgb(0x32, 0xcd, 0x32)),
        _ => Style::default(),
    });
    b.place_style(light, PlaceStyle::fill_token());
    b.keys(queue, ["name"], |name: &String| [name.as_str().into()]);
    b.keys(done, ["name"], |name: &String| [name.as_str().into()]);
    b.style(done, |_: &String| {
        Style::default().with_colour(Rgb(0, 0, 0xff))
    });
    b.seed(light, ["red".to_owned()]);
    let flip = b
        .transition("Flip", (TakeEdge(light),), (light,), |colour: String| {
            (if colour == "red" { "green" } else { "red" }.to_owned(),)
        })
        .id();
    let serve = b
        .transition("Serve", (TakeEdge(queue),), (done,), |name: String| (name,))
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
        .control(Control::enable("serving", "Serving", serve))
        .control(Control::slider(
            "speed",
            "Speed",
            0.0,
            10.0,
            0.5,
            1.0,
            |_, _| Ok(Pressed::Applied),
        )?)
        .control(Control::select("mode", "Mode", ["a", "b"], "a", |_, _| {
            Ok(Pressed::Nothing("already so".into()))
        })?)
        .control(Control::button("refuse", "Refuse", |_, _| {
            Err("not now".to_owned())
        }))
        .control(Control::button("panic", "Panic", |_, _| panic!("boom")));
    Ok(b.build()?)
}

fn panel_loaded() -> H {
    let mut h = H::over(vec![NetEntry::new("panel", panel)]);
    h.result("load", json!({"net": "panel"}));
    h
}

/// `topology.controls` in declaration order, `node`, `action` and `config`
/// only where there are some, `config.value` only for an initial value; the
/// place style on its place; the colour on the token entry.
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
             "action": "enable", "config": {"value": true}},
            {"name": "speed", "label": "Speed", "kind": "slider",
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
    assert_eq!(light["color"], "#ff6347");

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
    assert!(tokens.iter().all(|token| token.get("color").is_none()));
}

/// A press's events come first, as ordinary notifications, then its answer
/// with the version after them; a fire is logged and counted as a step is.
#[test]
fn press_runs_the_control_and_tells_its_events_first() {
    let mut h = panel_loaded();
    let lines = h.send("press", json!({"control": "flip"}));
    assert_eq!(tags(&lines), ["fired", "#2"]);
    let fired = find(&lines, "fired");
    assert_eq!(fired["transition"], "Flip");
    let produced = fired["produced"][0].as_array().unwrap();
    assert_eq!(produced.len(), 4, "a colour and no keys: four elements");
    assert_eq!(produced[3], "#32cd32");
    assert_eq!(
        lines[1]["result"],
        json!({"status": "pressed", "marking_version": fired["marking_version"]})
    );
    let log = h.result("get_log", json!({}));
    assert_eq!(log["entries"][0]["transition"], "Flip");
    assert_eq!(log["entries"][0]["outcome"], "fired");
    let progress = h.result("get_state", json!({}))["progress"].clone();
    assert_eq!(progress["step_count"], 1);
    assert_eq!(progress["fired_counts"], json!({"Flip": 1}));
    assert_eq!(progress["last_fired"], "Flip");

    // An inject control: an `added` with its keys, `fireable` as it changed.
    let lines = h.send("press", json!({"control": "join", "value": "Ada"}));
    assert_eq!(tags(&lines), ["added", "fireable", "#5"]);
    let added = find(&lines, "added");
    assert_eq!(
        (&added["place"], &added["keys"]),
        (&json!("Queue"), &json!({"name": "Ada"}))
    );
    assert!(added.get("color").is_none(), "Queue has no style");
    assert_eq!(
        find(&lines, "fireable")["transitions"],
        json!(["Flip", "Serve"])
    );

    // Into a place keyed and styled: the colour fourth, the keys fifth.
    let lines = h.send("press", json!({"control": "serve"}));
    assert_eq!(
        find(&lines, "fired")["produced"][0].as_array().unwrap()[3..],
        [json!("#0000ff"), json!({"name": "Ada"})]
    );
}

#[test]
fn an_inject_into_a_styled_place_carries_its_colour() {
    let mut h = panel_loaded();
    let lines = h.send("inject", json!({"place": "Light", "token": "green"}));
    assert_eq!(find(&lines, "added")["color"], "#32cd32");
    let lines = h.send("inject", json!({"place": "Light", "token": "blue"}));
    assert!(
        find(&lines, "added").get("color").is_none(),
        "a style without a colour sends none"
    );
}

/// `nothing` with the control's reason, and the net untouched.
#[test]
fn a_press_that_does_nothing_says_why() {
    let mut h = panel_loaded();
    let lines = h.send("press", json!({"control": "serve"}));
    assert_eq!(tags(&lines), ["#2"], "no event");
    assert_eq!(
        lines[0]["result"],
        json!({"status": "nothing", "reason": "Serve is not fireable", "marking_version": 0})
    );
    assert_eq!(
        h.result("press", json!({"control": "mode", "value": "b"})),
        json!({"status": "nothing", "reason": "already so", "marking_version": 0})
    );
}

#[test]
fn a_toggle_sends_its_state_and_the_switch_follows() {
    let mut h = panel_loaded();
    let lines = h.send("press", json!({"control": "serving", "value": false}));
    assert_eq!(tags(&lines), ["toggled", "#2"]);
    assert_eq!(find(&lines, "toggled")["enabled"], false);
    assert_eq!(
        h.result("press", json!({"control": "speed", "value": 10}))["status"],
        "pressed",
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
        h.result("press", json!({"control": "flip", "value": null}))["status"],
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
        h.result("press", json!({"control": "flip"}))["status"],
        "pressed"
    );
}

// ----- how long an inline body took --------------------------------------------

/// How long each body below takes, at least.
const NAP: Duration = Duration::from_millis(30);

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
        (TakeEdge(input),),
        (output,),
        |n: u32| -> Result<(u32,), Refused> {
            std::thread::sleep(NAP);
            if n == 13 { Err(Refused) } else { Ok((n,)) }
        },
    );
    b.build().expect("the napping net builds")
}

/// Every kind of body the runner runs inline, each taking [`NAP`]: `cot`, a
/// napping net in a token of `Cots`, with 1 then 13 in it; `den`, the same
/// net as the subnet of the subnet place `Den`; and `tender`, whose `Tend`
/// takes a number from `Ticks` (1, then 13) and mutates `Counter`, sleeping,
/// and refuses 13, with the control `tend` that fires it.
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
            let counter = b.place::<u64>("Counter");
            let done = b.place::<u32>("Done");
            b.seed(ticks, [1, 13]);
            b.seed(counter, [0]);
            let tend = b
                .transition(
                    "Tend",
                    (TakeEdge(ticks), MutateEdge(counter)),
                    (done,),
                    |n: u32, counter: &mut u64| -> Result<(u32,), Refused> {
                        std::thread::sleep(NAP);
                        if n == 13 {
                            return Err(Refused);
                        }
                        *counter += 1;
                        Ok((n,))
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
    h.result("load", json!({ "net": net }));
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

/// A firing inside a token's net and one inside a subnet run inline, inside
/// the step or the tick that fired them: each `fired` and log entry carries
/// the time the body took, and so does the log entry of one that failed.
#[test]
fn a_firing_inside_carries_the_time_its_body_took() {
    for net in ["cot", "den"] {
        let mut h = sleepy(net);
        let lines = h.send("step", json!({}));
        let fired = nested_event(&lines, "fired");
        assert!(ms(fired) >= nap_ms(), "{net}: {fired}");
        let lines = h.send("step", json!({}));
        nested_event(&lines, "failed");
        let log = h.result("get_log", json!({}));
        let entries = log["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2, "{net}: {log}");
        assert_eq!(
            (&entries[0]["outcome"], &entries[1]["outcome"]),
            (&json!("fired"), &json!("failed")),
            "{net}"
        );
        for entry in entries {
            assert!(ms(entry) >= nap_ms(), "{net}: {entry}");
        }

        // A run fires inside the same way, one firing a tick.
        let mut h = sleepy(net);
        let started = h.send("start", json!({}));
        let lines = run_out(&mut h, started);
        assert!(ms(nested_event(&lines, "fired")) >= nap_ms(), "{net}");
        let log = h.result("get_log", json!({}));
        let entries = log["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2, "{net}: {log}");
        for entry in entries {
            assert!(ms(entry) >= nap_ms(), "{net}: {entry}");
        }
    }
}

/// An outer body with a mutate edge runs inside `launch`: its one `fired`
/// and its log entry carry the time it took, and so does the log entry of
/// one that failed.
#[test]
fn an_outer_body_with_a_mutate_edge_carries_the_time_it_took() {
    let mut h = sleepy("tender");
    let lines = h.send("step", json!({}));
    assert_eq!(tags(&lines), ["mutated", "fired", "#2"]);
    assert!(ms(find(&lines, "fired")) >= nap_ms(), "{lines:#?}");
    let lines = h.send("step", json!({}));
    assert!(tags(&lines).contains(&"failed".to_owned()), "{lines:#?}");
    let log = h.result("get_log", json!({}));
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(
        (&entries[0]["outcome"], &entries[1]["outcome"]),
        (&json!("fired"), &json!("failed"))
    );
    for entry in entries {
        assert!(ms(entry) >= nap_ms(), "{entry}");
    }
}

/// A press runs its handler inline: the one firing it made carries the
/// time the press took.
#[test]
fn a_pressed_firing_carries_the_time_its_body_took() {
    let mut h = sleepy("tender");
    let lines = h.send("press", json!({"control": "tend"}));
    assert!(ms(find(&lines, "fired")) >= nap_ms(), "{lines:#?}");
    let log = h.result("get_log", json!({}));
    assert!(ms(&log["entries"][0]) >= nap_ms(), "{log}");
}

// ----- the net's own code panicking ---------------------------------------------

/// A parameter whose `Clone` panics: a parameter edge copies it while its
/// transition launches, before the body runs.
#[derive(Debug)]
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
    b.transition("Move", (TakeEdge(input),), (output,), |n: u32| (n,));
    let mut net = b.build()?;
    net.set_selector(|_, _| panic!("no choice today"));
    Ok(net)
}

/// `In -Move-> Out`, holding 1 and 2, whose guard panics.
fn unguarded(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.seed(input, [1, 2]);
    b.transition("Move", (TakeEdge(input),), (output,), |n: u32| (n,))
        .guard(|_| panic!("no guard today"));
    Ok(b.build()?)
}

/// `In -Read-> Out`, holding 1, where `Read` is handed a `Brittle`
/// parameter and so panics as it launches.
fn brittle(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.seed(input, [1]);
    b.param(Brittle);
    b.transition(
        "Read",
        (TakeEdge(input), Param::<Brittle>::new()),
        (output,),
        |n: u32, _: Brittle| (n,),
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
    let lines = h.send("load", json!({ "net": name }));
    assert_eq!(
        lines.last().unwrap()["result"]["status"],
        "loaded",
        "{lines:?}"
    );
    h
}

/// What a `step` of `h` is answered with: the error's code and message.
fn refused_step(h: &mut H) -> (String, String) {
    let lines = h.send("step", json!({}));
    let last = lines.last().expect("an answer");
    assert_eq!(last["id"], h.next.to_string(), "{lines:#?}");
    (
        last["error"]["code"].as_str().expect("an error").to_owned(),
        last["error"]["message"].as_str().unwrap().to_owned(),
    )
}

/// The net's own code panicking in a `step`, in its selector, its guard or
/// the launch of the transition it chose, is an `internal` answer naming
/// the panic, the status cell is clear, nothing is left in flight, and the
/// owner serves on; a run started then stops with `error_type` `panic`.
/// Until 2026-11-28 each of these ended the process.
#[test]
fn the_nets_own_code_panicking_in_a_step_is_an_error_and_the_owner_serves_on() {
    for (net, said, when, transition) in [
        ("unselecting", "no choice today", "during a step", "Move"),
        ("unguarded", "no guard today", "during a step", "Move"),
        ("brittle", "brittle", "launching \"Read\"", "Read"),
    ] {
        let mut h = panicking(net);
        let (code, message) = refused_step(&mut h);
        assert_eq!(code, "internal", "{net}");
        assert!(message.contains(said), "{net}: {message}");
        assert!(
            message.contains(&format!("panicked {when}")),
            "{net}: {message}"
        );
        assert!(lock_status(&h).is_none(), "{net}: the status cell is clear");

        let state = h.result("get_state", json!({}));
        let shown = &state["transitions"][transition];
        assert_eq!(shown["in_flight"], false, "{net}: {state}");
        // A guard that panics says no.
        let fireable = net != "unguarded";
        assert_eq!(shown["fireable"], fireable, "{net}: {state}");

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
            [petritype::KeyValue::Int(i64::from(*n))]
        }
    };
    b.keys(input, ["n"], keyed(99));
    b.keys(output, ["n"], keyed(13));
    b.seed(input, [1, 13]);
    b.transition("Move", (TakeEdge(input),), (output,), |n: u32| (n,));
    Ok(b.build()?)
}

/// The net's own code panicking as a firing lands, a key of what the body
/// made, or as an inject puts its token in, a key of the token, is an
/// `internal` answer naming the panic, nothing is left in flight, and the
/// owner serves on; a run whose firing's landing panics stops with
/// `error_type` `panic`. Until 2026-11-28 each of these ended the process,
/// where a panic in a step's own choosing was already answered.
#[test]
fn the_nets_own_code_panicking_in_a_landing_or_an_inject_is_an_error_and_the_owner_serves_on() {
    let mut h = H::over(vec![NetEntry::new("unlucky", unlucky)]);
    h.send("load", json!({"net": "unlucky"}));
    let lines = h.send("step", json!({}));
    assert_eq!(lines.last().unwrap()["result"]["fired"], true, "1 lands");

    let (code, message) = refused_step(&mut h);
    assert_eq!(code, "internal");
    assert!(message.contains("panicked landing \"Move\""), "{message}");
    assert!(message.contains("no key for 13"), "{message}");
    assert!(lock_status(&h).is_none(), "the status cell is clear");
    let state = h.result("get_state", json!({}));
    assert_eq!(state["transitions"]["Move"]["in_flight"], false, "{state}");
    assert_eq!(state["marking"]["places"]["In"]["count"], 0);
    assert_eq!(
        state["marking"]["places"]["Out"]["count"], 1,
        "13 placed nowhere"
    );

    let lines = h.send("inject", json!({"place": "In", "token": 99}));
    let last = lines.last().unwrap();
    assert_eq!(last["error"]["code"], "internal", "{lines:#?}");
    let message = last["error"]["message"].as_str().unwrap();
    assert!(message.contains("panicked during an inject"), "{message}");
    assert!(message.contains("no key for 99"), "{message}");
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["marking"]["places"]["In"]["count"], 0,
        "99 put nowhere"
    );

    let lines = h.send("inject", json!({"place": "In", "token": 13}));
    assert_eq!(lines.last().unwrap()["result"]["status"], "injected");
    let lines = h.send("start", json!({}));
    let stopped = find(&lines, "execution_stopped");
    assert_eq!(stopped["reason"], "transition_failed");
    assert_eq!(stopped["error_type"], "panic");
    assert!(
        stopped["message"]
            .as_str()
            .unwrap()
            .contains("no key for 13")
    );
    assert_eq!(h.result("get_state", json!({}))["running"], false);
    assert_eq!(h.result("describe", json!({}))["runtime"], "rust");
}

fn lock_status(h: &H) -> Option<String> {
    h.status
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|(name, _, _)| name.clone())
}
