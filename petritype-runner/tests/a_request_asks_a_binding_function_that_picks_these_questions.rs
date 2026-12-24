//! What a request to the runner has the library ask of a binding function
//! that picks the tokens of an arc of a number, recorded call by call, on
//! the net the library's own record is taken on
//! (`petritype/tests/support/picking_calls.rs`, worked example 2 of the
//! rules): what a load and a step each ask.

use std::time::Duration;

use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

#[path = "../../petritype/tests/support/picking_calls.rs"]
mod picking_calls;

use gate::{Wakes, settle};
use picking_calls::{Asked, FAILS, GOES_BACK, net_of};

const LOAD: &str = "load";
const STEP: &str = "step";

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

const ALL: &str = "[p1, p2, p3, p4, p5, p6, p7, p8, p9, p10]";

/// What each request asks in each situation, as the Python library's twin
/// records it.
fn expected() -> Vec<(&'static str, &'static str, String)> {
    vec![
        (
            GOES_BACK,
            LOAD,
            format!("heaviest_two({ALL}) fits([p2, p4], small) fits([p2, p4], large)"),
        ),
        (
            GOES_BACK,
            STEP,
            "load([p2, p4], large) heaviest_two([p1, p3, p5, p6, p7, p8, p9, p10]) fits([p6, \
             p8], small)"
                .to_owned(),
        ),
        (FAILS, LOAD, format!("heaviest_two({ALL})")),
        (FAILS, STEP, format!("heaviest_two({ALL})")),
    ]
}

#[test]
fn a_request_asks_what_is_recorded() {
    for (situation, act, expected) in expected() {
        let (calls, lines) = asked(act, situation);
        assert_eq!(calls.join(" "), expected, "{situation}, {act}: {lines:#?}");
    }
}

#[test]
fn a_step_whose_binding_function_answers_another_number_is_told_as_a_failure_of_the_net() {
    let (_, lines) = asked(STEP, FAILS);
    let error = &lines.last().expect("an answer")["error"];
    assert_eq!(error["code"], "net_function_failed", "{lines:#?}");
    assert_eq!(
        error["message"],
        "a step met an error before any launch: the net's own code panicked: the binding \
         function \"heaviest_two\" of transition \"Load\" answered 3 tokens for input arc \
         \"parcels\", which takes 2; it answers exactly the arc's number of the tokens it was \
         handed",
        "{lines:#?}"
    );
}
