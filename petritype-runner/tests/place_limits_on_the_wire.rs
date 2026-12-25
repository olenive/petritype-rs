//! A place's limits as the wire tells them (PROTOCOL.md §3, §5, §7, §12.7):
//! a place's `capacity` and `minimum` in the topology; what a place with a
//! capacity holds, `out` and `coming`, beside its tokens present, a port
//! counted once for both nets; what a firing holds, `room_reserved` and
//! `left_behind`, in its transition's state and in its `reserved` or
//! `launched`; why a transition is held back, `held_back`, in its state and
//! its `enabled` entry; room reserved or freed at a port as a change of the
//! port; and the refusals `place_full` and `below_minimum`. Every net here
//! is built by hand; every transition function runs inline, so that a
//! firing lands within the call that launches it.

use std::time::Duration;

use petritype::control::Control;
use petritype::{Lent, Net, NetBuilder, Params as NetParams, Reach, ResetArc, TakeArc, Templates};
use petritype_runner::protocol::{ErrorCode, Request};
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params, StatusCell};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

// ----- the nets ------------------------------------------------------------------

/// `Stock` moves a parcel from `Inbox`, whose minimum is 1, to `Shelf`,
/// which holds one, waiting for its launch, two at once; `Clear` moves it on
/// to `Bin`, which holds one, waiting for its launch too; `Pass` moves a
/// parcel from `Inbox` to `Floor`, which holds five, launched as it is
/// chosen. The control `add` injects a parcel into `Shelf`.
fn shop(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    let bin = b.place::<u32>("Bin");
    let floor = b.place::<u32>("Floor");
    for place in [inbox, shelf, bin, floor] {
        b.serializable(place);
    }
    b.minimum(inbox, 1);
    b.capacity(shelf, 1);
    b.capacity(bin, 1);
    b.capacity(floor, 5);
    b.seed(inbox, [1, 2, 3]);
    b.transition(
        "Stock",
        (TakeArc::new(inbox).named("n"),),
        (shelf.named("shelf").passing_on("n"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .waits_for_launch()
    .auto_concurrency(2)
    .inline();
    b.transition(
        "Clear",
        (TakeArc::new(shelf).named("item"),),
        (bin.named("bin").passing_on("item"),),
        |item: Lent<u32>| (item.pass_on(),),
    )
    .waits_for_launch()
    .inline();
    b.transition(
        "Pass",
        (TakeArc::new(inbox).named("n"),),
        (floor.named("floor").passing_on("n"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .inline();
    b.control(Control::inject("add", "Add", shelf, |_, _| 7));
    b.exposed();
    Ok(b.build()?)
}

/// `Move` takes a coin from `Float`, whose minimum is 1, into `Shelf`,
/// which holds one and starts full.
fn float(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let float = b.place::<u32>("Float");
    let shelf = b.place::<u32>("Shelf");
    b.serializable(float);
    b.serializable(shelf);
    b.minimum(float, 1);
    b.capacity(shelf, 1);
    b.seed(float, [1]);
    b.seed(shelf, [9]);
    b.transition(
        "Move",
        (TakeArc::new(float).named("coin"),),
        (shelf.named("shelf").passing_on("coin"),),
        |coin: Lent<u32>| (coin.pass_on(),),
    )
    .inline();
    b.exposed();
    Ok(b.build()?)
}

/// `Sweep` takes every parcel of `Pile` into `Shelf`, which holds two;
/// `Drain` takes every coin of `Till`, whose minimum is 3, into `Sink`.
/// Both wait for their launch.
fn sweep(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let pile = b.place::<u32>("Pile");
    let shelf = b.place::<u32>("Shelf");
    let till = b.place::<u32>("Till");
    let sink = b.place::<u32>("Sink");
    b.capacity(shelf, 2);
    b.minimum(till, 3);
    b.seed(pile, [1, 2, 3, 4]);
    b.seed(till, [1, 2, 3, 4]);
    b.transition(
        "Sweep",
        (ResetArc::new(pile).named("all"),),
        (shelf.named("swept").passing_on("all"),),
        |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    )
    .waits_for_launch()
    .inline();
    b.transition(
        "Drain",
        (ResetArc::new(till).named("coins"),),
        (sink.named("sink").passing_on("coins"),),
        |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    )
    .waits_for_launch()
    .inline();
    Ok(b.build()?)
}

/// `Kiln` is a subnet place whose subnet's port `Hatch` holds one; `Load`
/// may put a pot from `Pots` there, waiting for its launch, and puts none.
/// `Private` is a place of the subnet that is no port. Declared exposed, so
/// that a host may inject at the port by the pair.
fn kiln(_: &Params) -> Result<Net, LoadError> {
    let mut inner = NetBuilder::new();
    let hatch = inner.place::<u32>("Hatch");
    inner.serializable(hatch);
    inner.port(hatch);
    inner.capacity(hatch, 1);
    let private = inner.place::<u32>("Private");
    inner.serializable(private);
    inner.capacity(private, 1);
    inner.seed(private, [3]);
    let mut b = NetBuilder::new();
    let kiln = b.subnet_place("Kiln", inner.build()?);
    let into = b.port_of::<u32>(kiln, "Hatch");
    let pots = b.place::<u32>("Pots");
    b.serializable(pots);
    b.seed(pots, [1, 2]);
    b.transition(
        "Load",
        (TakeArc::new(pots).named("pot"),),
        (into.named("load").at_most(1),),
        |_: Lent<u32>| (None::<u32>,),
    )
    .waits_for_launch()
    .inline();
    b.exposed();
    Ok(b.build()?)
}

/// The template `Unit`: its port `Orders In` holds one.
fn unit_templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Unit", |_: &NetParams| {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders In");
        b.serializable(orders);
        b.port(orders);
        b.capacity(orders, 1);
        b.build()
    });
    templates
}

/// `Field` holds a `Unit`; `Hand Over` moves an order from `Orders` into
/// it, its reach passing the order on, waiting for its launch. Declared
/// exposed.
fn field(_: &Params) -> Result<Net, LoadError> {
    let templates = unit_templates();
    let unit = templates
        .build("Unit", &NetParams::new())
        .map_err(|error| LoadError::Other(error.to_string()))?;
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let orders = b.place::<String>("Orders");
    let field = b.place_nested::<Net>("Field");
    b.serializable(orders);
    b.serializable(field);
    b.seed(orders, ["a".to_owned(), "b".to_owned()]);
    b.seed(field, [unit]);
    b.transition(
        "Hand Over",
        (
            TakeArc::new(orders).named("order"),
            TakeArc::new(field)
                .reaching([Reach::new("Orders In").passing_on("order")])
                .named("unit"),
        ),
        (field.named("unit").passing_on("unit"),),
        |order: Lent<String>,
         unit: Lent<Net>|
         -> Result<(petritype::PassOn<Net>,), petritype::NetError> {
            let tray = unit
                .place_ref::<String>("Orders In")
                .expect("a unit has a tray");
            unit.net().put_lent(tray, order)?;
            Ok((unit.pass_on(),))
        },
    )
    .waits_for_launch()
    .inline();
    b.exposed();
    Ok(b.build()?)
}

/// `Field`, empty, and `Visit`, whose reach names `Orders In` with no
/// most: a `Unit` that arrives there is refused.
fn bare_field(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.templates(&unit_templates());
    let field = b.place_nested::<Net>("Field");
    b.serializable(field);
    b.transition(
        "Visit",
        (TakeArc::new(field).reaching(["Orders In"]).named("unit"),),
        (field.named("unit").passing_on("unit"),),
        |unit: Lent<Net>| (unit.pass_on(),),
    );
    b.exposed();
    Ok(b.build()?)
}

// ----- the harness -----------------------------------------------------------------

struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    fn loaded(name: &'static str, factory: fn(&Params) -> Result<Net, LoadError>) -> H {
        let entry = NetEntry::new(name, factory);
        let mut owner = Owner::new(vec![entry], StatusCell::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            next: 0,
        };
        let lines = h.send("load", json!({"net": name, "threads": 4}));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:?}"
        );
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let input = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("result").is_some(), "{last}");
        last["result"].clone()
    }

    fn error(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("error").is_some(), "{last}");
        assert!(
            lines[..lines.len() - 1].is_empty(),
            "a refusal changes nothing and tells nothing: {lines:?}"
        );
        last["error"].clone()
    }

    fn state(&mut self) -> Value {
        self.result("get_state", json!({}))
    }
}

