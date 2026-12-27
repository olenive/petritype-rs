//! A binding function on the wire (PROTOCOL.md §5.1, §5.2, §7.2, §13.5). A
//! transition's topology carries `binding_function` in a filter's shape: a
//! designer's by its name alone, a standard one with its members as
//! declared, `arcs` for `declaration_order` and `even_shares`, `[]` where
//! it names none, `arc` for `as_much_as_fits`, and the designer's
//! `binding_function` for `cut_to_limits`. Each input arc it decides carries
//! `chosen_by: "binding_function"`. A state and `enabled` carry
//! `binding_failed: true` while it fails, and nothing otherwise; a `fire` or
//! a `step` that meets the failure is answered `net_function_failed`, and a
//! run stops `transition_failed`, as for a guard. What the Python library
//! writes for the same nets reads here, and the Rust runner writes the
//! same values.

use std::time::Duration;

use petritype::{BindingFunction, Candidates, Lent, NetBuilder, Parameter};
use petritype::{ResetArc, TakeArc};
use petritype_runner::protocol::{self, Request, Topology};
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Wakes, settle};

/// An owner over `nets`, each request followed while a firing is in
/// flight.
struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    fn loaded(nets: Vec<NetEntry>, net: &str) -> H {
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            next: 0,
        };
        let lines = h.send("load", json!({"net": net, "threads": 4}));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:?}"
        );
        h
    }

    /// The lines `method` is answered with, as written.
    fn send_raw(&mut self, method: &str, params: Value) -> Vec<String> {
        self.next += 1;
        settle(
            &mut self.owner,
            &self.wakes,
            Input::Request(Request {
                id: self.next.to_string(),
                method: method.into(),
                params,
            }),
            true,
        )
        .into_iter()
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(line),
            Outgoing::Exit => None,
        })
        .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.send_raw(method, params)
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn state(&mut self) -> Value {
        self.send("get_state", json!({}))[0]["result"].clone()
    }
}

/// The `enabled` among `lines`, its entry for `transition`.
fn enabled_entry<'a>(lines: &'a [Value], transition: &str) -> &'a Value {
    let enabled: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "enabled")
        .collect();
    assert_eq!(enabled.len(), 1, "one enabled: {lines:#?}");
    &enabled[0]["params"]["transitions"][transition]
}

/// The error a request was answered with.
fn error(lines: &[Value]) -> &Value {
    &lines.last().expect("an answer")["error"]
}

/// `Merge` takes all of `A` and all of `B`, at least 1 of each, and passes
/// them on into `C`, whose capacity is 5 (worked example 1 of the rules),
/// deciding by the binding function `binding` makes; the net has the
/// parameters `low`, 1, and `high`, 3. `Wait`, beside it, has none.
fn merging(name: &'static str, binding: fn() -> BindingFunction) -> NetEntry {
    NetEntry::new(
        name,
        move |_: &Params| -> Result<petritype::Net, LoadError> {
            let mut b = NetBuilder::new();
            let a = b.place::<String>("A");
            let bb = b.place::<String>("B");
            let c = b.place::<String>("C");
            let idle = b.place::<u32>("Idle");
            let done = b.place::<u32>("Done");
            b.capacity(c, 5);
            b.param("low", 1_u32);
            b.param("high", 3_u32);
            b.seed(a, ["a1", "a2", "a3"].map(String::from));
            b.seed(bb, ["b1", "b2", "b3", "b4"].map(String::from));
            b.seed(idle, [0]);
            let pass = |tokens: Vec<Lent<String>>| {
                tokens.into_iter().map(Lent::pass_on).collect::<Vec<_>>()
            };
            b.transition(
                "Merge",
                (
                    ResetArc::new(a).at_least(1).named("a"),
                    ResetArc::new(bb).at_least(1).named("b"),
                ),
                (
                    c.named("from_a").passing_on("a"),
                    c.named("from_b").passing_on("b"),
                ),
                move |a: Vec<Lent<String>>, b: Vec<Lent<String>>| (pass(a), pass(b)),
            )
            .inline()
            .binding_function(binding());
            b.transition(
                "Wait",
                (TakeArc::new(idle).named("x"),),
                (done.named("y"),),
                |x: Lent<u32>| (*x,),
            )
            .inline();
            Ok(b.build()?)
        },
    )
}

