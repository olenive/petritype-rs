//! A read arc that names a whole subnet, on the wire (`rules/nets-inside-nets.md` 5,
//! PROTOCOL.md §5.2, §12.3 and §12.7): the arc names the subnet place and no port, the
//! refusals name the firing that reads the subnet, and a transition that waits for it is
//! told as one that waits for a free token. The net is the harbour and its ship's hold.

use std::time::Duration;

use petritype::{Filter, Lent, Net, NetBuilder, PlaceRef, ReadArc, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

/// The hold, with 3 crates stowed, and `Stow`.
fn hold() -> Result<Net, LoadError> {
    let mut b = exposed();
    let hatch = b.place::<String>("Hatch");
    let crates = b.place::<String>("Crates");
    b.port(hatch);
    b.serializable(hatch);
    b.serializable(crates);
    b.seed(crates, vec!["tea".to_owned(); 3]);
    b.transition(
        "Stow",
        (TakeArc::new(hatch).named("crate"),),
        (crates.named("crates").passing_on("crate"),),
        |one: Lent<String>| (one.pass_on(),),
    )
    .inline();
    b.completion_criterion(crates).at_least(3);
    Ok(b.build()?)
}

/// `Sail` reads a completed hold and `Inspect` a quiescent one; `Load` puts at its port.
/// Each waits for its launch if it is among `reserved`.
fn harbour(reserved: &[&str], autonomous: bool) -> Result<Net, LoadError> {
    let mut b = exposed();
    let hold = b.subnet_place("Hold", hold()?);
    b.autonomous(hold, autonomous);
    let hatch: PlaceRef<String> = b.port_of(hold, "Hatch");
    let orders = b.place::<u32>("Orders");
    let permits = b.place::<u32>("Permits");
    let lorry = b.place::<String>("Lorry");
    b.serializable(orders);
    b.serializable(permits);
    b.serializable(lorry);
    b.seed(orders, [1]);
    b.seed(permits, [1]);
    b.seed(lorry, ["tea".to_owned()]);
    for (name, key, place) in [
        ("Sail", "completed", orders),
        ("Inspect", "quiescent", permits),
    ] {
        let arc = ReadArc::new(hold).filter(Filter::equal(key, true));
        let mut sail = b.transition(
            name,
            (arc.named("hold"), TakeArc::new(place).named("order")),
            (),
            |_: &Net, _: Lent<u32>| {},
        );
        sail.inline();
        if reserved.contains(&name) {
            sail.waits_for_launch();
        }
    }
    let mut load = b.transition(
        "Load",
        (TakeArc::new(lorry).named("crate"),),
        (hatch.named("hatch"),),
        |one: Lent<String>| ((*one).clone(),),
    );
    load.inline();
    if reserved.contains(&"Load") {
        load.waits_for_launch();
    }
    Ok(b.build()?)
}

struct H(Owner);

impl H {
    fn of(reserved: &'static [&'static str], autonomous: bool) -> H {
        let net = move |_: &Params| harbour(reserved, autonomous);
        let nets = vec![NetEntry::new("harbour", net)];
        let limit = Duration::from_secs(30);
        let mut h = H(Owner::new(nets, Default::default(), limit));
        let loaded = h.ask("load", json!({"net": "harbour"}));
        assert_eq!(loaded["result"]["status"], "loaded", "{loaded}");
        h
    }

    fn lines(&mut self, method: &str, params: Value) -> Vec<Value> {
        let request = Request {
            id: "1".into(),
            method: method.into(),
            params,
        };
        let written = self.0.handle(Input::Request(request));
        let lines = written.into_iter().filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str::<Value>(&line).unwrap()),
            Outgoing::Exit => None,
        });
        lines.collect()
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        let mut lines = self.lines(method, params).into_iter();
        lines.rfind(|line| line["id"] == "1").expect("an answer")
    }

    fn state(&mut self) -> Value {
        self.ask("get_state", json!({}))["result"].clone()
    }

    /// How the transitions stand by each `enabled` line that a request sends.
    fn told(&mut self, method: &str, params: Value) -> Vec<(String, u64, bool)> {
        let mut told = Vec::new();
        for line in self.lines(method, params) {
            if line["method"] == "enabled" {
                for (name, each) in line["params"]["transitions"].as_object().unwrap() {
                    told.push((
                        name.clone(),
                        each["enabling_degree"].as_u64().unwrap(),
                        each["waiting_for_free_token"].as_bool().unwrap(),
                    ));
                }
            }
        }
        told.sort();
        told
    }
}