/// The notifications among `lines` of `method`, their params.
fn told(lines: &[Value], method: &str) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| line["method"] == method)
        .map(|line| line["params"].clone())
        .collect()
}

/// The `held_back` of `transition` in an `enabled` among `lines`, or
/// `Value::Null` where none tells one.
fn enabled_entry(lines: &[Value], transition: &str) -> Option<Value> {
    told(lines, "enabled")
        .into_iter()
        .rev()
        .find_map(|params| params["transitions"].get(transition).cloned())
}

/// `{count, out, coming}` of `place` in `state`, each `null` when absent.
fn holding(state: &Value, place: &str) -> Value {
    let entry = &state["marking"]["places"][place];
    json!([entry["count"], entry.get("out"), entry.get("coming")])
}

// ----- A: a place's limits in the topology -------------------------------------------

#[test]
fn a_place_tells_its_capacity_and_its_minimum_and_a_port_its_own() {
    let mut h = H::loaded("shop", shop);
    let places = h.state()["topology"]["places"].clone();
    let limits: Vec<Value> = places
        .as_array()
        .unwrap()
        .iter()
        .map(|place| json!([place["name"], place.get("capacity"), place.get("minimum")]))
        .collect();
    assert_eq!(
        limits,
        [
            json!(["Inbox", null, 1]),
            json!(["Shelf", 1, null]),
            json!(["Bin", 1, null]),
            json!(["Floor", 5, null]),
        ]
    );
    let mut h = H::loaded("kiln", kiln);
    let kiln = h.state()["topology"]["places"]
        .as_array()
        .unwrap()
        .iter()
        .find(|place| place["name"] == "Kiln")
        .unwrap()
        .clone();
    assert!(kiln.get("capacity").is_none());
    assert_eq!(kiln["ports"][0]["capacity"], 1);
    let pots = h.state()["topology"]["places"]
        .as_array()
        .unwrap()
        .iter()
        .find(|place| place["name"] == "Pots")
        .unwrap()
        .clone();
    assert!(
        pots.get("capacity").is_none() && pots.get("minimum").is_none(),
        "a place that declares neither carries neither"
    );
}

