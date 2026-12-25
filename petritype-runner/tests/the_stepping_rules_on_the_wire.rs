//! The stepping rules on the wire (PROTOCOL.md §12.3 and §12.5), by the nets
//! of the conformance net `stepping-rules`: the saved form of a net a token
//! carries gives its rules, which an `inject` sets; and a `step` is no turn
//! among the nets that take turns.

use std::time::Duration;

use petritype::{Net, NetBuilder, Params};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

#[path = "../examples/parcel_runner/nets.rs"]
#[allow(
    dead_code,
    reason = "the conformance nets, of which this uses the one with every stepping rule"
)]
mod nets;

#[path = "common/gate.rs"]
#[allow(
    dead_code,
    reason = "shared by several tests, each of which uses a part"
)]
mod gate;

use gate::{Wakes, settle};

struct Wire(Owner, Wakes);

impl Wire {
    /// The net `name`, the one net `registry` carries, loaded.
    fn loaded(registry: Vec<NetEntry>, name: &str) -> Wire {
        let mut owner = Owner::new(registry, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut wire = Wire(owner, wakes);
        wire.result("load", json!({ "net": name }));
        wire
    }

    /// Every line a request is answered with, the answer last, and none in
    /// flight after it.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        let request = Request {
            id: "1".into(),
            method: method.into(),
            params,
        };
        let sent = settle(&mut self.0, &self.1, Input::Request(request), true);
        sent.into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("a JSON line")),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn answer(&mut self, method: &str, params: Value) -> Value {
        self.send(method, params).pop().expect("an answer")
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let mut answer = self.answer(method, params);
        assert!(answer.get("result").is_some(), "{answer}");
        answer["result"].take()
    }

    /// The ids of the teams in `Early`.
    fn teams(&mut self) -> Vec<Value> {
        let state = self.result("get_state", json!({}));
        let teams = state["marking"]["places"]["Early"]["tokens"].as_array();
        let teams = teams.expect("tokens").iter();
        teams.map(|team| team["id"].clone()).collect()
    }
}

/// `Early` of `stepping-rules` alone, a port, holding one `Team`.
fn yard(_: &Params) -> Result<Net, petritype_runner::LoadError> {
    let templates = nets::stepping_rules::templates();
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let early = b.place_nested::<Net>("Early");
    b.serializable(early);
    b.port(early);
    let team = templates.build("Team", &Params::new());
    b.seed(early, [team.expect("a team")]);
    Ok(b.build()?)
}

#[test]
fn a_token_goes_over_the_wire_with_the_rules_of_the_net_it_carries() {
    let mut wire = Wire::loaded(vec![NetEntry::new("yard", yard)], "yard");
    let first = wire.teams().remove(0);
    let mut team = wire.result("get_token", json!({"id": first}))["value"].take();
    assert_eq!(team["stepping"], json!({"Helpers": "take_turns"}));
    let helper = &team["marking"]["Helpers"][0];
    assert_eq!(helper["stepping"], json!({}), "a worker holds no nets");

    team["stepping"]["Helpers"] = json!("passive");
    let injected = wire.result("inject", json!({"place": "Early", "token": team}));
    assert_eq!(injected["status"], "injected");
    let second = wire.teams().remove(1);
    let path = json!([{"place": "Early", "token": second, "net": ""}]);
    let state = wire.result("get_state", json!({"path": path}));
    let places = state["topology"]["places"].as_array().expect("places");
    let helpers = places.iter().find(|place| place["name"] == "Helpers");
    assert_eq!(helpers.expect("declared")["stepping"], "passive");

    team["stepping"] = json!({});
    let refused = wire.answer("inject", json!({"place": "Early", "token": team}));
    assert_eq!(refused["error"]["code"], "invalid_token", "{refused}");
    let words = refused["error"]["message"].as_str().expect("words");
    assert!(
        words.contains("the saved net gives no stepping rule for place \"Helpers\""),
        "{words}"
    );
    assert_eq!(wire.teams().len(), 2);
}

/// Only a `fire` that names no transition takes turns (§6.3): `Early` has
/// had its three firings and the ring starts at the net itself, so were the
/// step its turn, the next would be the worker's in `Ring`.
#[test]
fn a_step_is_no_turn() {
    let mut wire = Wire::loaded(nets::stepping_rules_registry(), "stepping-rules");
    let mut fired = |method: &str| -> Vec<(String, usize)> {
        let lines = wire.send(method, json!({"wait": true}));
        assert!(lines.iter().all(|line| line.get("error").is_none()));
        let launched = lines.iter().filter_map(|mut line| {
            let mut depth = 0;
            while line["method"] == "nested" {
                depth = line["params"]["path"].as_array().expect("a path").len();
                line = &line["params"]["event"];
            }
            let name = line["params"]["transition"].as_str().map(str::to_owned);
            (line["method"] == "launched").then(|| (name.expect("a name"), depth))
        });
        launched.collect()
    };
    let one = |name: &str, depth| vec![(name.to_owned(), depth)];
    assert_eq!(fired("fire"), one("Plan", 1));
    assert_eq!(fired("fire"), one("Work", 2));
    assert_eq!(fired("fire"), one("Work", 2));
    assert_eq!(fired("step"), one("Forward", 0));
    assert_eq!(fired("fire"), one("Forward", 0), "the net's own turn still");
    assert_eq!(fired("fire"), one("Work", 1), "and then the worker's");
}
