//! Which nets are driven, and the turns, on the wire (PROTOCOL.md §12.3 and
//! §12.5), by the nets of the conformance net `turns`: the saved form of a net
//! a token carries says whether the nets of each of its places are autonomous,
//! which an `inject` sets; a `step` is no turn; a `fire` launches in a net
//! that its own offer let go; and one that fails before it takes anything uses
//! no turn.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, Param, Params, TakeArc, TieBreak};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

use crate::nets;

use crate::gate;

use gate::{Gate, Wakes, settle};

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
        self.send_and(method, params, true)
    }

    /// [`send`](Wire::send), where what is in flight is waited for only if the
    /// call is to `follow` it.
    fn send_and(&mut self, method: &str, params: Value, follow: bool) -> Vec<Value> {
        let request = Request {
            id: "1".into(),
            method: method.into(),
            params,
        };
        let sent = settle(&mut self.0, &self.1, Input::Request(request), follow);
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

/// `Depot`, whose `Check in` takes each of two papers, inline as `Scrap` is,
/// which takes a van. The one van has `Refuel`, which waits at `gate`, and then
/// `Load` to fire. It stands in the depot, or `in_a_yard`, at the port `Vans` of
/// a subnet.
fn depot(gate: &Gate, in_a_yard: bool) -> Result<Net, petritype_runner::LoadError> {
    let waits = gate.clone();
    let mut van = NetBuilder::new();
    let tank = van.place::<u32>("Tank");
    let boxes = van.place::<u32>("Boxes");
    van.seed(tank, [1]);
    van.seed(boxes, [1, 2]);
    let refuels = move |_: Lent<u32>| waits.pass();
    let arcs = (TakeArc::new(tank).named("tank"),);
    van.transition("Refuel", arcs, (), refuels).priority(1.0);
    let arcs = (TakeArc::new(boxes).named("box"),);
    van.transition("Load", arcs, (), |_: Lent<u32>| {}).inline();
    let van = van.build()?;
    let mut b = NetBuilder::new();
    let vans = if in_a_yard {
        let mut yard = NetBuilder::new();
        let bays = yard.place_nested::<Net>("Vans");
        yard.port(bays);
        yard.seed(bays, [van]);
        let yard = b.subnet_place("Yard", yard.build()?);
        b.port_of::<Net>(yard, "Vans")
    } else {
        let vans = b.place_nested::<Net>("Vans");
        b.seed(vans, [van]);
        vans
    };
    let papers = b.place::<u32>("Papers");
    b.serializable(papers);
    b.port(papers);
    b.seed(papers, [1, 2]);
    let arcs = (TakeArc::new(papers).named("paper"),);
    b.transition("Check in", arcs, (), |_: Lent<u32>| {})
        .inline();
    let arcs = (TakeArc::new(vans).named("van"),);
    b.transition("Scrap", arcs, (), |_: Lent<Net>| {}).inline();
    Ok(b.build()?)
}

/// The library's test of this name, for a `fire` of the runner. `Scrap`, which
/// waits for the van, holds it still; it is switched off, and only the next
/// offer of the depot is left to let go of the van.
#[test]
fn a_fire_launches_in_a_net_that_its_own_first_offer_let_go() {
    fires_launch_in_the_van_let_go(false);
}

/// The same where the van is two levels down.
#[test]
fn a_fire_launches_in_a_net_two_levels_down_that_its_offer_let_go() {
    fires_launch_in_the_van_let_go(true);
}

fn fires_launch_in_the_van_let_go(in_a_yard: bool) {
    let gate = Gate::new();
    let waits = gate.clone();
    let entry = NetEntry::new("depot", move |_| depot(&waits, in_a_yard));
    let mut wire = Wire::loaded(vec![entry], "depot");
    let fired = |wire: &mut Wire| {
        let answer = wire.send_and("fire", json!({}), false).pop();
        let answer = answer.expect("an answer")["result"].take();
        let firing = &answer["firings"][0];
        let inside = firing.get("path").is_some();
        (firing["transition"].clone(), inside)
    };
    wire.result("switch_off", json!({"transition": "Scrap"}));
    assert_eq!(fired(&mut wire), (json!("Check in"), false));
    assert_eq!(fired(&mut wire), (json!("Refuel"), true));
    wire.send_and("switch_on", json!({"transition": "Scrap"}), false);
    assert_eq!(fired(&mut wire), (json!("Check in"), false));
    gate.open();
    wire.1.take(1);
    settle(&mut wire.0, &wire.1, Input::Returned, false);
    wire.result("switch_off", json!({"transition": "Scrap"}));
    assert_eq!(fired(&mut wire), (json!("Load"), true));
    wire.result("inject", json!({"place": "Papers", "token": 3}));
    assert_eq!(fired(&mut wire), (json!("Check in"), false));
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

/// A parameter whose copy panics while it is `broken`.
#[derive(serde::Serialize, serde::Deserialize)]
struct Limit {
    #[serde(skip)]
    broken: Arc<AtomicBool>,
}

impl Clone for Limit {
    fn clone(&self) -> Limit {
        assert!(!self.broken.load(Ordering::SeqCst), "it is broken");
        let broken = Arc::clone(&self.broken);
        Limit { broken }
    }
}

/// A net of three boxes whose `{name} A` and `{name} B`, chosen by round robin,
/// each take one and are handed a copy of `limit`; `nets` stand in it.
fn loading(name: &str, limit: Limit, nets: Vec<Net>) -> Net {
    let mut b = NetBuilder::new();
    b.tie_break(TieBreak::RoundRobin);
    b.param("limit", limit);
    let boxes = b.place::<u32>("Boxes");
    b.seed(boxes, [1, 2, 3]);
    let inside = b.place_nested::<Net>("Inside");
    b.seed(inside, nets);
    for which in ["A", "B"] {
        let arcs = (
            TakeArc::new(boxes).named("box"),
            Param::<Limit>::named("limit"),
        );
        b.transition(
            format!("{name} {which}"),
            arcs,
            (),
            |_: Lent<u32>, _: Limit| {},
        )
        .inline();
    }
    b.build().expect("a net of boxes")
}

/// Refused as the copy panics, a `fire` that leaves the choice to the net has
/// used no turn of the net that was to launch, nor its round robin.
#[test]
fn a_launch_that_fails_before_it_takes_anything_takes_no_turn() {
    for (inside, before, after) in [
        (
            false,
            vec!["Yard A", "Van A"],
            ["Yard B", "Van B", "Yard A"],
        ),
        (true, vec!["Yard A"], ["Van A", "Yard B", "Van B"]),
    ] {
        let broken: Arc<AtomicBool> = Arc::default();
        let breaks = Arc::clone(&broken);
        let factory = move |_: &Params| {
            let of = |breaks_here: bool| Limit {
                broken: if breaks_here {
                    Arc::clone(&breaks)
                } else {
                    Arc::default()
                },
            };
            let van = loading("Van", of(inside), Vec::new());
            Ok::<_, petritype_runner::LoadError>(loading("Yard", of(!inside), vec![van]))
        };
        let mut wire = Wire::loaded(vec![NetEntry::new("yard", factory)], "yard");
        let fires = |wire: &mut Wire| {
            let fired = wire.result("fire", json!({}));
            let transition = &fired["firings"][0]["transition"];
            transition.as_str().expect("a name").to_owned()
        };
        for name in before {
            assert_eq!(fires(&mut wire), name, "inside: {inside}");
        }
        broken.store(true, Ordering::SeqCst);
        let refused = wire.answer("fire", json!({}));
        broken.store(false, Ordering::SeqCst);
        let words = refused["error"]["message"].as_str().expect("words");
        assert!(words.contains("it is broken"), "{refused}");
        let next = [(); 3].map(|()| fires(&mut wire));
        assert_eq!(next, after, "inside: {inside}");
    }
}