// ----- D, E, F: what a place and a firing hold, why a transition waits ------------

/// A reservation holds room from its reservation: its `reserved` and its
/// state tell it, the place counts it as coming, and the second firing is
/// held back by the room the first reserved, told in its state and its
/// `enabled` entry and refused by name; the launch tells no room again,
/// and the landing frees it. A firing that takes from the place has its
/// token out. A place with no capacity tells neither.
#[test]
fn room_reserved_is_told_held_and_freed() {
    let mut h = H::loaded("shop", shop);
    let state = h.state();
    assert_eq!(holding(&state, "Shelf"), json!([0, 0, 0]));
    assert_eq!(holding(&state, "Inbox"), json!([3, null, null]));
    assert!(state["transitions"]["Stock"].get("held_back").is_none());

    let lines = h.send("fire", json!({"transition": "Stock"}));
    let reserved = told(&lines, "reserved");
    assert_eq!(
        reserved[0]["room_reserved"],
        json!([{"place": "Shelf", "room": 1}])
    );
    assert!(reserved[0].get("left_behind").is_none(), "none left behind");
    let room = json!({"limit": "room", "arc": "shelf", "place": "Shelf"});
    assert_eq!(
        enabled_entry(&lines, "Stock").expect("Stock's entry changed")["held_back"],
        room
    );
    let state = h.state();
    assert_eq!(holding(&state, "Shelf"), json!([0, 0, 1]));
    let stock = &state["transitions"]["Stock"];
    assert_eq!(
        stock["reserved"][0]["room_reserved"],
        json!([{"place": "Shelf", "room": 1}])
    );
    assert_eq!(
        (&stock["enabled"], &stock["held_back"]),
        (&json!(false), &room)
    );
    let refused = h.error("fire", json!({"transition": "Stock"}));
    assert_eq!(refused["code"], "not_enabled");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .ends_with("no room in place \"Shelf\": it has room for 0 and the firing needs 1"),
        "{refused}"
    );

    let lines = h.send("launch", json!({"transition": "Stock"}));
    let launched = told(&lines, "launched");
    assert!(
        launched[0].get("room_reserved").is_none(),
        "told at its reservation"
    );
    assert_eq!(holding(&h.state(), "Shelf"), json!([1, 0, 0]));

    // Clear takes the parcel from the shelf: it is out, and keeps its room.
    let lines = h.send("fire", json!({"transition": "Clear"}));
    assert_eq!(
        told(&lines, "reserved")[0]["room_reserved"],
        json!([{"place": "Bin", "room": 1}])
    );
    let state = h.state();
    assert_eq!(holding(&state, "Shelf"), json!([0, 1, 0]), "out with Clear");
    assert_eq!(
        state["transitions"]["Stock"]["held_back"], room,
        "looks empty, is full"
    );

    // Launched as it is chosen, a firing tells its room in its `launched`.
    let lines = h.send("fire", json!({"transition": "Pass"}));
    assert_eq!(
        told(&lines, "launched")[0]["room_reserved"],
        json!([{"place": "Floor", "room": 1}])
    );
    assert_eq!(holding(&h.state(), "Floor"), json!([1, 0, 0]), "landed");
}