/// A standard kind: how the runner is to make it, what the topology lists,
/// as the Python runner writes it, and the arcs it decides.
type Kind = (fn() -> BindingFunction, &'static str, Vec<&'static str>);

fn newest_first(a: Candidates<'_, String>) -> Option<(Vec<&String>,)> {
    Some((a.iter().rev().copied().collect(),))
}

/// Each standard kind, Python's `KINDS`.
fn kinds() -> Vec<Kind> {
    vec![
        (
            || BindingFunction::as_much_as_fits("a"),
            r#"{"function":"as_much_as_fits","arc":"a"}"#,
            vec!["a"],
        ),
        (
            || BindingFunction::cut_to_limits("newest_first", ("a",), ("a",), newest_first),
            r#"{"function":"cut_to_limits","binding_function":{"function":"newest_first"}}"#,
            vec!["a"],
        ),
        (
            || BindingFunction::declaration_order(&[]),
            r#"{"function":"declaration_order","arcs":[]}"#,
            vec!["a", "b"],
        ),
        (
            || BindingFunction::declaration_order(&["b", "a"]),
            r#"{"function":"declaration_order","arcs":["b","a"]}"#,
            vec!["a", "b"],
        ),
        (
            || BindingFunction::even_shares(&["a", "b"]),
            r#"{"function":"even_shares","arcs":["a","b"]}"#,
            vec!["a", "b"],
        ),
    ]
}

/// A function as JSON.
fn parsed(written: &str) -> Value {
    serde_json::from_str(written).expect("JSON")
}

/// The arcs of `topology` marked `chosen_by`, by name, and every value it
/// takes there.
fn chosen(topology: &Value) -> (Vec<String>, Vec<Value>) {
    let arcs = topology["arcs"].as_array().expect("arcs");
    (
        arcs.iter()
            .filter(|arc| arc.get("chosen_by").is_some())
            .map(|arc| arc["name"].as_str().unwrap().to_owned())
            .collect(),
        arcs.iter()
            .filter_map(|arc| arc.get("chosen_by").cloned())
            .collect(),
    )
}

#[test]
fn a_net_with_a_standard_one_loads_and_its_state_lists_it_and_the_arcs_it_decides() {
    for (binding, listed, decided) in kinds() {
        let mut h = H::loaded(vec![merging("merging", binding)], "merging");
        let state = h.state();
        let topology = &state["topology"];
        let [merge, wait] = topology["transitions"].as_array().unwrap().as_slice() else {
            panic!("two transitions: {topology}");
        };
        assert_eq!(merge["binding_function"], parsed(listed));
        assert!(wait.get("binding_function").is_none(), "{wait}");
        let (marked, values) = chosen(topology);
        assert_eq!(marked, decided, "{listed}");
        assert!(
            values.iter().all(|value| value == "binding_function"),
            "{values:?}"
        );
        assert!(
            state["transitions"]["Merge"]
                .get("binding_failed")
                .is_none(),
            "{state}"
        );
    }
}

/// Two parcels at most, the heaviest first, and every spare, unless the
/// mood is bad.
fn picky<'a>(
    parcels: Candidates<'a, u32>,
    spare: Candidates<'a, u32>,
    _pallet: &u32,
    mood: &String,
) -> Option<(Vec<&'a u32>, Vec<&'a u32>)> {
    assert!(mood != "bad", "a bad mood");
    let mut heaviest = parcels.to_vec();
    heaviest.sort_by(|a, b| b.cmp(a));
    heaviest.truncate(2);
    Some((heaviest, spare.to_vec()))
}