#[test]
fn the_wire_beside_a_subnet_that_is_read() {
    let mut h = H::of(&["Sail", "Inspect"], true);
    let state = h.state();
    let arcs = state["topology"]["arcs"].as_array().unwrap();
    let arcs: Vec<_> = arcs
        .iter()
        .filter(|arc| arc["transition"] == "Sail" && arc["place"] == "Hold")
        .collect();
    assert_eq!(
        json!(arcs),
        json!([{
            "name": "hold", "place": "Hold", "transition": "Sail", "direction": "in", "does": "read",
            "filter": {"function": "equal", "key": "completed", "value": true},
        }])
    );
    let answer = h.ask("fire", json!({"transition": "Sail"}));
    assert_eq!(
        answer["result"]["reserved"],
        json!([{"firing": 1, "transition": "Sail"}])
    );
    let state = h.state();
    let load = &state["transitions"]["Load"];
    assert_eq!(load["waiting_for_free_token"], true);
    assert_eq!(load["enabling_degree"], 0);
    let tokens = state["transitions"]["Sail"]["reserved"][0]["tokens"].as_array();
    let tokens: Vec<_> = tokens
        .unwrap()
        .iter()
        .map(|token| &token["place"])
        .collect();
    assert_eq!(json!(tokens), json!(["Orders"]), "a subnet is no token");
    let within = json!({"path": [{"place": "Hold"}]});
    let inner = h.ask("get_state", within.clone())["result"].clone();
    assert!(
        inner.get("held_by").is_none(),
        "as for a firing at a port: {inner}"
    );
    let refused = h.ask(
        "inject",
        json!({"path": [{"place": "Hold"}], "place": "Hatch", "token": "tar"}),
    );
    assert_eq!(refused["error"]["code"], "held_by_firing", "{refused}");
    let words = refused["error"]["message"].as_str().unwrap();
    assert!(
        words
            .contains("firing 1 of transition \"Sail\", which reads the whole subnet, is reserved"),
        "{words}"
    );
    let refused = h.ask("fire", json!({"transition": "Load"}));
    assert_eq!(refused["error"]["code"], "tokens_being_read", "{refused}");
    let words = refused["error"]["message"].as_str().unwrap();
    assert!(
        words.contains(
            "transition \"Load\", which puts into a port of the subnet of \"Hold\", waits: firing \
             1 of transition \"Sail\", reserved, reads it, until it lands or is cancelled, and "
        ),
        "{words}"
    );
}

/// The hold has 3 crates, and nothing is under way there. A firing that is to put at its
/// port, and its end, each send an `enabled` line of the transitions that read the hold.
#[test]
fn the_wire_tells_how_a_transition_that_reads_a_subnet_stands() {
    let mut h = H::of(&["Load"], false);
    let state = h.state();
    for name in ["Sail", "Inspect"] {
        assert_eq!(state["transitions"][name]["enabling_degree"], 1, "{name}");
    }
    let readers = |told: Vec<(String, u64, bool)>| {
        let readers = told.into_iter().filter(|(name, ..)| name != "Load");
        readers.collect::<Vec<_>>()
    };
    let both = |degree, waits| ["Inspect", "Sail"].map(|name| (name.to_owned(), degree, waits));
    let told = h.told("fire", json!({"transition": "Load"}));
    assert_eq!(readers(told), both(0, true));
    assert_eq!(h.state()["waiting"]["kind"], "launch", "waited for first");
    let told = h.told("cancel", json!({"transition": "Load"}));
    assert_eq!(readers(told), both(1, false));
}

/// What a net waits for where a transition waits for a subnet: the subnet place, with no
/// token's id.
#[test]
fn what_waits_for_a_subnet_is_told_with_no_token() {
    let mut h = H::of(&["Load"], false);
    h.ask("fire", json!({"transition": "Load"}));
    let state = h.state();
    let sail = &state["transitions"]["Sail"];
    assert_eq!(sail["waiting_for_free_token"], true, "{sail}");
    let refused = h.ask("fire", json!({"transition": "Sail"}));
    assert_eq!(refused["error"]["code"], "tokens_being_read");
    let words = refused["error"]["message"].as_str().unwrap();
    assert!(
        words.contains(
            "transition \"Sail\", which reads the whole subnet of \"Hold\", waits: firing 1 of \
             transition \"Load\", reserved, puts into a port of it, until it lands or is \
             cancelled, and a firing reads a subnet only while no other changes it"
        ),
        "{words}"
    );
}