/// A transition held back by a minimum is told so and refused by name,
/// and a change of `held_back` alone is a change of its entry.
#[test]
fn a_minimum_holds_back_and_a_change_of_why_is_told() {
    let mut h = H::loaded("float", float);
    let state = h.state();
    let minimum = json!({"limit": "minimum", "arc": "coin", "place": "Float"});
    assert_eq!(state["transitions"]["Move"]["held_back"], minimum);
    let refused = h.error("fire", json!({"transition": "Move"}));
    assert_eq!(refused["code"], "not_enabled");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .ends_with("place \"Float\" keeps 1: 1 is present and the firing would take 1"),
        "{refused}"
    );
    // A second coin keeps the minimum; the full shelf holds it back now.
    let lines = h.send("inject", json!({"place": "Float", "token": 2}));
    let entry = enabled_entry(&lines, "Move").expect("the entry changed with its reason alone");
    assert_eq!(entry["enabling_degree"], 0);
    assert_eq!(
        entry["held_back"],
        json!({"limit": "room", "arc": "shelf", "place": "Shelf"})
    );
}

/// An arc of every token held below what its filter accepts tells, in its
/// `reserved` and in its state, how many it left and the place whose limit
/// it was: the room of the place it feeds, or its own place's minimum.
#[test]
fn an_arc_of_every_token_tells_what_it_left_behind() {
    let mut h = H::loaded("sweep", sweep);
    let lines = h.send("fire", json!({"transition": "Sweep"}));
    let room = json!([{"arc": "all", "left": 2, "place": "Shelf", "limit": "room"}]);
    let reserved = told(&lines, "reserved");
    assert_eq!(reserved[0]["left_behind"], room);
    assert_eq!(
        reserved[0]["room_reserved"],
        json!([{"place": "Shelf", "room": 2}])
    );
    let lines = h.send("fire", json!({"transition": "Drain"}));
    let minimum = json!([{"arc": "coins", "left": 3, "place": "Till", "limit": "minimum"}]);
    assert_eq!(told(&lines, "reserved")[0]["left_behind"], minimum);
    let state = h.state();
    assert_eq!(
        state["transitions"]["Sweep"]["reserved"][0]["left_behind"],
        room
    );
    assert_eq!(
        state["transitions"]["Drain"]["reserved"][0]["left_behind"],
        minimum
    );
    assert!(
        state["transitions"]["Drain"]["reserved"][0]
            .get("room_reserved")
            .is_none()
    );
    let lines = h.send("launch", json!({"transition": "Sweep"}));
    assert!(told(&lines, "launched")[0].get("left_behind").is_none());
}

// ----- H1: room at a port ---------------------------------------------------------