/// `Load` takes two parcels from `Shelf`, which its binding function picks,
/// every spare from `Spares`, which it decides too, and a pallet, which the
/// engine picks, and lands the parcels' weight; its function fails in a bad
/// `mood`, a parameter. `Wait`, beside it, has none.
fn loading(_: &Params) -> Result<petritype::Net, LoadError> {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    let spares = b.place::<u32>("Spares");
    let pallets = b.place::<u32>("Pallets");
    let loaded = b.place::<u32>("Loaded");
    let idle = b.place::<u32>("Idle");
    let done = b.place::<u32>("Done");
    b.param("mood", "fine".to_owned());
    b.seed(shelf, [3, 9, 4, 8]);
    b.seed(spares, [1]);
    b.seed(pallets, [20]);
    b.seed(idle, [0]);
    b.transition(
        "Load",
        (
            TakeArc::new(shelf).list_of(2).named("parcels"),
            ResetArc::new(spares).named("spare"),
            TakeArc::new(pallets).named("pallet"),
        ),
        (loaded.named("loaded"),),
        |parcels: Vec<Lent<u32>>, _spare: Vec<Lent<u32>>, _pallet: Lent<u32>| {
            (parcels.iter().map(|parcel| **parcel).sum::<u32>(),)
        },
    )
    .inline()
    .binding_function(BindingFunction::function(
        "heaviest_two",
        ("parcels", "spare", "pallet", "mood"),
        ("parcels", "spare"),
        picky,
    ));
    b.transition(
        "Wait",
        (TakeArc::new(idle).named("x"),),
        (done.named("y"),),
        |x: Lent<u32>| (*x,),
    )
    .inline();
    Ok(b.build()?)
}

