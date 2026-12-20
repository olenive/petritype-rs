//! A transition's guard and placement function on the wire, and the net's
//! own code panicking in a filter while a launch searches for a binding.

use std::time::Duration;

use petritype::{Filter, Guard, Lent, NetBuilder, Placement, PlacementFunction, ReadArc, TakeArc};
use petritype_runner::protocol::{Guard as WireGuard, Request};
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

/// An owner over `nets`, each request followed while a firing is in
/// flight, each transition function's return fed as the owner's wake tells
/// it.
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

    fn feed(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, true)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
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
}

/// `Orders -Assign-> Done` reading `Units`, paired by unit and asked
/// `fits`; `Check` with a designer's guard alone; `Plain` with none.
fn guarded(_: &Params) -> Result<petritype::Net, LoadError> {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let units = b.place::<u32>("Units");
    let done = b.place::<u32>("Done");
    b.key(orders, "unit", |n: &u32| i64::from(*n));
    b.key(units, "name", |n: &u32| i64::from(*n));
    b.seed(orders, [7]);
    b.seed(units, [3, 7]);
    b.transition(
        "Assign",
        (
            TakeArc::new(orders).named("order"),
            ReadArc::new(units).named("unit"),
        ),
        (done.named("done").passing_on("order"),),
        |order: Lent<u32>, _: &u32| (order.pass_on(),),
    )
    .guard(Guard::all_of([
        Guard::same_key(("order", "unit"), ("unit", "name")),
        Guard::function("fits", ("order", "unit"), |order: &u32, unit: &u32| {
            order >= unit
        }),
    ]));
    b.transition(
        "Check",
        (TakeArc::new(done).named("done"),),
        (),
        |_: Lent<u32>| (),
    )
    .guard(Guard::function("small", ("done",), |n: &u32| *n < 3));
    b.transition(
        "Plain",
        (TakeArc::new(units).named("unit"),),
        (),
        |_: Lent<u32>| (),
    );
    Ok(b.build()?)
}

/// A topology's transition carries `guard` exactly when it has one, in a
/// filter's shape, a designer's by its name alone; and what a runner
/// writes, a reader reads back.
#[test]
fn a_topology_carries_each_transition_s_guard() {
    let mut h = H::loaded(vec![NetEntry::new("guarded", guarded)], "guarded");
    let lines = h.send("get_state", json!({}));
    let topology = &lines.last().unwrap()["result"]["topology"];
    let transitions = topology["transitions"].as_array().expect("transitions");
    let guard = |name: &str| {
        transitions
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("no {name} in {topology}"))
            .get("guard")
            .cloned()
    };
    let assign = json!({"function": "all_of", "guards": [
        {"function": "same_key",
         "arcs": [{"arc": "order", "key": "unit"}, {"arc": "unit", "key": "name"}]},
        {"function": "fits"},
    ]});
    assert_eq!(guard("Assign"), Some(assign.clone()));
    assert_eq!(guard("Check"), Some(json!({"function": "small"})));
    assert_eq!(guard("Plain"), None, "written only when there is one");
    let read = WireGuard::parse(&assign).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), assign);

    let lines = h.send("fire", json!({"wait": true}));
    let fired = &lines.last().unwrap()["result"]["firings"];
    assert_eq!(fired[0]["transition"], "Assign", "{lines:#?}");
    assert_eq!(fired[0]["status"], "landed", "{lines:#?}");
}

/// `Sort` takes 4 from `In` and, by its placement function `interleave`,
/// puts 40 along `a` into `Left`, 41 along `b` into `Right`, then 42 along
/// `a` and 43 along `b`; `Plain` has none.
fn placed(_: &Params) -> Result<petritype::Net, LoadError> {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let left = b.place::<u32>("Left");
    let right = b.place::<u32>("Right");
    b.seed(input, [4]);
    let (a, b_arc) = (left.named("a").count(2), right.named("b").count(2));
    let (to_a, to_b) = (a.arc_ref(), b_arc.arc_ref());
    b.transition(
        "Sort",
        (TakeArc::new(input).named("n"),),
        (a, b_arc),
        (|n: Lent<u32>| *n * 10).placement_function("interleave", move |n: u32| {
            Placement::new()
                .along(&to_a, n)
                .along(&to_b, n + 1)
                .along(&to_a, n + 2)
                .along(&to_b, n + 3)
        }),
    );
    b.transition(
        "Plain",
        (TakeArc::new(left).named("left"),),
        (),
        |_: Lent<u32>| (),
    );
    Ok(b.build()?)
}

/// A topology's transition carries `placement_function` exactly when it has
/// one, by its name alone; and its tokens land in the order of its list,
/// the `landed` listing them so.
#[test]
fn a_topology_carries_each_transition_s_placement_function() {
    let mut h = H::loaded(vec![NetEntry::new("placed", placed)], "placed");
    let lines = h.send("get_state", json!({}));
    let topology = &lines.last().unwrap()["result"]["topology"];
    let transitions = topology["transitions"].as_array().expect("transitions");
    let placement = |name: &str| {
        transitions
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("no {name} in {topology}"))
            .get("placement_function")
            .cloned()
    };
    assert_eq!(placement("Sort"), Some(json!({"function": "interleave"})));
    assert_eq!(placement("Plain"), None, "written only when there is one");

    let lines = h.send("step", json!({"transition": "Sort", "wait": true}));
    let landed = lines
        .iter()
        .find(|line| line["method"] == "landed")
        .unwrap_or_else(|| panic!("a landed in {lines:#?}"));
    let arcs: Vec<&str> = landed["params"]["produced"]
        .as_array()
        .expect("produced")
        .iter()
        .map(|token| token["arc"].as_str().expect("an arc"))
        .collect();
    assert_eq!(arcs, ["a", "b", "a", "b"], "{landed:#}");
}

/// `In -Move-> Out`, whose arc's filter panics.
fn unfiltered(_: &Params) -> Result<petritype::Net, LoadError> {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.seed(input, [1, 2]);
    b.transition(
        "Move",
        (TakeArc::new(input)
            .filter(Filter::function("broken", |_: &u32| -> bool {
                panic!("no filter today")
            }))
            .named("input"),),
        (output.named("output").passing_on("input"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    Ok(b.build()?)
}

/// A filter that panics while a launch searches for a binding is the net's
/// own code failing before any launch: a `net_function_failed` answer
/// naming the panic, for the net's choice and for a step alike, nothing
/// fired, and the owner serves on.
#[test]
fn a_filter_that_panics_while_a_launch_searches_is_net_function_failed() {
    let mut h = H::loaded(vec![NetEntry::new("unfiltered", unfiltered)], "unfiltered");
    for (method, act) in [("fire", "a firing"), ("step", "a step")] {
        let lines = h.send(method, json!({"wait": true}));
        assert_eq!(lines.len(), 1, "{lines:#?}");
        let error = &lines[0]["error"];
        assert_eq!(error["code"], "net_function_failed", "{lines:#?}");
        let message = error["message"].as_str().unwrap();
        assert!(
            message.starts_with(&format!("{act} met an error before any launch"))
                && message.contains("no filter today"),
            "{message}"
        );
    }
    let lines = h.send("get_state", json!({}));
    let state = &lines.last().unwrap()["result"];
    assert_eq!(state["marking"]["places"]["In"]["count"], 2, "{state}");
    assert_eq!(state["transitions"]["Move"]["in_flight"], json!([]));
    assert_eq!(
        state["progress"]["counts"],
        json!({"reserved": 0, "launched": 0, "landed": 0, "failed": 0})
    );
}
