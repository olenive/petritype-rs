//! Which nets are driven, and the turns, on the wire (PROTOCOL.md §12.3 and
//! §12.5), by the nets of the conformance net `turns`: the saved form of a net
//! a token carries says whether the nets of each of its places are autonomous,
//! which an `inject` sets; and a `step` is no turn.

use std::time::Duration;

use petritype::{Net, NetBuilder, Params};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

use crate::nets;

use crate::gate;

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

    /// The ids of the teams in `Crew`.
    fn teams(&mut self) -> Vec<Value> {
        let state = self.result("get_state", json!({}));
        let teams = state["marking"]["places"]["Crew"]["tokens"].as_array();
        let teams = teams.expect("tokens").iter();
        teams.map(|team| team["id"].clone()).collect()
    }
}

/// `Crew` of `turns` alone, a port, holding one `Team`.
fn yard(_: &Params) -> Result<Net, petritype_runner::LoadError> {
    let templates = nets::turns::templates();
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let crew = b.place_nested::<Net>("Crew");
    b.serializable(crew);
    b.port(crew);
    let team = templates.build("Team", &Params::new());
    b.seed(crew, [team.expect("a team")]);
    Ok(b.build()?)
}

#[test]
fn a_token_goes_over_the_wire_with_which_nets_are_driven_in_the_net_it_carries() {
    let mut wire = Wire::loaded(vec![NetEntry::new("yard", yard)], "yard");
    let first = wire.teams().remove(0);
    let mut team = wire.result("get_token", json!({"id": first}))["value"].take();
    assert_eq!(team["autonomous"], json!({"Helpers": true}));
    let helper = &team["marking"]["Helpers"][0];
    assert_eq!(helper["autonomous"], json!({}), "a worker holds no nets");

    team["autonomous"]["Helpers"] = json!(false);
    let injected = wire.result("inject", json!({"place": "Crew", "token": team}));
    assert_eq!(injected["status"], "injected");
    let second = wire.teams().remove(1);
    let path = json!([{"place": "Crew", "token": second, "net": ""}]);
    let state = wire.result("get_state", json!({"path": path}));
    let places = state["topology"]["places"].as_array().expect("places");
    let helpers = places.iter().find(|place| place["name"] == "Helpers");
    assert_eq!(helpers.expect("declared")["autonomous"], false);

    team["autonomous"] = json!({});
    let refused = wire.answer("inject", json!({"place": "Crew", "token": team}));
    assert_eq!(refused["error"]["code"], "invalid_token", "{refused}");
    let words = refused["error"]["message"].as_str().expect("words");
    assert!(
        words.contains(
            "the saved net does not say whether nets are autonomous in place \"Helpers\""
        ),
        "{words}"
    );
    assert_eq!(wire.teams().len(), 2);
}

/// Only a `fire` that names no transition is a turn (§6.3): the team has had
/// one, so the next is the net's own, and the first worker's comes after it.
/// Were the step the net's turn, the next would be the worker's.
#[test]
fn a_step_is_no_turn() {
    let mut wire = Wire::loaded(nets::turns_registry(), "turns");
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
    assert_eq!(fired("fire"), one("Forward", 0));
    assert_eq!(fired("fire"), one("Work", 1));
    assert_eq!(fired("fire"), one("Work", 1));
    assert_eq!(fired("fire"), one("Plan", 1));
    assert_eq!(fired("step"), one("Forward", 0));
    assert_eq!(fired("fire"), one("Forward", 0), "the net's own turn still");
    assert_eq!(fired("fire"), one("Work", 1), "and then the worker's");
}