#[test]
fn a_net_with_a_designer_s_loads_its_state_lists_it_and_it_fires_with_its_answer() {
    let mut h = H::loaded(vec![NetEntry::new("loading", loading)], "loading");
    let state = h.state();
    let topology = &state["topology"];
    assert_eq!(
        topology["transitions"][0]["binding_function"],
        json!({"function": "heaviest_two"})
    );
    assert!(topology["transitions"][1].get("binding_function").is_none());
    assert_eq!(chosen(topology).0, ["parcels", "spare"]);
    assert!(state["transitions"]["Load"].get("binding_failed").is_none());
    let lines = h.send("fire", json!({"transition": "Load"}));
    let launched = lines
        .iter()
        .find(|line| line["method"] == "launched")
        .unwrap_or_else(|| panic!("a launch: {lines:#?}"));
    let arcs: Vec<&str> = launched["params"]["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| token["arc"].as_str().unwrap())
        .collect();
    assert_eq!(arcs, ["parcels", "parcels", "spare", "pallet"]);
    let landed = lines
        .iter()
        .find(|line| line["method"] == "landed")
        .unwrap_or_else(|| panic!("a landing: {lines:#?}"));
    let produced: Vec<&str> = landed["params"]["produced"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| token["label"].as_str().unwrap())
        .collect();
    assert_eq!(produced, ["17"], "9 and 8, the heaviest two");
}

#[test]
fn a_failing_one_shows_binding_failed_in_a_state_and_in_enabled_and_a_fire_meets_it() {
    let mut h = H::loaded(vec![NetEntry::new("loading", loading)], "loading");
    let lines = h.send("set_param", json!({"param": "mood", "value": "bad"}));
    assert_eq!(
        enabled_entry(&lines, "Load"),
        &json!({"enabling_degree": 0, "waiting_for_free_token": false, "firable": false,
                "waiting_for_thread": false, "binding_failed": true}),
        "{lines:#?}"
    );
    let state = h.state();
    let load = &state["transitions"]["Load"];
    assert_eq!(
        (&load["enabled"], &load["firable"], &load["binding_failed"]),
        (&json!(false), &json!(false), &json!(true)),
        "{load}"
    );
    assert!(
        load.get("enabling_failed").is_none()
            && load.get("priority_failed").is_none()
            && load.get("priority").is_none(),
        "{load}"
    );
    let lines = h.send("fire", json!({"transition": "Load"}));
    let refused = error(&lines);
    assert_eq!(refused["code"], "net_function_failed", "{lines:#?}");
    assert_eq!(
        refused["message"],
        "firing \"Load\" by name met an error before any launch: the net's own code \
         panicked: a bad mood"
    );
    let lines = h.send("set_param", json!({"param": "mood", "value": "fine"}));
    let load = enabled_entry(&lines, "Load");
    assert!(load.get("binding_failed").is_none(), "{load}");
    assert_eq!(load["firable"], true, "{load}");
}

#[test]
fn a_step_that_meets_the_failure_is_answered_net_function_failed_and_a_run_stops() {
    let mut h = H::loaded(vec![NetEntry::new("loading", loading)], "loading");
    h.send("set_param", json!({"param": "mood", "value": "bad"}));
    let lines = h.send("step", json!({}));
    let refused = error(&lines);
    assert_eq!(refused["code"], "net_function_failed", "{lines:#?}");
    assert_eq!(
        refused["message"],
        "a step met an error before any launch: the net's own code panicked: a bad mood"
    );
    assert_eq!(h.state()["transitions"]["Load"]["binding_failed"], true);
    let out = h.send("start", json!({}));
    let stopped = out
        .iter()
        .find(|line| line["method"] == "execution_stopped")
        .unwrap_or_else(|| panic!("the run ends: {out:#?}"));
    assert_eq!(
        stopped["params"]["reason"], "transition_failed",
        "{stopped}"
    );
    assert_eq!(
        stopped["params"]["message"],
        "the run's next firing met an error before any launch: the net's own code \
         panicked: a bad mood"
    );
}

/// Takes every case of `Shelf`.
fn every(cases: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
    Some((cases.to_vec(),))
}

/// `Load` takes cases 1 to 8 from `Shelf`, at least the parameter `few`, 2,
/// and at most `load`, 5, and its binding function answers all of them.
fn loading_within_limits(_: &Params) -> Result<petritype::Net, LoadError> {
    let mut b = NetBuilder::new();
    let (shelf, vans) = (b.place::<u32>("Shelf"), b.place::<u32>("Vans"));
    b.seed(shelf, 1..=8);
    b.param("few", 2_u32);
    b.param("load", 5_u32);
    let cases = ResetArc::new(shelf)
        .at_least(Parameter::named("few"))
        .at_most(Parameter::named("load"));
    b.transition(
        "Load",
        (cases.named("cases"),),
        (vans.named("vans").passing_on("cases"),),
        |cases: Vec<Lent<u32>>| (cases.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    )
    .inline()
    .binding_function(BindingFunction::function(
        "every",
        ("cases",),
        ("cases",),
        every,
    ));
    Ok(b.build()?)
}

#[test]
fn the_wire_carries_the_limits_and_what_holds_a_transition_back() {
    let nets = vec![NetEntry::new("loading", loading_within_limits)];
    let mut h = H::loaded(nets, "loading");
    let state = h.state();
    let arcs = state["topology"]["arcs"].as_array().expect("arcs");
    let arc = arcs.iter().find(|arc| arc["name"] == "cases").expect("it");
    assert_eq!(arc["at_least"], json!({"parameter": "few"}));
    assert_eq!(arc["at_most"], json!({"parameter": "load"}));
    let read: Topology = serde_json::from_value(state["topology"].clone()).expect("it reads");
    let read = read
        .arcs
        .iter()
        .find(|arc| arc.name == "cases")
        .expect("it");
    assert_eq!(serde_json::to_value(read).expect("it writes"), *arc);
    let held = json!({"limit": "at_most", "arc": "cases", "place": "Shelf"});
    assert_eq!(state["transitions"]["Load"]["held_back"], held);
    let lines = h.send("fire", json!({"transition": "Load"}));
    let refused = error(&lines);
    assert_eq!(refused["code"], "not_enabled");
    let said = refused["message"].as_str().expect("words");
    let why = "input arc \"cases\" takes at most 5: the firing would take 8";
    assert!(said.contains(why), "{said}");
}

#[test]
fn a_set_of_a_parameter_that_would_break_an_arc_s_limits_is_refused() {
    let nets = vec![NetEntry::new("loading", loading_within_limits)];
    let mut h = H::loaded(nets, "loading");
    let lines = h.send("set_param", json!({"param": "load", "value": 1}));
    let refused = error(&lines);
    assert_eq!(refused["code"], "invalid_params", "{lines:#?}");
    assert_eq!(
        refused["message"],
        "parameter \"load\" is refused: input arc \"cases\" of transition \"Load\" has an \
         at_least of 2 above its at_most of 1, so nothing could ever move"
    );
    let state = h.state();
    assert_eq!(state["transitions"]["Load"]["enabling_degree"], 0);
    let lines = h.send("set_param", json!({"param": "load", "value": 8}));
    let entry = enabled_entry(&lines, "Load");
    assert_eq!(entry["enabling_degree"], 1, "{lines:#?}");
    assert!(entry.get("held_back").is_none(), "{lines:#?}");
}

/// A transition entry of the Python library's topology, as its runner
/// writes one: its `detail` its own, its fields in its order.
fn python_transition(name: &str, function: &str, binding: Option<Value>) -> Value {
    let mut transition = json!({"name": name,
                                "detail": {"function_name": function, "signature": "(...)"}});
    if let Some(binding) = binding {
        transition["binding_function"] = binding;
    }
    for (field, value) in [
        ("runs", json!("inline")),
        ("waits_for_launch", json!(false)),
        ("real_time_limit", json!(300.0)),
        ("auto_concurrency", json!(1)),
        ("per_thread", json!(1)),
        ("priority", json!(0.0)),
        ("tries", json!(1)),
        ("switched_off_when_failed", json!(false)),
    ] {
        transition[field] = value;
    }
    transition
}

/// The topology the Python library writes for `Merge` and `Wait`
/// (`tests/test_a_binding_function_on_the_wire.py`, `merging`), deciding
/// by `binding` the arcs `decided`.
fn python_merging(binding: &Value, decided: &[&str]) -> Value {
    let chosen = |arc: &str| decided.contains(&arc).then_some("binding_function");
    let mut arcs = vec![
        json!({"name": "a", "place": "A", "transition": "Merge", "direction": "in",
               "does": "take", "list_of": "all", "at_least": 1}),
        json!({"name": "b", "place": "B", "transition": "Merge", "direction": "in",
               "does": "take", "list_of": "all", "at_least": 1}),
    ];
    for arc in &mut arcs {
        if let Some(by) = chosen(arc["name"].as_str().unwrap()) {
            arc["chosen_by"] = json!(by);
        }
    }
    arcs.extend([
        json!({"name": "from_a", "place": "C", "transition": "Merge", "direction": "out",
               "count": {"as_many_as": "a"}, "passes_on": "a"}),
        json!({"name": "from_b", "place": "C", "transition": "Merge", "direction": "out",
               "count": {"as_many_as": "b"}, "passes_on": "b"}),
        json!({"name": "x", "place": "Idle", "transition": "Wait", "direction": "in",
               "does": "take"}),
        json!({"name": "y", "place": "Done", "transition": "Wait", "direction": "out",
               "count": 1}),
    ]);
    json!({
        "places": [
            {"name": "A", "type_name": "str", "serializable": true},
            {"name": "B", "type_name": "str", "serializable": true},
            {"name": "C", "type_name": "str", "serializable": true, "capacity": 5},
            {"name": "Idle", "type_name": "int", "serializable": true},
            {"name": "Done", "type_name": "int", "serializable": true},
        ],
        "transitions": [
            python_transition("Merge", "merge", Some(binding.clone())),
            python_transition("Wait", "<lambda>", None),
        ],
        "arcs": arcs,
        "tie_break": "first_declared",
    })
}

/// The topology the Python library writes for `Load` and `Wait`
/// (`tests/test_a_binding_function_on_the_wire.py`, `loading`).
fn python_loading() -> Value {
    json!({
        "places": [
            {"name": "Shelf", "type_name": "int", "serializable": true},
            {"name": "Spares", "type_name": "int", "serializable": true},
            {"name": "Pallets", "type_name": "int", "serializable": true},
            {"name": "Loaded", "type_name": "int", "serializable": true},
            {"name": "Idle", "type_name": "int", "serializable": true},
            {"name": "Done", "type_name": "int", "serializable": true},
        ],
        "transitions": [
            python_transition("Load", "load", Some(json!({"function": "heaviest_two"}))),
            python_transition("Wait", "<lambda>", None),
        ],
        "arcs": [
            {"name": "parcels", "place": "Shelf", "transition": "Load", "direction": "in",
             "does": "take", "list_of": 2, "chosen_by": "binding_function"},
            {"name": "spare", "place": "Spares", "transition": "Load", "direction": "in",
             "does": "take", "list_of": "all", "at_least": 0, "chosen_by": "binding_function"},
            {"name": "pallet", "place": "Pallets", "transition": "Load", "direction": "in",
             "does": "take"},
            {"name": "loaded", "place": "Loaded", "transition": "Load", "direction": "out",
             "count": 1},
            {"name": "x", "place": "Idle", "transition": "Wait", "direction": "in",
             "does": "take"},
            {"name": "y", "place": "Done", "transition": "Wait", "direction": "out",
             "count": 1},
        ],
        "tie_break": "first_declared",
    })
}

/// The text of the member `field` of the first object in `line` that has
/// it, as written: `"binding_function":{...}` gives `{...}`.
fn written_member<'a>(line: &'a str, field: &str) -> &'a str {
    let key = format!("\"{field}\":");
    let start = line.find(&key).expect("the member is written") + key.len();
    let mut depth = 0;
    for (at, character) in line[start..].char_indices() {
        match character {
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return &line[start..=start + at];
                }
            }
            _ => {}
        }
    }
    panic!("the member ends: {line}")
}

