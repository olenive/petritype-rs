//! A net whose transition has a binding function loads and runs through
//! the runner, the firing taking the tokens the function answered, its
//! topology naming the function and marking the arcs it decides; one that
//! fails is told in a state as `binding_failed`, and as a guard's failure
//! is told in a step's refusal and in a run's end.

use std::time::Duration;

use petritype::{BindingFunction, Candidates, Lent, Level, NetBuilder, ResetArc, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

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

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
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
            Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
            Outgoing::Exit => None,
        })
        .collect()
    }
}

/// The oldest candidate of `b`.
fn bind<'a>(x: &u32, b: Candidates<'a, u32>, y: &Level<i64>) -> Option<(Vec<&'a u32>,)> {
    let _ = (x, y);
    Some((b.iter().copied().take(1).collect(),))
}

/// A slip: a token it was not handed.
fn slip<'a>(x: &u32, b: Candidates<'a, u32>, y: &Level<i64>) -> Option<(Vec<&'a u32>,)> {
    let _ = (x, b, y);
    static ELSEWHERE: u32 = 9;
    Some((vec![&ELSEWHERE],))
}

/// A binding function of `T`, handed `x`, the candidates of `b` and the
/// level of `Q`.
type Bind = for<'a> fn(&u32, Candidates<'a, u32>, &Level<i64>) -> Option<(Vec<&'a u32>,)>;

/// `T` takes `x` from `P` [1, 2], which the engine picks, and every token
/// of `B` [10, 20], which `function` decides, and puts `x` into `Q`, whose
/// capacity is 3.
fn net_with(name: &'static str, function: Bind) -> NetEntry {
    NetEntry::new(
        name,
        move |_: &Params| -> Result<petritype::Net, LoadError> {
            let mut b = NetBuilder::new();
            let p = b.place::<u32>("P");
            let bb = b.place::<u32>("B");
            let q = b.place::<u32>("Q");
            b.capacity(q, 3);
            b.seed(p, [1, 2]);
            b.seed(bb, [10, 20]);
            b.transition(
                "T",
                (TakeArc::new(p).named("x"), ResetArc::new(bb).named("b")),
                (q.named("y"),),
                |x: Lent<u32>, _: Vec<Lent<u32>>| (*x,),
            )
            .inline()
            .binding_function(BindingFunction::function(
                "bind",
                ("x", "b", "y"),
                ("b",),
                function,
            ));
            Ok(b.build()?)
        },
    )
}

#[test]
fn the_runner_loads_and_runs_a_net_with_a_binding_function() {
    let mut h = H::loaded(vec![net_with("net", bind)], "net");
    let out = h.send("start", json!({}));
    assert!(
        !out.iter().any(|line| line.get("error").is_some()),
        "{out:#?}"
    );
    let methods: Vec<&str> = out
        .iter()
        .filter_map(|line| line["method"].as_str())
        .collect();
    assert_eq!(
        methods,
        [
            "launched",
            "landed",
            "launched",
            "landed",
            "enabled",
            "execution_stopped"
        ],
        "{out:#?}"
    );
    let first = out
        .iter()
        .find(|line| line["method"] == "launched")
        .expect("a launch");
    let taken: Vec<(&str, &str)> = first["params"]["tokens"]
        .as_array()
        .expect("tokens")
        .iter()
        .map(|token| {
            (
                token["arc"].as_str().unwrap_or_default(),
                token["place"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        taken,
        [("x", "P"), ("b", "B")],
        "the binding function's answer, one token of B, is what the firing takes"
    );
    let state = &h.send("get_state", json!({}))[0]["result"];
    let labels: Vec<&str> = state["marking"]["places"]["Q"]["tokens"]
        .as_array()
        .expect("Q's tokens")
        .iter()
        .map(|token| token["label"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(labels, ["1", "2"], "{state}");
    let transition = state["topology"]["transitions"]
        .as_array()
        .and_then(|transitions| transitions.first())
        .expect("T");
    assert_eq!(
        transition["binding_function"],
        json!({"function": "bind"}),
        "{transition}"
    );
    let chosen: Vec<&str> = state["topology"]["arcs"]
        .as_array()
        .expect("arcs")
        .iter()
        .filter(|arc| arc["chosen_by"] == "binding_function")
        .map(|arc| arc["name"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(chosen, ["b"], "{state}");
}

#[test]
fn a_failing_binding_function_is_told_as_a_guard_s_failure_is_told() {
    let mut h = H::loaded(vec![net_with("net", slip)], "net");
    let state = &h.send("get_state", json!({}))[0]["result"];
    let t = &state["transitions"]["T"];
    assert_eq!(t["enabled"], false, "{t}");
    assert!(
        t.get("enabling_failed").is_none() && t["binding_failed"] == true,
        "the binding function's failure, not a guard's: {t}"
    );
    let lines = h.send("step", json!({}));
    let error = &lines.last().expect("an answer")["error"];
    assert_eq!(error["code"], "net_function_failed", "{lines:#?}");
    assert_eq!(
        error["message"],
        "a step met an error before any launch: the net's own code panicked: the binding \
         function \"bind\" of transition \"T\" answered for input arc \"b\" a token it was not handed for that arc, or one token \
         twice; it answers some of the tokens it was handed, each once",
        "{lines:#?}"
    );
    let out = h.send("start", json!({}));
    let stopped = out
        .iter()
        .find(|line| line["method"] == "execution_stopped")
        .expect("the run ends");
    assert_eq!(
        stopped["params"]["reason"], "transition_failed",
        "{stopped}"
    );
}