/// Room reserved at a port, and freed there by a landing that puts
/// nothing, is a change of the port: the subnet's stamp rides along, and
/// the port's entry tells the same `coming` in both nets' states. While the
/// reservation stands, an inject at the port is `held_by_firing` (it was
/// `place_full`, the room counted, before a firing on a port held the
/// subnet against writes there too).
#[test]
fn room_reserved_or_freed_at_a_port_is_a_change_of_the_port() {
    let mut h = H::loaded("kiln", kiln);
    let state = h.state();
    let hatch = &state["marking"]["places"]["Kiln"]["ports"]["Hatch"];
    assert_eq!(
        json!([hatch["count"], hatch["out"], hatch["coming"]]),
        json!([0, 0, 0])
    );
    let nested = state["marking"]["places"]["Kiln"]["subnet"]["nested_id"].clone();

    let lines = h.send("fire", json!({"transition": "Load"}));
    let reserved = told(&lines, "reserved");
    assert_eq!(
        reserved[0]["room_reserved"],
        json!([{"place": "Kiln", "port": "Hatch", "room": 1}])
    );
    assert_eq!(reserved[0]["subnet_marking_stamps"], json!({"Kiln": 1}));
    let outer = h.state();
    let inner = h.result("get_state", json!({"nested_id": nested}));
    assert_eq!(
        outer["marking"]["places"]["Kiln"]["ports"]["Hatch"]["coming"],
        1
    );
    assert_eq!(
        inner["marking"]["places"]["Hatch"]["coming"], 1,
        "counted once"
    );
    assert_eq!(inner["marking_stamp"], 1);
    // Load's firing, reserved with an arc on the port, holds the kiln still:
    // nothing is written there from outside until it ends. The place has no
    // room either, for that firing's, which is told first.
    let refused = h.error(
        "inject",
        json!({"place": "Kiln", "port": "Hatch", "token": 5}),
    );
    assert_eq!(refused["code"], "place_full");
    assert_eq!(refused["data"]["also"][0]["code"], "held_by_firing");
    assert_eq!(
        refused["data"]["also"][0]["message"],
        "the subnet of place \"Kiln\" is held still while firing 1 of transition \"Load\", which \
         has an arc on one of its ports, is reserved"
    );

    let lines = h.send("launch", json!({"transition": "Load"}));
    let landed = told(&lines, "landed");
    assert_eq!(landed[0]["produced"], json!([]));
    assert_eq!(
        landed[0]["subnet_marking_stamps"],
        json!({"Kiln": 2}),
        "the room freed is a change of the port"
    );
    let inner = h.result("get_state", json!({"nested_id": nested}));
    assert_eq!(inner["marking"]["places"]["Hatch"]["coming"], 0);
}

// ----- E2, F1, H2: a carried net -------------------------------------------------

/// Room reserved in a net a taken token carries is named by that net's
/// nested id and the place's name there; that net's state counts it as
/// coming while the firing holds the net, which its own stream tells in a
/// `held` line, moving its stamp by one; and once the place is full, the
/// transition is held back naming it.
#[test]
fn room_in_a_carried_net_is_named_by_its_nested_id() {
    let mut h = H::loaded("field", field);
    let state = h.state();
    let unit = state["marking"]["places"]["Field"]["tokens"][0]["nets"][0]["nested_id"].clone();
    let before = h.result("get_state", json!({"nested_id": unit}));
    assert_eq!(before["marking"]["places"]["Orders In"]["coming"], 0);
    let lines = h.send("fire", json!({"transition": "Hand Over"}));
    assert_eq!(
        told(&lines, "reserved")[0]["room_reserved"],
        json!([{"place": "Orders In", "nested_id": unit, "room": 1}])
    );
    let held = h.result("get_state", json!({"nested_id": unit}));
    assert_eq!(held["marking"]["places"]["Orders In"]["coming"], 1);
    let stamp = before["marking_stamp"].as_u64().unwrap() + 1;
    assert_eq!(
        held["marking_stamp"], stamp,
        "the reservation moves the stamp of the net it holds by one"
    );
    assert_eq!(
        told(&lines, "nested")[0]["event"],
        json!({"method": "held", "params": {
            "held_by": [{"firing": 1, "transition": "Hand Over", "reserved": true}],
            "places": [{"place": "Orders In", "coming": 1}],
            "marking_stamp": stamp, "running": false, "running_stamp": 0}})
    );
    let state = h.state();
    assert_eq!(
        state["transitions"]["Hand Over"]["reserved"][0]["room_reserved"],
        json!([{"place": "Orders In", "nested_id": unit, "room": 1}])
    );
    h.send("launch", json!({"transition": "Hand Over"}));
    let state = h.state();
    let carrier = &state["marking"]["places"]["Field"]["tokens"][0];
    let unit = carrier["nets"][0]["nested_id"].clone();
    assert_eq!(
        state["transitions"]["Hand Over"]["held_back"],
        json!({"limit": "room", "arc": "unit", "place": "Orders In", "nested_id": unit})
    );
    let refused = h.error("fire", json!({"transition": "Hand Over"}));
    assert_eq!(refused["code"], "not_enabled");
    assert_eq!(
        refused["message"],
        format!(
            "firing \"Hand Over\" by name is refused: transition \"Hand Over\" is not enabled: \
             no room in place \
             \"Orders In\" of net \"Unit\" (nested_id {}), which token {} of place \
             \"Field\" carries: it has room for 0 and the firing needs 1",
            unit.as_str().unwrap(),
            carrier["id"].as_str().unwrap()
        ),
        "the carried net named as the wire names it"
    );
}