/// What the Python library writes for each net reads here, its binding
/// function and the arcs it marks as written; the wire's type writes the
/// same `binding_function` byte for byte, as the Python runner writes it
/// with no spaces, and the Rust runner the same value, its keys sorted as
/// every object of its responses is, and marks the same arcs.
#[test]
fn what_the_python_library_writes_for_the_same_nets_reads_here_and_is_what_this_writes() {
    let mut cases: Vec<(NetEntry, Value, &str, Vec<&str>, protocol::BindingFunction)> = Vec::new();
    let read_as = [
        protocol::BindingFunction::AsMuchAsFits { arc: "a".into() },
        protocol::BindingFunction::CutToLimits {
            cuts: "newest_first".into(),
        },
        protocol::BindingFunction::DeclarationOrder { arcs: Vec::new() },
        protocol::BindingFunction::DeclarationOrder {
            arcs: vec!["b".into(), "a".into()],
        },
        protocol::BindingFunction::EvenShares {
            arcs: vec!["a".into(), "b".into()],
        },
    ];
    for ((binding, listed, decided), read) in kinds().into_iter().zip(read_as) {
        let python = python_merging(&parsed(listed), &decided);
        cases.push((merging("net", binding), python, listed, decided, read));
    }
    cases.push((
        NetEntry::new("net", loading),
        python_loading(),
        r#"{"function":"heaviest_two"}"#,
        vec!["parcels", "spare"],
        protocol::BindingFunction::Function {
            name: "heaviest_two".into(),
        },
    ));
    for (entry, python, python_bytes, decided, read_as) in cases {
        let read: Topology = serde_json::from_value(python.clone())
            .unwrap_or_else(|refused| panic!("{refused}: {python}"));
        assert_eq!(read.transitions[0].binding_function, Some(read_as.clone()));
        assert_eq!(read.transitions[1].binding_function, None);
        let marked: Vec<&str> = read
            .arcs
            .iter()
            .filter(|arc| arc.chosen_by.as_deref() == Some("binding_function"))
            .map(|arc| arc.name.as_str())
            .collect();
        assert_eq!(marked, decided);
        assert_eq!(serde_json::to_string(&read_as).unwrap(), python_bytes);
        let mut h = H::loaded(vec![entry], "net");
        let state = h.state();
        assert_eq!(
            state["topology"]["transitions"][0]["binding_function"],
            parsed(python_bytes)
        );
        assert_eq!(chosen(&state["topology"]).0, decided);
    }
}

/// An `enabled` tells a failing binding function in the bytes the Python
/// runner writes: the entry's fields in its order, `binding_failed` last
/// of them here.
#[test]
fn an_enabled_tells_binding_failed_in_the_python_runner_s_bytes() {
    let mut h = H::loaded(vec![NetEntry::new("loading", loading)], "loading");
    let lines = h.send_raw("set_param", json!({"param": "mood", "value": "bad"}));
    let enabled = lines
        .iter()
        .find(|line| line.contains(r#""method":"enabled""#))
        .unwrap_or_else(|| panic!("an enabled: {lines:#?}"));
    assert_eq!(
        written_member(enabled, "Load"),
        concat!(
            r#"{"enabling_degree":0,"waiting_for_free_token":false,"firable":false,"#,
            r#""waiting_for_thread":false,"binding_failed":true}"#
        )
    );
}
