//! The key `quiescent` on the wire (`rules/nets-inside-nets.md` 24,
//! PROTOCOL.md §5.1 to §5.3 and §13): a state lists it, and gives it with
//! each token, only at a place where an arc of the net filters on it; a query
//! and a `distinct` read it at any place that holds nets; and the state of a
//! transition names the failure inside that keeps the key false. Every
//! function is inline.

use std::time::Duration;

use petritype::{Filter, Guard, Lent, Net, NetBuilder, Stepping, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

const BROKEN: &str = "the clock on the wall is broken";

/// A car with `oil` tokens, whose guard fails where `broken`.
fn car(oil: u32, broken: bool) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let tank = b.place::<u32>("Oil");
    b.seed(tank, 0..oil);
    let mut drain = b.transition(
        "Drain oil",
        (TakeArc::new(tank).named("oil"),),
        (),
        |_: Lent<u32>| (),
    );
    drain.inline();
    if broken {
        drain.guard(Guard::function("warm", ("oil",), |_: &u32| -> bool {
            panic!("{BROKEN}")
        }));
    }
    Ok(b.build()?)
}

/// `inner` in the place `Seats` of a net of its own, `depth` times.
fn deeper(inner: Net, depth: usize) -> Result<Net, LoadError> {
    let mut carried = inner;
    for _ in 0..depth {
        let mut b = NetBuilder::new();
        let seats = b.place_nested::<Net>("Seats");
        b.seed(seats, [carried]);
        carried = b.build()?;
    }
    Ok(carried)
}

/// The scrapyard: `Crush` takes a quiescent car from `Cars`; no arc filters
/// on the key at `Sold`.
fn yard(cars: Vec<Net>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    let place = b.place_nested::<Net>("Cars");
    b.stepping(place, Stepping::TakeTurns);
    b.key(place, "plate", |_: &Net| 7_i64);
    b.seed(place, cars);
    let sold = b.place_nested::<Net>("Sold");
    b.seed(sold, [car(0, false)?]);
    b.transition(
        "Crush",
        (TakeArc::new(place)
            .filter(Filter::equal("quiescent", true))
            .named("car"),),
        (),
        |_: Lent<Net>| (),
    )
    .inline();
    Ok(b.build()?)
}

struct H(Owner);

impl H {
    fn of(net: fn() -> Result<Net, LoadError>) -> H {
        let nets = vec![NetEntry::new("yard", move |_: &Params| net())];
        let mut h = H(Owner::new(
            nets,
            Default::default(),
            Duration::from_secs(30),
        ));
        assert_eq!(
            h.ask("load", json!({"net": "yard"}))["result"]["status"],
            "loaded"
        );
        h
    }

    /// The answer to a request, the last line written for it.
    fn ask(&mut self, method: &str, params: Value) -> Value {
        let request = Request {
            id: "1".into(),
            method: method.into(),
            params,
        };
        let written = self.0.handle(Input::Request(request));
        let mut lines = written.into_iter().filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str::<Value>(&line).unwrap()),
            Outgoing::Exit => None,
        });
        lines.rfind(|line| line["id"] == "1").expect("an answer")
    }
}

#[test]
fn a_state_shows_the_key_only_where_an_arc_filters_on_it() {
    let mut h = H::of(|| yard(vec![car(1, false)?, car(0, false)?]));
    let state = h.ask("get_state", json!({}))["result"].clone();
    let places = state["topology"]["places"].as_array().unwrap();
    let place = |name: &str| places.iter().find(|place| place["name"] == name).unwrap();
    assert_eq!(
        place("Cars")["keys"],
        json!([{"name": "plate", "kind": "whole"}, {"name": "quiescent", "kind": "boolean"}])
    );
    assert!(place("Sold")["keys"].is_null());
    let arc = &state["topology"]["arcs"][0];
    assert_eq!(
        arc["filter"],
        json!({"function": "equal", "key": "quiescent", "value": true})
    );
    let marking = &state["marking"]["places"];
    let keys = |at: usize| marking["Cars"]["tokens"][at]["keys"].clone();
    assert_eq!(keys(0), json!({"plate": 7, "quiescent": false}));
    assert_eq!(keys(1), json!({"plate": 7, "quiescent": true}));
    assert!(marking["Sold"]["tokens"][0]["keys"].is_null());
}

#[test]
fn a_query_reads_the_key_at_any_place_that_holds_nets() {
    let mut h = H::of(|| yard(vec![car(1, false)?, car(0, false)?]));
    let truly = json!({"function": "equal", "key": "quiescent", "value": true});
    let found = h.ask("query", json!({"filter": truly}))["result"].clone();
    let places: Vec<&Value> = found["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|found| &found["place"])
        .collect();
    assert_eq!(places, ["Cars", "Sold"]);
    let values = h.ask("distinct", json!({"key": "quiescent"}))["result"].clone();
    assert_eq!(values["values"], json!([false, true]));
    let sold = json!({"key": "quiescent", "places": ["Sold"]});
    assert_eq!(h.ask("distinct", sold)["result"]["values"], json!([true]));
    let wrong = json!({"function": "less_than", "key": "quiescent", "value": 3});
    let refused = h.ask("query", json!({"filter": wrong}));
    assert_eq!(refused["error"]["code"], "invalid_params");
}

fn broken_car() -> Result<Net, LoadError> {
    yard(vec![car(1, true)?])
}

fn broken_trailer() -> Result<Net, LoadError> {
    yard(vec![deeper(car(1, true)?, 1)?])
}

#[test]
fn why_a_transition_is_not_enabled_names_a_failure_inside() {
    for (net, depth) in [
        (broken_car as fn() -> Result<Net, LoadError>, 0),
        (broken_trailer, 1),
    ] {
        let mut h = H::of(net);
        let state = h.ask("get_state", json!({}))["result"].clone();
        let token = &state["marking"]["places"]["Cars"]["tokens"][0];
        assert_eq!(token["keys"]["quiescent"], false);
        let mut path = vec![json!({"place": "Cars", "token": token["id"], "net": ""})];
        let mut nested_id = token["nets"][0]["nested_id"].clone();
        if depth == 1 {
            let inside = h.ask("get_state", json!({"nested_id": nested_id}))["result"].clone();
            let seat = &inside["marking"]["places"]["Seats"]["tokens"][0];
            path.push(json!({"place": "Seats", "token": seat["id"], "net": ""}));
            nested_id = seat["nets"][0]["nested_id"].clone();
        }
        let crush = &state["transitions"]["Crush"];
        assert_eq!(crush["enabled"], false);
        assert_eq!(
            crush["failure_inside"],
            json!({
                "place": "Cars", "token": token["id"], "path": path, "nested_id": nested_id,
                "transition": "Drain oil", "error_type": "panic", "message": BROKEN,
            })
        );
        let refused = h.ask("fire", json!({"transition": "Crush"}));
        assert_eq!(refused["error"]["code"], "not_enabled");
        let words = refused["error"]["message"].as_str().unwrap();
        let ending = format!(
            "; key \"quiescent\" of token {} at place \"Cars\" is false because transition \
             \"Drain oil\" in its net could not be judged: panicked: {BROKEN}",
            token["id"].as_str().unwrap()
        );
        assert!(words.ends_with(&ending), "{words}");
    }
    let mut h = H::of(|| yard(vec![car(1, false)?]));
    let state = h.ask("get_state", json!({}))["result"].clone();
    assert!(state["transitions"]["Crush"]["failure_inside"].is_null());
}