// ----- G: refused writes -----------------------------------------------------------

/// An inject over a place's capacity is `place_full`, at a plain place, at
/// a port by the pair and in a net inside by its nested id, after every
/// other refusal: a token that does not decode is `invalid_token`, and a
/// place of an encapsulated net that is no port `encapsulated_net`. A press
/// of an inject control is refused as the inject is. Nothing changes.
#[test]
fn a_write_over_a_capacity_is_place_full_after_every_other_refusal() {
    let mut h = H::loaded("shop", shop);
    h.result("press", json!({"control": "add"}));
    let full = h.error("inject", json!({"place": "Shelf", "token": 8}));
    assert_eq!(full["code"], "place_full");
    assert!(
        full["message"].as_str().unwrap().contains("Shelf"),
        "the library's words: {full}"
    );
    let pressed = h.error("press", json!({"control": "add"}));
    assert_eq!(pressed, full, "refused as the inject is");
    let bad = h.error("inject", json!({"place": "Shelf", "token": "eight"}));
    assert_eq!(bad["code"], "invalid_token");
    assert_eq!(holding(&h.state(), "Shelf"), json!([1, 0, 0]));

    // Inside a subnet by its nested id, where the subnet is encapsulated:
    // a port takes the token, so the full port is `place_full`.
    let mut h = H::loaded("kiln", kiln);
    let nested = h.state()["marking"]["places"]["Kiln"]["subnet"]["nested_id"].clone();
    h.result(
        "inject",
        json!({"place": "Hatch", "token": 1, "nested_id": nested}),
    );
    let full = h.error(
        "inject",
        json!({"place": "Hatch", "token": 2, "nested_id": nested}),
    );
    assert_eq!(full["code"], "place_full");
    let bad = h.error(
        "inject",
        json!({"place": "Hatch", "token": "two", "nested_id": nested}),
    );
    assert_eq!(bad["code"], "invalid_token");
    let shielded = h.error(
        "inject",
        json!({"place": "Private", "token": 4, "nested_id": nested}),
    );
    assert_eq!(
        shielded["code"], "encapsulated_net",
        "a full place that is no port"
    );
}

/// The refusals of a write map to their codes: `place_full` and
/// `below_minimum` for the library's, whichever request met them, and a
/// net refused on arrival because an arc reaches one of its places with a
/// capacity and no most is `invalid_token`.
#[test]
fn a_net_whose_reach_has_no_most_is_refused_on_arrival_as_an_invalid_token() {
    let mut h = H::loaded("bare-field", bare_field);
    let unit =
        json!({"template": "Unit", "marking": {}, "params": {}, "switched_on": {}, "stepping": {}});
    let refused = h.error("inject", json!({"place": "Field", "token": unit}));
    assert_eq!(refused["code"], "invalid_token", "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("Orders In"),
        "the library's words: {refused}"
    );
    assert_eq!(h.state()["marking"]["places"]["Field"]["count"], 0);
}

#[test]
fn the_two_codes_spell_as_the_protocol_names_them() {
    assert_eq!(ErrorCode::PlaceFull.as_str(), "place_full");
    assert_eq!(ErrorCode::BelowMinimum.as_str(), "below_minimum");
    let read: ErrorCode = serde_json::from_value(json!("below_minimum")).unwrap();
    assert_eq!(read, ErrorCode::BelowMinimum);
}
