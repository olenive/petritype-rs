//! The key `quiescent` on the wire (`rules/nets-inside-nets.md` 24,
//! PROTOCOL.md §5.1 to §5.3 and §13): a state lists it, and gives it with
//! each token, only at a place where an arc of the net filters on it; a query
//! and a `distinct` read it at any place that holds nets; and the state of a
//! transition names the failure inside that keeps the key false. Every
//! function is inline.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use petritype::{
    ExternalState, Filter, Guard, InhibitorArc, Lent, Net, NetBuilder, Stepping, TakeArc,
};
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
    fn of(net: impl Fn() -> Result<Net, LoadError> + Send + Sync + 'static) -> H {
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

/// `Close yard` waits until no car has work left. The car whose guard fails counts as
/// one that has, and the state and the refusal name that failure.
#[test]
fn an_inhibitor_arc_that_a_failure_inside_closes_names_it() {
    let closing = || {
        let mut b = NetBuilder::new();
        let cars = b.place_nested::<Net>("Cars");
        let evening = b.place::<u32>("Evenings");
        b.stepping(cars, Stepping::TakeTurns);
        b.seed(cars, [car(0, false)?, car(1, true)?]);
        b.seed(evening, [1]);
        let arcs = (TakeArc::new(evening).named("evening"),);
        let has_work = Filter::equal("quiescent", false);
        b.transition("Close yard", arcs, (), |_: Lent<u32>| ())
            .inhibitor(InhibitorArc::new(cars).filter(has_work).named("busy"))
            .inline();
        Ok(b.build()?)
    };
    let mut h = H::of(closing);
    let state = h.ask("get_state", json!({}))["result"].clone();
    let token = &state["marking"]["places"]["Cars"]["tokens"][1];
    let close = &state["transitions"]["Close yard"];
    assert_eq!(close["enabled"], false);
    assert_eq!(
        close["failure_inside"],
        json!({
            "place": "Cars", "token": token["id"],
            "path": [{"place": "Cars", "token": token["id"], "net": ""}],
            "nested_id": token["nets"][0]["nested_id"],
            "transition": "Drain oil", "error_type": "panic", "message": BROKEN,
        })
    );
    let refused = h.ask("fire", json!({"transition": "Close yard"}));
    assert_eq!(refused["error"]["code"], "not_enabled");
    let words = refused["error"]["message"].as_str().unwrap();
    let ending = format!(
        "; key \"quiescent\" of token {} at place \"Cars\" is false because transition \
         \"Drain oil\" in its net could not be judged: panicked: {BROKEN}",
        token["id"].as_str().unwrap()
    );
    assert!(words.ends_with(&ending), "{words}");
}

/// Each request that needs to know whether the car is quiescent asks its
/// guard, which reads external state, once: a state, which tells the key and
/// what is enabled in both nets, a fire that leaves the choice to the net, and
/// a started net's one turn, whichever of the car and the yard comes first.
#[test]
fn a_request_asks_a_function_that_reads_external_state_once() {
    for rule in [
        Stepping::InnerFirst,
        Stepping::TakeTurns,
        Stepping::OuterFirst,
    ] {
        for method in ["get_state", "fire", "start"] {
            let asked = Arc::new(AtomicU32::new(0));
            let calls = Arc::clone(&asked);
            let mut h = H::of(move || scrapyard(rule, &calls));
            asked.store(0, Ordering::SeqCst);
            let answer = h.ask(method, json!({}));
            assert!(answer.get("result").is_some(), "{method}: {answer:#}");
            while h.0.wants_tick() {
                h.0.handle(Input::Tick);
            }
            assert_eq!(asked.load(Ordering::SeqCst), 1, "{rule:?}, {method}");
        }
    }
}

/// A yard whose `Crush` takes a quiescent car that a filter accepts besides,
/// which accepts none, and one car whose guard reads external state, says no
/// and counts its calls in `asked`: nothing can launch.
fn scrapyard(rule: Stepping, asked: &Arc<AtomicU32>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let tank = b.place::<u32>("Oil");
    b.seed(tank, [1]);
    let calls = Arc::clone(asked);
    let take = (TakeArc::new(tank).named("oil"),);
    b.transition("Drain oil", take, (), |_: Lent<u32>| ())
        .inline()
        .guard(Guard::function("warm", ("oil",), move |_: &u32| {
            calls.fetch_add(1, Ordering::SeqCst);
            false
        }))
        .reads_external_state(ExternalState::new());
    let car = b.build()?;
    let mut b = NetBuilder::new();
    let cars = b.place_nested::<Net>("Cars");
    b.stepping(cars, rule);
    b.seed(cars, [car]);
    let wanted = Filter::all_of([
        Filter::equal("quiescent", true),
        Filter::function("never", |_: &Net| false),
    ]);
    let take = (TakeArc::new(cars).filter(wanted).named("car"),);
    b.transition("Crush", take, (), |_: Lent<Net>| ()).inline();
    let mut net = b.build()?;
    net.check_kept_answers(false);
    Ok(net)
}
