//! What a request to the runner has the library ask of a transition's
//! binding function, recorded call by call beside its other functions, on
//! the net the library's own record is taken on
//! (`petritype/tests/support/binding_calls.rs`): what a load, a state
//! request, a step and a run each ask. A run's turns are pieces of work of
//! their own: where the transition reads external state, a call made again
//! in the next turn is marked `+`.

use std::time::Duration;

use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

#[path = "../../petritype/tests/support/binding_calls.rs"]
mod binding_calls;

use binding_calls::{Asked, CAN_LAUNCH, DECLARED, FAILS, GOES_BACK, SAME_INPUTS, net_of};
use gate::{Wakes, settle};

const LOAD: &str = "load";
const GET_STATE: &str = "get_state";
const STEP: &str = "step";
const START: &str = "start";

/// An owner over the net of `situation`, loaded.
struct Setup {
    owner: Owner,
    wakes: Wakes,
    asked: Asked,
    next: u64,
}

impl Setup {
    fn loaded(situation: &'static str) -> Setup {
        let asked = Asked::default();
        let record = asked.clone();
        let nets = vec![NetEntry::new("net", move |_: &Params| {
            Ok(net_of(situation, &record).0)
        })];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut setup = Setup {
            owner,
            wakes,
            asked,
            next: 0,
        };
        let lines = setup.send(LOAD, json!({"net": "net", "params": {}, "threads": 4}));
        assert_eq!(
            lines.last().expect("an answer")["result"]["status"],
            "loaded",
            "{lines:?}"
        );
        setup
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, request, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("a line is JSON")),
                Outgoing::Exit => None,
            })
            .collect()
    }
}

/// The calls `act` has the library make, sent to an owner with the net of
/// `situation` loaded afresh, and its lines.
fn asked(act: &str, situation: &'static str) -> (Vec<String>, Vec<Value>) {
    let mut setup = Setup::loaded(situation);
    if act == LOAD {
        return (setup.asked.calls(), Vec::new());
    }
    let before = setup.asked.calls().len();
    let lines = setup.send(act, json!({}));
    (setup.asked.calls()[before..].to_vec(), lines)
}

/// What each request asks in each situation, as the Python library's twin
/// records it.
const ASKED: [(&str, &str, &str); 20] = [
    (
        CAN_LAUNCH,
        LOAD,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10])",
    ),
    (CAN_LAUNCH, GET_STATE, ""),
    (
        CAN_LAUNCH,
        STEP,
        "function(1, [10]) filter(2) guard(2) bind(2, [20], room=1) priority(2, [20])",
    ),
    (
        CAN_LAUNCH,
        START,
        "function(1, [10]) filter(2) guard(2) bind(2, [20], room=1) priority(2, [20]) \
         function(2, [20])",
    ),
    (
        GOES_BACK,
        LOAD,
        "filter(1) guard(1) bind(1, [10, 20], room=2) filter(2) guard(2) bind(2, [10, 20], \
         room=2) priority(2, [10])",
    ),
    (GOES_BACK, GET_STATE, ""),
    (
        GOES_BACK,
        STEP,
        "function(2, [10]) filter(1) guard(1) bind(1, [20], room=1)",
    ),
    (
        GOES_BACK,
        START,
        "function(2, [10]) filter(1) guard(1) bind(1, [20], room=1)",
    ),
    (
        SAME_INPUTS,
        LOAD,
        "filter(1) guard(1) bind_on_b([10, 20], room=2) after(1, [10]) filter(2) guard(2) \
         after(2, [10]) priority(2, [10])",
    ),
    (SAME_INPUTS, GET_STATE, ""),
    (
        SAME_INPUTS,
        STEP,
        "function(2, [10]) filter(1) guard(1) bind_on_b([20], room=1) after(1, [20])",
    ),
    (
        SAME_INPUTS,
        START,
        "function(2, [10]) filter(1) guard(1) bind_on_b([20], room=1) after(1, [20])",
    ),
    (FAILS, LOAD, "filter(1) guard(1) bind(1, [10, 20], room=2)"),
    (
        FAILS,
        GET_STATE,
        "filter(1) guard(1) bind(1, [10, 20], room=2)",
    ),
    (FAILS, STEP, "filter(1) guard(1) bind(1, [10, 20], room=2)"),
    (FAILS, START, "filter(1) guard(1) bind(1, [10, 20], room=2)"),
    (
        DECLARED,
        LOAD,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10])",
    ),
    (
        DECLARED,
        GET_STATE,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10])",
    ),
    (
        DECLARED,
        STEP,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10]) function(1, [10]) \
         filter(2) guard(2) bind(2, [20], room=1) priority(2, [20])",
    ),
    (
        DECLARED,
        START,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10]) function(1, [10]) \
         filter(2) guard(2) bind(2, [20], room=1) priority(2, [20]) filter(2)+ guard(2)+ \
         bind(2, [20], room=1)+ priority(2, [20])+ function(2, [20])",
    ),
];

/// The calls, a call made again marked `+`, where the transition reads
/// external state, after a turn of a run has told the state the firing
/// left: a new piece of work.
fn marked(calls: &[String], situation: &str) -> String {
    let mut seen: Vec<&String> = Vec::new();
    calls
        .iter()
        .map(|call| {
            if call.starts_with("function(") {
                seen.clear();
            }
            let again = situation == DECLARED && seen.contains(&call);
            seen.push(call);
            if again {
                format!("{call}+")
            } else {
                call.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn a_request_asks_what_is_recorded() {
    for (situation, act, expected) in ASKED {
        let (calls, lines) = asked(act, situation);
        assert_eq!(
            marked(&calls, situation),
            expected,
            "{situation}, {act}: {lines:#?}"
        );
    }
}

/// No request asks a function twice with the same inputs in one piece of
/// work, but for a transition that reads external state in the next turn
/// of a run, marked `+`.
#[test]
fn no_request_asks_a_function_twice_with_the_same_inputs_in_one_piece_of_work() {
    for (situation, act, _) in ASKED {
        let (calls, _) = asked(act, situation);
        let mut seen: Vec<&String> = Vec::new();
        for call in &calls {
            if call.starts_with("function(") {
                seen.clear();
            }
            assert!(
                !seen.contains(&call) || (situation == DECLARED && act == START),
                "{situation}, {act}: {call} in {calls:?}"
            );
            seen.push(call);
        }
    }
}

#[test]
fn a_failing_binding_function_is_told_as_a_guard_s_failure_is_told() {
    let (_, lines) = asked(STEP, FAILS);
    assert_eq!(
        lines.last().expect("an answer")["error"],
        json!({"code": "net_function_failed",
               "message": "a step met an error before any launch: the net's own code panicked: \
                           bind fails"}),
        "{lines:#?}"
    );
    let (_, lines) = asked(START, FAILS);
    let stopped = lines
        .iter()
        .find(|line| line["method"] == "execution_stopped")
        .expect("the run ends");
    assert_eq!(
        stopped["params"]["reason"], "transition_failed",
        "{stopped}"
    );
    assert_eq!(
        stopped["params"]["message"],
        "the run's next firing met an error before any launch: the net's own code panicked: \
         bind fails",
        "as a guard's panic is told: {stopped}"
    );
}
