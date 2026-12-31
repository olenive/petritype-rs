//! A net a token carries, held by a firing of the net around, as the wire
//! tells it (PROTOCOL.md §7.1, §12.3, §12.7): the `held` line in that net's
//! own stream at each moment its holders or the room a firing holds in it
//! change, raising its stamp by one; a net deeper inside a held net,
//! whose state names no holder; a read at a port, a change of the port for
//! the net on the other side; and the `enabled` of every net whose entries
//! changed, a held net's own and the nets around a net that fired among
//! them.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{
    Clock, Lent, ManualTime, Net, NetBuilder, Params as NetParams, PlaceRef, Reach, ReadArc,
    TakeArc, Templates, Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Host, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, PATIENCE, Wakes, settle};

/// The real-time limit of a transition function that is abandoned here.
const LIMIT: Duration = Duration::from_millis(10);

// ----- the nets ------------------------------------------------------------------

/// The template `Unit`: its port `Orders In` holds `capacity`, and its own
/// transition `Make` moves a part from `Parts` there, inline, or, where it
/// `waits` for its launch, reserving room there as it is chosen.
fn unit_templates(capacity: u32, waits: bool) -> Templates {
    let mut templates = Templates::new();
    templates.register("Unit", move |_: &NetParams| {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders In");
        let parts = b.place::<String>("Parts");
        b.serializable(orders);
        b.serializable(parts);
        b.port(orders);
        b.capacity(orders, capacity);
        b.seed(parts, ["p".to_owned()]);
        let mut make = b.transition(
            "Make",
            (TakeArc::new(parts).named("part"),),
            (orders.named("order").passing_on("part"),),
            |part: Lent<String>| (part.pass_on(),),
        );
        if waits {
            make.waits_for_launch();
        } else {
            make.inline();
        }
        b.build()
    });
    templates
}

/// `Field` holds a `Unit` the `templates` build; `Hand Over` moves an order
/// from `Orders` into it, its reach passing the order on, its transition
/// function held at the gate: waiting for its launch, or, with `limit` and
/// the real time it is read on, launched as it is chosen and abandoned once
/// that real-time limit is up. Declared exposed.
fn field_with(
    gate: &Gate,
    limit: Option<(Duration, &ManualTime)>,
    templates: Templates,
) -> Result<Net, LoadError> {
    let unit = templates
        .build("Unit", &NetParams::new())
        .map_err(|error| LoadError::Other(error.to_string()))?;
    let mut b = NetBuilder::new();
    if let Some((_, hand)) = limit {
        b.clock(Clock::real().source(hand.clone()));
    }
    b.templates(&templates);
    let orders = b.place::<String>("Orders");
    let field = b.place_nested::<Net>("Field");
    b.serializable(orders);
    b.serializable(field);
    b.seed(orders, ["a".to_owned()]);
    b.seed(field, [unit]);
    let held = gate.clone();
    let mut hand_over = b.transition(
        "Hand Over",
        (
            TakeArc::new(orders).named("order"),
            TakeArc::new(field)
                .reaching([Reach::new("Orders In").passing_on("order")])
                .named("unit"),
        ),
        (field.named("unit").passing_on("unit"),),
        move |order: Lent<String>,
              unit: Lent<Net>|
              -> Result<(petritype::PassOn<Net>,), petritype::NetError> {
            held.pass();
            let tray = unit
                .place_ref::<String>("Orders In")
                .expect("a unit has a tray");
            unit.net().put_lent(tray, order)?;
            Ok((unit.pass_on(),))
        },
    );
    match limit {
        Some((limit, _)) => {
            hand_over.real_time_limit(limit);
        }
        None => {
            hand_over.waits_for_launch();
        }
    }
    b.exposed();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

fn field(_: &Params, gate: &Gate, _: &ManualTime) -> Result<Net, LoadError> {
    field_with(gate, None, unit_templates(1, false))
}

fn slow_field(_: &Params, gate: &Gate, hand: &ManualTime) -> Result<Net, LoadError> {
    field_with(gate, Some((LIMIT, hand)), unit_templates(1, false))
}

/// A field whose unit's `Orders In` holds two, and whose `Make` waits for
/// its launch: a deep step reserves room there for it.
fn busy_field(_: &Params, gate: &Gate, _: &ManualTime) -> Result<Net, LoadError> {
    field_with(gate, None, unit_templates(2, true))
}

/// A bare net with one place, `Tools`, a port.
fn shed() -> Net {
    let mut b = NetBuilder::new();
    let tools = b.place::<u32>("Tools");
    b.port(tools);
    b.serializable(tools);
    b.seed(tools, [1]);
    b.build().expect("a shed")
}

/// `Yard` holds a shed; `Look A` and `Look B` read it, inline, and `Scrap`
/// takes it and puts nothing back, inline too. Declared exposed.
fn readers(_: &Params, _: &Gate, _: &ManualTime) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [shed()]);
    for name in ["Look A", "Look B"] {
        b.transition(name, (ReadArc::new(yard).named("shed"),), (), |_: &Net| ())
            .inline();
    }
    b.transition(
        "Scrap",
        (TakeArc::new(yard).named("shed"),),
        (),
        |_: Lent<Net>| (),
    )
    .inline();
    b.exposed();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// `Yard` holds a cart, which holds a crate, a bare net, in its nested
/// place `Crates`, and the subnet `Axle`; `Haul` takes the cart and puts it
/// back, its transition function held at the gate. Every net declared
/// exposed.
fn carts(_: &Params, gate: &Gate, _: &ManualTime) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let crates = b.place_nested::<Net>("Crates");
    b.seed(crates, [shed()]);
    b.subnet_place("Axle", shed());
    b.exposed();
    let cart = b.build()?;
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [cart]);
    let held = gate.clone();
    b.transition(
        "Haul",
        (TakeArc::new(yard).named("cart"),),
        (yard.named("cart").passing_on("cart"),),
        move |cart: Lent<Net>| {
            held.pass();
            (cart.pass_on(),)
        },
    );
    b.exposed();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// The loaded net's `Yard` holds a net whose `Lot` holds a net whose
/// `Work` moves a job from `In` to `Out`, its transition function held at
/// the gate; the middle net's own `Use` takes what its `Lot` holds and puts
/// it back.
fn chain(_: &Params, gate: &Gate, _: &ManualTime) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("In");
    let done = b.place::<u32>("Out");
    b.seed(jobs, [1]);
    let held = gate.clone();
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (done.named("job").passing_on("job"),),
        move |job: Lent<u32>| {
            held.pass();
            (job.pass_on(),)
        },
    );
    b.exposed();
    let inner = b.build()?;
    let mut b = NetBuilder::new();
    let lot = b.place_nested::<Net>("Lot");
    b.seed(lot, [inner]);
    b.transition(
        "Use",
        (TakeArc::new(lot).named("net"),),
        (),
        |_: Lent<Net>| {},
    )
    .inline();
    b.exposed();
    let mut middle = b.build()?;
    middle.had_its_turn();
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [middle]);
    b.exposed();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// The subnet `Harbour`, whose port `Bay` holds a 5 and whose own `Peek`
/// reads it, chosen by a deep step; the net around reads it through its
/// place for the port with `Look` and takes it with `Haul`, each by name,
/// each with the real-time limit `LIMIT`, read on `hand`. Every transition
/// function waits at the gate.
fn harbour(_: &Params, gate: &Gate, hand: &ManualTime) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let bay = b.place::<u32>("Bay");
    b.port(bay);
    b.serializable(bay);
    b.seed(bay, [5]);
    let held = gate.clone();
    b.transition(
        "Peek",
        (ReadArc::new(bay).named("bay"),),
        (),
        move |_: &u32| held.pass(),
    );
    let dock = b.build()?;
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let harbour = b.subnet_place("Harbour", dock);
    let window = b.port_of::<u32>(harbour, "Bay");
    let held = gate.clone();
    b.transition(
        "Look",
        (ReadArc::new(window).named("bay"),),
        (),
        move |_: &u32| held.pass(),
    )
    .real_time_limit(LIMIT);
    let held = gate.clone();
    b.transition(
        "Haul",
        (TakeArc::new(window).named("bay"),),
        (),
        move |_: Lent<u32>| held.pass(),
    )
    .real_time_limit(LIMIT);
    b.exposed();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

// ----- the harness -----------------------------------------------------------------

/// Which net has the `Sail` of [`dock_with`]: the one whose port the ship is in, or the one
/// around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Around,
    Inside,
}

/// `Dock` is a subnet with a ship in its port `Ships`, which `Sail`, of the net on `side`,
/// reads or, with `takes`, takes. Its first try fails, and its second begins a minute later.
/// With `waits`, that try fails as it runs out of its limit, `LIMIT` by that source of real
/// time, its function at that gate.
fn dock_with(
    side: Side,
    takes: bool,
    waits: Option<(&Gate, &ManualTime)>,
) -> Result<Net, LoadError> {
    let sail = |b: &mut NetBuilder, ships: PlaceRef<u32>| {
        let calls = AtomicU32::new(0);
        let gate = waits.map(|(gate, _)| gate.clone());
        let sails = move || match (&gate, calls.fetch_add(1, Ordering::SeqCst)) {
            (Some(gate), 0) => {
                gate.pass();
                Ok(())
            }
            (None, 0) => Err(std::io::Error::other("no wind")),
            _ => Ok(()),
        };
        let mut sail = if takes {
            let arc = (TakeArc::new(ships).named("ship"),);
            b.transition("Sail", arc, (), move |_: Lent<u32>| sails())
        } else {
            let arc = (ReadArc::new(ships).named("ship"),);
            b.transition("Sail", arc, (), move |_: &u32| sails())
        };
        sail.tries(2)
            .wait_between_tries(Timing::after(Duration::from_secs(60)));
        if waits.is_some() {
            sail.real_time_limit(LIMIT);
        } else {
            sail.inline();
        }
    };
    let mut b = NetBuilder::new();
    b.exposed();
    let ships = b.place::<u32>("Ships");
    b.port(ships);
    b.seed(ships, [7]);
    if side == Side::Inside {
        sail(&mut b, ships);
    }
    let dock = b.build()?;
    let mut b = NetBuilder::new();
    if let Some((_, hand)) = waits {
        b.clock(Clock::real().source(hand.clone()));
    }
    let dock = b.subnet_place("Dock", dock);
    if side == Side::Around {
        let ships = b.port_of::<u32>(dock, "Ships");
        sail(&mut b, ships);
    }
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    /// The real time a net with a real-time limit reads.
    hand: ManualTime,
    next: u64,
    /// Whether the lines that follow while a firing is in flight are fed
    /// too: each transition function's return, or, once a limit is up, a
    /// tick.
    follow: bool,
}

/// What builds a net here, its functions held at the gate it is handed, and
/// a real-time limit, where it has one, read on the real time handed too.
type Factory = fn(&Params, &Gate, &ManualTime) -> Result<Net, LoadError>;

impl H {
    /// The net `factory` builds, loaded as `name`.
    fn with(name: &'static str, factory: Factory) -> H {
        let gate = Gate::new();
        let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
        let (held, source) = (gate.clone(), hand.clone());
        let nets = vec![NetEntry::new(name, move |params: &Params| {
            factory(params, &held, &source)
        })];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            hand,
            next: 0,
            follow: false,
        };
        let lines = h.send("load", json!({"net": name, "threads": 4}));
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let input = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        lines(settle(&mut self.owner, &self.wakes, input, self.follow))
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("result").is_some(), "{last}");
        last["result"].clone()
    }

    fn state(&mut self, of: &Value) -> Value {
        self.result("get_state", json!({"nested_id": of}))
    }

    /// Fires `transition`, the first transition function to come to the
    /// gate, waits for it there, so that it has begun, moves real time on
    /// to `LIMIT`, and feeds the tick that fails its firing: the lines of
    /// both, in order.
    fn fire_out_of_time(&mut self, transition: &str) -> Vec<Value> {
        let mut told = self.send("fire", json!({"transition": transition}));
        self.gate.arrivals(1);
        self.hand.move_on(LIMIT);
        told.extend(self.tick());
        told
    }

    fn tick(&mut self) -> Vec<Value> {
        lines(settle(&mut self.owner, &self.wakes, Input::Tick, true))
    }

    /// Lets the `calls` held go, the gate shut again for those to come,
    /// and feeds their returns.
    fn let_go(&mut self, calls: usize) -> Vec<Value> {
        self.wakes.all_taken();
        for _ in 0..calls {
            self.gate.let_one();
        }
        self.wakes.take(calls);
        lines(settle(&mut self.owner, &self.wakes, Input::Returned, false))
    }
}

fn lines(outgoing: Vec<Outgoing>) -> Vec<Value> {
    outgoing
        .into_iter()
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
            Outgoing::Exit => None,
        })
        .collect()
}

/// The nested id of the one net of the first token of `place` in `state`.
fn carried(state: &Value, place: &str) -> Value {
    state["marking"]["places"][place]["tokens"][0]["nets"][0]["nested_id"].clone()
}

/// The `{method, params}` of each `nested` line of `lines` about the net
/// `of`, with the wrapper's path.
fn inside(lines: &[Value], of: &Value) -> Vec<(String, Value, Value)> {
    lines
        .iter()
        .filter(|line| line["method"] == "nested" && line["params"]["nested_id"] == *of)
        .map(|line| {
            let event = &line["params"]["event"];
            (
                event["method"].as_str().unwrap().to_owned(),
                event["params"].clone(),
                line["params"]["path"].clone(),
            )
        })
        .collect()
}

/// The `held` lines of `lines` about the net `of`, their params.
fn held_lines(lines: &[Value], of: &Value) -> Vec<Value> {
    inside(lines, of)
        .into_iter()
        .filter(|(method, ..)| method == "held")
        .map(|(_, params, _)| params)
        .collect()
}

/// The methods of `lines`, each `nested` line by its own method, and a
/// response as `"result"`.
fn methods(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| match line["method"].as_str() {
            Some("nested") => format!(
                "nested {}",
                line["params"]["event"]["method"].as_str().unwrap()
            ),
            Some(method) => method.to_owned(),
            None => "result".to_owned(),
        })
        .collect()
}

/// One net as a reader that follows its stream alone keeps it, from a
/// `get_state` on: its stamp, its holders, what each place holds and has
/// coming, and its transitions' entries.
struct Mirror {
    id: Value,
    stamp: u64,
    path: Value,
    held_by: Value,
    places: BTreeMap<String, (u64, Value)>,
    entries: BTreeMap<String, Value>,
}

/// The members of a transition's state an `enabled` entry tells.
fn entry(state: &Value) -> Value {
    let mut entry = json!({});
    for key in [
        "enabling_degree",
        "waiting_for_free_token",
        "firable",
        "waiting_for_thread",
        "held_back",
    ] {
        if let Some(value) = state.get(key) {
            entry[key] = value.clone();
        }
    }
    entry
}

impl Mirror {
    fn read(state: &Value) -> Mirror {
        let places = state["marking"]["places"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, place)| {
                let count = place["count"].as_u64().unwrap();
                (
                    name.clone(),
                    (count, place.get("coming").cloned().unwrap_or(Value::Null)),
                )
            })
            .collect();
        let entries = state["transitions"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, transition)| (name.clone(), entry(transition)))
            .collect();
        Mirror {
            id: state["nested_id"].clone(),
            stamp: state["marking_stamp"].as_u64().unwrap(),
            path: state["path"].clone(),
            held_by: state.get("held_by").cloned().unwrap_or(json!([])),
            places,
            entries,
        }
    }

    /// Applies the lines of `lines` about this net, each state line one
    /// stamp beyond the last, each `enabled` at the stamp it follows.
    fn follow(&mut self, lines: &[Value]) {
        for (method, params, path) in inside(lines, &self.id) {
            let stamp = params["marking_stamp"].as_u64().unwrap();
            if method == "enabled" {
                assert_eq!(stamp, self.stamp, "an enabled moves no stamp");
                for (name, told) in params["transitions"].as_object().unwrap() {
                    self.entries.insert(name.clone(), told.clone());
                }
                continue;
            }
            assert_eq!(stamp, self.stamp + 1, "{method}: one more than the last");
            self.stamp = stamp;
            self.path = path;
            match method.as_str() {
                "held" => {
                    self.held_by = params["held_by"].clone();
                    for place in params["places"].as_array().into_iter().flatten() {
                        let name = place["place"].as_str().unwrap();
                        self.places.get_mut(name).unwrap().1 = place["coming"].clone();
                    }
                }
                "added" => {
                    self.places
                        .get_mut(params["place"].as_str().unwrap())
                        .unwrap()
                        .0 += 1
                }
                "removed" => {
                    self.places
                        .get_mut(params["place"].as_str().unwrap())
                        .unwrap()
                        .0 -= 1
                }
                other => panic!("this net tells no {other} here"),
            }
        }
    }

    /// Whether what the stream told agrees with a fresh `get_state`.
    fn agrees(&self, state: &Value) {
        let fresh = Mirror::read(state);
        assert_eq!(fresh.stamp, self.stamp, "the stamp");
        assert_eq!(fresh.path, self.path, "the path");
        assert_eq!(fresh.held_by, self.held_by, "who holds it");
        assert_eq!(fresh.places, self.places, "what each place holds");
        assert_eq!(fresh.entries, self.entries, "each transition's entry");
    }
}

// ----- rule 7: a held net's own transitions --------------------------------------

/// While a firing of the net around holds room in a place of a net it
/// took, that net's own transitions that put there are held back by that
/// room, as the place's `coming` shows.
#[test]
fn a_held_net_s_own_transition_is_held_back_by_the_room_its_holder_reserved() {
    let mut h = H::with("field", field);
    let unit = carried(&h.result("get_state", json!({})), "Field");
    let before = h.state(&unit);
    assert_eq!(
        before["transitions"]["Make"]["enabling_degree"], 1,
        "{before}"
    );
    h.send("fire", json!({"transition": "Hand Over"}));
    let held = h.state(&unit);
    assert_eq!(held["marking"]["places"]["Orders In"]["coming"], 1);
    let make = &held["transitions"]["Make"];
    assert_eq!(make["enabling_degree"], 0, "{make}");
    assert_eq!(
        make["held_back"],
        json!({"limit": "room", "arc": "order", "place": "Orders In"}),
        "{make}"
    );
}

// ----- rule 3: a held net's own stream ------------------------------------------

/// A reader that follows a held net's stream alone, from its `get_state`
/// through the reservation that takes it, the launch and the landing,
/// finds every stamp one more than the last, and the net as the stream
/// tells it equal to a fresh `get_state` after each: who holds it, the
/// room its holder keeps there, what its transition function wrote, and its
/// own transitions held back by that room, told by its `enabled`.
#[test]
fn a_held_net_s_stream_alone_agrees_with_its_state_at_every_moment() {
    let mut h = H::with("field", field);
    let unit = carried(&h.result("get_state", json!({})), "Field");
    let mut mirror = Mirror::read(&h.state(&unit));
    let start = mirror.stamp;

    let reserved = h.send("fire", json!({"transition": "Hand Over"}));
    assert_eq!(
        methods(&reserved),
        [
            "reserved",
            "nested held",
            "enabled",
            "nested enabled",
            "result"
        ]
    );
    mirror.follow(&reserved);
    mirror.agrees(&h.state(&unit));
    assert_eq!(
        held_lines(&reserved, &unit),
        [
            json!({"held_by": [{"firing": 1, "transition": "Hand Over", "reserved": true}],
                "places": [{"place": "Orders In", "coming": 1}],
                "marking_stamp": start + 1, "running": false, "running_stamp": 0})
        ]
    );

    let launched = h.send("launch", json!({"transition": "Hand Over"}));
    assert_eq!(
        methods(&launched),
        ["launched", "nested held", "enabled", "result"]
    );
    mirror.follow(&launched);
    mirror.agrees(&h.state(&unit));
    assert_eq!(
        held_lines(&launched, &unit),
        [
            json!({"held_by": [{"firing": 1, "transition": "Hand Over"}],
                "marking_stamp": start + 2, "running": false, "running_stamp": 0})
        ],
        "the reservation's `reserved` leaves; no room changed"
    );

    let landed = h.let_go(1);
    // Make stays held back: by the order now in the place, which the room
    // its holder kept was for.
    assert_eq!(
        methods(&landed),
        ["nested added", "landed", "nested held", "enabled"]
    );
    mirror.follow(&landed);
    mirror.agrees(&h.state(&unit));
    assert_eq!(
        held_lines(&landed, &unit),
        [
            json!({"held_by": [], "places": [{"place": "Orders In", "coming": 0}],
                "marking_stamp": start + 4, "running": false, "running_stamp": 0})
        ]
    );
}

/// A reservation cancelled lets the net it took go, giving its room back.
#[test]
fn a_cancelled_reservation_lets_its_net_go() {
    let mut h = H::with("field", field);
    let unit = carried(&h.result("get_state", json!({})), "Field");
    let mut mirror = Mirror::read(&h.state(&unit));
    let reserved = h.send("fire", json!({"transition": "Hand Over"}));
    mirror.follow(&reserved);
    let cancelled = h.send("cancel", json!({"transition": "Hand Over"}));
    assert_eq!(
        methods(&cancelled),
        [
            "failed",
            "nested held",
            "enabled",
            "nested enabled",
            "result"
        ]
    );
    mirror.follow(&cancelled);
    mirror.agrees(&h.state(&unit));
    assert_eq!(held_lines(&cancelled, &unit)[0]["held_by"], json!([]));
    assert_eq!(
        held_lines(&cancelled, &unit)[0]["places"],
        json!([{"place": "Orders In", "coming": 0}])
    );
}

/// A firing out of time fails, its function abandoned: the room it reserved
/// in the net it took comes back as it fails, told with the holders as
/// they were, and the function lets the net go as it returns. The
/// transition function's return on its thread changes nothing of the net: a
/// read that comes before the runner is told finds the return and tells it
/// first.
#[test]
fn an_abandoned_function_gives_the_room_back_at_its_failure_and_the_net_at_its_return() {
    let mut h = H::with("slow-field", slow_field);
    let unit = carried(&h.result("get_state", json!({})), "Field");
    let mut mirror = Mirror::read(&h.state(&unit));
    let start = mirror.stamp;
    let failed = h.fire_out_of_time("Hand Over");
    assert_eq!(
        methods(&failed),
        [
            "launched",
            "nested held",
            "enabled",
            "nested enabled",
            "result",
            "failed",
            "nested held",
            "enabled",
            "nested enabled"
        ],
        "{failed:#?}"
    );
    assert_eq!(failed[5]["params"]["abandoned"], true);
    mirror.follow(&failed);
    mirror.agrees(&h.state(&unit));
    assert_eq!(
        held_lines(&failed, &unit),
        [
            json!({"held_by": [{"firing": 1, "transition": "Hand Over"}],
                "places": [{"place": "Orders In", "coming": 1}],
                "marking_stamp": start + 1, "running": false, "running_stamp": 0}),
            json!({"held_by": [{"firing": 1, "transition": "Hand Over"}],
                "places": [{"place": "Orders In", "coming": 0}],
                "marking_stamp": start + 2, "running": false, "running_stamp": 0})
        ]
    );

    // The transition function returns on its thread, and a read comes
    // before the runner is told: the read finds the function returned and
    // tells it first, so what it answers agrees with the stream.
    h.wakes.all_taken();
    h.gate.let_one();
    h.wakes.take(1);
    let returned = h.send("get_state", json!({"nested_id": unit}));
    assert_eq!(
        methods(&returned),
        ["function_returned", "nested held", "enabled", "result"]
    );
    mirror.follow(&returned);
    mirror.agrees(&returned.last().unwrap()["result"]);
    assert!(
        lines(settle(&mut h.owner, &h.wakes, Input::Returned, false)).is_empty(),
        "nothing more to tell"
    );
    assert_eq!(
        held_lines(&returned, &unit),
        [json!({"held_by": [], "marking_stamp": start + 3, "running": false, "running_stamp": 0})],
        "the holder leaves; the room came back at the failure"
    );
}

/// Each `held` line is as of its own moment, though the batch is written
/// once it has ended: two readers launched and landed within one step are
/// told held by the first, by both, by the second, and by none.
#[test]
fn each_held_line_is_as_of_its_moment_within_a_batch() {
    let mut h = H::with("readers", readers);
    h.send("switch_off", json!({"transition": "Scrap"}));
    let shed = carried(&h.result("get_state", json!({})), "Yard");
    let mut mirror = Mirror::read(&h.state(&shed));
    let lines = h.send("step", json!({"wait": true}));
    mirror.follow(&lines);
    mirror.agrees(&h.state(&shed));
    // What the outer lines say holds the shed after each, in order.
    let mut holding: Vec<Value> = Vec::new();
    let mut told = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let firing = json!({"firing": line["params"]["firing"],
                            "transition": line["params"]["transition"]});
        match line["method"].as_str() {
            Some("launched") => holding.push(firing),
            Some("landed") => holding.retain(|each| *each != firing),
            _ => continue,
        }
        assert_eq!(
            lines[at + 1]["params"]["event"]["method"],
            "held",
            "right after its moment's own line"
        );
        told.push(lines[at + 1]["params"]["event"]["params"]["held_by"].clone());
        assert_eq!(told.last().unwrap(), &json!(holding));
    }
    assert_eq!(told.len(), 4, "two launches and two landings: {lines:#?}");
    assert!(
        told.contains(&json!([{"firing": 1, "transition": "Look A"},
                               {"firing": 2, "transition": "Look B"}])),
        "both readers at once: {told:?}"
    );
}

/// A net held and consumed within one batch is told held at its launch,
/// and nothing at the landing that took it away.
#[test]
fn a_net_consumed_within_its_batch_is_told_held_and_nothing_more() {
    let mut h = H::with("readers", readers);
    let shed = carried(&h.result("get_state", json!({})), "Yard");
    let before = h.state(&shed);
    let lines = h.send("fire", json!({"transition": "Scrap", "wait": true}));
    assert_eq!(
        held_lines(&lines, &shed),
        [json!({"held_by": [{"firing": 1, "transition": "Scrap"}],
                "marking_stamp": before["marking_stamp"].as_u64().unwrap() + 1,
                "running": false, "running_stamp": 0})]
    );
    let landed = lines
        .iter()
        .position(|line| line["method"] == "landed")
        .unwrap();
    assert!(
        inside(&lines[landed..], &shed).is_empty(),
        "nothing told of a net gone with its token: {lines:#?}"
    );
}

/// A held net's place counts as coming the room its own reservations keep
/// beside its holder's: the `held` line tells the place's `coming` as its
/// state does.
#[test]
fn a_held_line_tells_coming_with_the_net_s_own_room_beside_its_holder_s() {
    let mut h = H::with("busy-field", busy_field);
    let unit = carried(&h.result("get_state", json!({})), "Field");
    let reserved = h.send("fire", json!({}));
    assert_eq!(
        inside(&reserved, &unit)[0].0,
        "reserved",
        "a deep step reserves Make: {reserved:#?}"
    );
    let mut mirror = Mirror::read(&h.state(&unit));
    assert_eq!(mirror.places["Orders In"].1, 1);
    let lines = h.send("fire", json!({"transition": "Hand Over"}));
    mirror.follow(&lines);
    mirror.agrees(&h.state(&unit));
    assert_eq!(
        held_lines(&lines, &unit)[0]["places"],
        json!([{"place": "Orders In", "coming": 2}])
    );
    let lines = h.send("cancel", json!({"transition": "Hand Over"}));
    mirror.follow(&lines);
    mirror.agrees(&h.state(&unit));
    assert_eq!(
        held_lines(&lines, &unit)[0]["places"],
        json!([{"place": "Orders In", "coming": 1}])
    );
}

// ----- rule 4: only a net a token carries directly is told held ------------------

/// A firing that takes a cart holds the cart, told in the cart's stream and
/// its state; the crate inside the cart and its subnet are held because the
/// cart is, which their states do not tell and no line of theirs says,
/// though a change into one is refused as held, naming the firing.
#[test]
fn a_net_deeper_inside_a_held_net_names_no_holder_and_is_refused_all_the_same() {
    let mut h = H::with("carts", carts);
    let cart = carried(&h.result("get_state", json!({})), "Yard");
    let cart_state = h.state(&cart);
    let crate_net = carried(&cart_state, "Crates");
    let axle = cart_state["marking"]["places"]["Axle"]["subnet"]["nested_id"].clone();
    assert!(axle.is_string(), "{cart_state}");
    let lines = h.send("fire", json!({"transition": "Haul"}));
    assert_eq!(
        held_lines(&lines, &cart),
        [json!({"held_by": [{"firing": 1, "transition": "Haul"}],
                "marking_stamp": cart_state["marking_stamp"].as_u64().unwrap() + 1,
                "running": false, "running_stamp": 0})]
    );
    for deeper in [&crate_net, &axle] {
        assert!(inside(&lines, deeper).is_empty(), "{lines:#?}");
        let state = h.state(deeper);
        assert!(state.get("held_by").is_none(), "{state}");
    }
    assert_eq!(
        h.state(&cart)["held_by"],
        json!([{"firing": 1, "transition": "Haul"}])
    );
    let refused = h.send(
        "inject",
        json!({"place": "Tools", "token": 2, "nested_id": crate_net}),
    );
    assert_eq!(refused.len(), 1, "{refused:#?}");
    assert_eq!(refused[0]["error"]["code"], "held_by_firing");
    let landed = h.let_go(1);
    for deeper in [&crate_net, &axle] {
        assert!(inside(&landed, deeper).is_empty(), "{landed:#?}");
    }
    assert_eq!(held_lines(&landed, &cart)[0]["held_by"], json!([]));
}

// ----- rule 5: a read at a port is a change of it for the net across -------------

/// A read of a token at a port changes who holds it, which the net on the
/// other side sees: a read by the net around raises the subnet's stamp
/// at its launch and at its end, and one by the subnet raises the net
/// around's, each told beside the reader's own. An abandoned function that
/// read there moves the net across as it returns, not as it fails, since
/// it holds the token until then.
#[test]
fn a_read_at_a_port_moves_the_net_across_at_each_change_of_its_holders() {
    let mut h = H::with("harbour", harbour);
    let state = h.result("get_state", json!({}));
    let dock = state["marking"]["places"]["Harbour"]["subnet"]["nested_id"].clone();
    let v = h.state(&dock)["marking_stamp"].as_u64().unwrap();

    // The net around reads, its function abandoned.
    let lines = h.fire_out_of_time("Look");
    let launched = &lines[0]["params"];
    assert_eq!(lines[0]["method"], "launched");
    assert_eq!(launched["subnet_marking_stamps"], json!({"Harbour": v + 1}));
    let failed = lines
        .iter()
        .find(|line| line["method"] == "failed")
        .expect("out of time");
    assert_eq!(failed["params"]["abandoned"], true);
    assert!(
        failed["params"].get("subnet_marking_stamps").is_none(),
        "the function still holds what it read: {failed}"
    );
    let returned = h.let_go(1);
    assert_eq!(returned[0]["method"], "function_returned");
    assert_eq!(
        returned[0]["params"]["subnet_marking_stamps"],
        json!({"Harbour": v + 2})
    );
    assert_eq!(h.state(&dock)["marking_stamp"], v + 2);

    // The subnet reads its own port, chosen by a deep step.
    let outer = h.result("get_state", json!({}))["marking_stamp"]
        .as_u64()
        .unwrap();
    let mut lines = h.send("fire", json!({}));
    lines.extend(h.let_go(1));
    let peek: Vec<(String, Value)> = inside(&lines, &dock)
        .into_iter()
        .filter(|(method, ..)| method != "enabled")
        .map(|(method, params, _)| {
            (
                method,
                json!([params["marking_stamp"], params["outer_marking_stamp"]]),
            )
        })
        .collect();
    assert_eq!(
        peek,
        [
            ("launched".to_owned(), json!([v + 3, outer + 1])),
            ("landed".to_owned(), json!([v + 4, outer + 2]))
        ],
        "{lines:#?}"
    );
    assert_eq!(
        h.result("get_state", json!({}))["marking_stamp"],
        outer + 2,
        "the net around moved with each"
    );
}

/// The method of each line that tells firing 1 of `Sail`, with the stamps that the line gives
/// of `Dock` and of the net around it, `null` for one that it does not name.
fn stamps_of_sail(lines: &[Value], side: Side) -> Vec<Value> {
    let event = |line: &Value| match side {
        Side::Around => line.clone(),
        Side::Inside => line["params"]["event"].clone(),
    };
    let of_sail = |event: &Value| event["params"]["firing"] == 1;
    let told = lines.iter().map(event).filter(of_sail).map(|event| {
        let params = &event["params"];
        let (dock, around) = match side {
            Side::Around => {
                let across = params.get("subnet_marking_stamps");
                let dock = across.map(|stamps| &stamps["Dock"]);
                (dock, params.get("marking_stamp"))
            }
            Side::Inside => (
                params.get("marking_stamp"),
                params.get("outer_marking_stamp"),
            ),
        };
        json!([event["method"], dock, around])
    });
    told.collect()
}

/// Who holds a token at a port changes as a try of a firing that reads the token fails, since
/// the firing is then between tries, and as its next try launches: each line tells the new
/// stamp of the net across the port. A firing that took the token holds nothing at the port,
/// so neither moment changes the port.
#[test]
fn a_try_at_a_port_moves_the_stamp_of_the_net_across_it() {
    // By how much each line has raised the stamps of `Dock` and of the net around it.
    let both = json!([[1, 1], [2, 2], [3, 3], [4, 4]]);
    let nets: [(Side, Factory, Value); 4] = [
        (
            Side::Around,
            |_, _, _| dock_with(Side::Around, false, None),
            both.clone(),
        ),
        (
            Side::Inside,
            |_, _, _| dock_with(Side::Inside, false, None),
            both,
        ),
        (
            Side::Around,
            |_, _, _| dock_with(Side::Around, true, None),
            json!([[1, 1], [null, 2], [null, 3], [null, 4]]),
        ),
        (
            Side::Inside,
            |_, _, _| dock_with(Side::Inside, true, None),
            json!([[1, 1], [2, null], [3, null], [4, null]]),
        ),
    ];
    for (side, factory, raised) in nets {
        let mut h = H::with("harbour", factory);
        let still = json!({"kind": "simulated", "start": "2026-12-31T09:00:00.000Z", "rate": 0});
        h.result("load", json!({"net": "harbour", "clock": still}));
        let state = h.result("get_state", json!({}));
        let around = state["marking_stamp"].as_u64().unwrap();
        let dock_id = &state["marking"]["places"]["Dock"]["subnet"]["nested_id"];
        let dock = h.state(dock_id)["marking_stamp"].as_u64().unwrap();
        let mut told = stamps_of_sail(&h.send("fire", json!({})), side);
        told.extend(stamps_of_sail(&h.send("advance", json!({"by": 60})), side));
        told.extend(stamps_of_sail(&h.send("fire", json!({})), side));
        let methods = ["launched", "try_failed", "try_launched", "landed"];
        let expected: Vec<Value> = methods
            .iter()
            .zip(raised.as_array().unwrap())
            .map(|(method, by)| {
                let stamp = |before: u64, by: &Value| by.as_u64().map(|by| before + by);
                json!([method, stamp(dock, &by[0]), stamp(around, &by[1])])
            })
            .collect();
        assert_eq!(told, expected, "{side:?}");
    }
}

/// `Sail` is cancelled between tries, once the function of its first try has returned, or as
/// that function goes on. Where it read the ship, the token is let go in the first case, and
/// in the second the function holds it alone, so that its `held_by` no longer says that the
/// firing is between tries: `failed` tells the stamp of the net across the port in both. A
/// ship that it took is put back at the port. The return of a function that kept the ship
/// lets go of it there.
#[test]
fn a_firing_that_fails_between_tries_moves_the_stamp_across_the_port_where_it_read() {
    let still = json!({"kind": "simulated", "start": "2026-12-31T09:00:00.000Z", "rate": 0});
    let mut wrong = Vec::new();
    // By how much each line has raised the stamps of `Dock` and of the net around it.
    let stories: [(Side, bool, bool, Factory, Value); 8] = [
        (
            Side::Around,
            false,
            false,
            |_, _, _| dock_with(Side::Around, false, None),
            json!([[1, 1], [2, 2], [3, 3]]),
        ),
        (
            Side::Inside,
            false,
            false,
            |_, _, _| dock_with(Side::Inside, false, None),
            json!([[1, 1], [2, 2], [3, 3]]),
        ),
        (
            Side::Around,
            true,
            false,
            |_, _, _| dock_with(Side::Around, true, None),
            json!([[1, 1], [null, 2], [2, 3]]),
        ),
        (
            Side::Inside,
            true,
            false,
            |_, _, _| dock_with(Side::Inside, true, None),
            json!([[1, 1], [2, null], [3, 2]]),
        ),
        (
            Side::Around,
            false,
            true,
            |_, gate, hand| dock_with(Side::Around, false, Some((gate, hand))),
            json!([[1, 1], [2, 2], [3, 3], [4, 4]]),
        ),
        (
            Side::Inside,
            false,
            true,
            |_, gate, hand| dock_with(Side::Inside, false, Some((gate, hand))),
            json!([[1, 1], [2, 2], [3, 3], [4, 4]]),
        ),
        (
            Side::Around,
            true,
            true,
            |_, gate, hand| dock_with(Side::Around, true, Some((gate, hand))),
            json!([[1, 1], [null, 2], [2, 3], [3, 4]]),
        ),
        (
            Side::Inside,
            true,
            true,
            |_, gate, hand| dock_with(Side::Inside, true, Some((gate, hand))),
            json!([[1, 1], [2, null], [3, 2], [4, 3]]),
        ),
    ];
    for (side, takes, goes_on, factory, raised) in stories {
        let mut h = H::with("harbour", factory);
        h.result("load", json!({"net": "harbour", "clock": still}));
        let state = h.result("get_state", json!({}));
        let around = state["marking_stamp"].as_u64().unwrap();
        let dock_id = state["marking"]["places"]["Dock"]["subnet"]["nested_id"].clone();
        let dock = h.state(&dock_id)["marking_stamp"].as_u64().unwrap();
        let mut lines = h.send("fire", json!({}));
        if goes_on {
            h.gate.arrivals(1);
            h.hand.move_on(LIMIT);
            lines.extend(h.tick());
        }
        let mut cancel = json!({"firing": 1});
        if side == Side::Inside {
            cancel["nested_id"] = dock_id.clone();
        }
        lines.extend(h.send("cancel", cancel));
        let mut methods = vec!["launched", "try_failed", "failed"];
        if goes_on {
            lines.extend(h.let_go(1));
            methods.push("function_returned");
        }
        let expected: Vec<Value> = methods
            .iter()
            .zip(raised.as_array().unwrap())
            .map(|(method, by)| {
                let stamp = |before: u64, by: &Value| by.as_u64().map(|by| before + by);
                json!([method, stamp(dock, &by[0]), stamp(around, &by[1])])
            })
            .collect();
        let told = stamps_of_sail(&lines, side);
        let now = (
            h.state(&dock_id)["marking_stamp"].clone(),
            h.result("get_state", json!({}))["marking_stamp"].clone(),
        );
        let last = raised.as_array().unwrap().last().unwrap();
        let ends = (
            json!(dock + last[0].as_u64().unwrap()),
            json!(around + last[1].as_u64().unwrap()),
        );
        if (&told, &now) != (&expected, &ends) {
            wrong.push(format!(
                "{side:?}, taken: {takes}, its function goes on: {goes_on}: \
                 {told:?} {now:?} and not {expected:?} {ends:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// ----- rule 6: the `enabled` of every net whose entries changed -------------------

/// A firing in a net two levels down changes the entries of the net around
/// it, whose own transition consumes the token that carries it: busy while
/// the firing is in flight, free once it lands. That net is told so, before
/// the net inside it, though nothing happened in it.
#[test]
fn the_net_around_a_net_that_fired_is_told_its_entries_changed() {
    let mut h = H::with("chain", chain);
    let middle = carried(&h.result("get_state", json!({})), "Yard");
    let inner = carried(&h.state(&middle), "Lot");
    assert_eq!(
        entry(&h.state(&middle)["transitions"]["Use"]),
        json!({"enabling_degree": 1, "waiting_for_free_token": false, "firable": true,
               "waiting_for_thread": false})
    );
    // The deep step fires `Work` inside.
    let mut lines = h.send("fire", json!({}));
    lines.extend(h.let_go(1));
    let told: Vec<(Value, Value)> = lines
        .iter()
        .filter(|line| line["method"] == "nested")
        .map(|line| {
            (
                line["params"]["nested_id"].clone(),
                line["params"]["event"]["method"].clone(),
            )
        })
        .collect();
    let at = |id: &Value, method: &str| {
        told.iter()
            .enumerate()
            .filter(|(_, (each, told))| each == id && told == method)
            .map(|(at, _)| at)
            .collect::<Vec<_>>()
    };
    let (launched, landed) = (at(&inner, "launched"), at(&inner, "landed"));
    let (around, within) = (at(&middle, "enabled"), at(&inner, "enabled"));
    assert_eq!((launched.len(), landed.len()), (1, 1), "{lines:#?}");
    assert_eq!(
        around.len(),
        2,
        "after the launch and after the landing: {lines:#?}"
    );
    assert!(launched[0] < around[0] && around[0] < landed[0] && landed[0] < around[1]);
    assert!(
        around[0] < within[0],
        "a net's before those of the nets inside it"
    );
    let uses: Vec<Value> = inside(&lines, &middle)
        .into_iter()
        .map(|(_, params, _)| params["transitions"]["Use"].clone())
        .collect();
    assert_eq!(
        uses,
        [
            json!({"enabling_degree": 0, "waiting_for_free_token": true, "firable": true,
                   "waiting_for_thread": false}),
            json!({"enabling_degree": 1, "waiting_for_free_token": false, "firable": true,
                   "waiting_for_thread": false})
        ]
    );
    assert!(
        inside(&lines, &middle)
            .iter()
            .all(|(_, params, _)| params["marking_stamp"] == 0),
        "an enabled moves no stamp"
    );
}

/// A token a firing took at a port and put back as it failed, its function
/// abandoned, is held by that function until it returns: the subnet moves
/// as the token is taken, as it is put back, and as the function lets it
/// go, each told beside the outer line.
#[test]
fn a_token_taken_at_a_port_and_kept_by_an_abandoned_function_moves_the_net_across_as_it_returns() {
    let mut h = H::with("harbour", harbour);
    let state = h.result("get_state", json!({}));
    let dock = state["marking"]["places"]["Harbour"]["subnet"]["nested_id"].clone();
    let v = h.state(&dock)["marking_stamp"].as_u64().unwrap();
    let lines = h.fire_out_of_time("Haul");
    let across = |method: &str, lines: &[Value]| {
        lines
            .iter()
            .find(|line| line["method"] == method)
            .unwrap_or_else(|| panic!("a {method}: {lines:#?}"))["params"]["subnet_marking_stamps"]
            .clone()
    };
    assert_eq!(across("launched", &lines), json!({"Harbour": v + 1}));
    assert_eq!(
        across("failed", &lines),
        json!({"Harbour": v + 2}),
        "put back"
    );
    let returned = h.let_go(1);
    assert_eq!(
        across("function_returned", &returned),
        json!({"Harbour": v + 3}),
        "let go"
    );
    assert_eq!(h.state(&dock)["marking_stamp"], v + 3);
}

/// Where the bus is that a transition of [`depots`] takes or reads: in `Depot`, or at the port
/// `Bay` of `Garage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bus {
    InDepot,
    InBay,
}

/// A bus, a net, is in the nested place `Depot`, and one in `Bay`, a port, of each of the
/// subnets `Garage` and `Shed`. A net gives its tokens ids from 0 in the order they are seeded,
/// so that `before_depot` and `before_bay`, the tickets seeded before each bus, are the ids of
/// the buses in their own nets.
///
/// Each of these is inline and acts on the bus in `Depot`, or, by a name that ends in `Bay`, on
/// the one in `Garage`: `Look` reads it, `Scrap` takes it for good, `Break` takes it and fails,
/// `Drive` passes it on within its net, and `Cross` passes it on into the other net. `Drive`
/// first puts a slip into the net that the bus is not in.
fn depots(before_depot: u32, before_bay: u32) -> Net {
    fn bus() -> Net {
        let mut b = NetBuilder::new();
        b.place::<u32>("Seats");
        b.build().expect("a bus")
    }
    let garage = || {
        let mut b = NetBuilder::new();
        let tickets = b.place::<u32>("Tickets");
        b.seed(tickets, 0..before_bay);
        let bay = b.place_nested::<Net>("Bay");
        b.seed(bay, [bus()]);
        b.port(bay);
        let ramp = b.place_nested::<Net>("Ramp");
        b.port(ramp);
        let slips = b.place::<u32>("Slips");
        b.port(slips);
        b.build().expect("a garage")
    };
    let mut b = NetBuilder::new();
    b.exposed();
    let tickets = b.place::<u32>("Tickets");
    b.seed(tickets, 0..before_depot);
    let depot = b.place_nested::<Net>("Depot");
    b.seed(depot, [bus()]);
    let road = b.place_nested::<Net>("Road");
    let slips = b.place::<u32>("Slips");
    let [garage, _] = ["Garage", "Shed"].map(|name| b.subnet_place(name, garage()));
    let bay = b.port_of::<Net>(garage, "Bay");
    let ramp = b.port_of::<Net>(garage, "Ramp");
    let garage_slips = b.port_of::<u32>(garage, "Slips");
    for (end, from, within, across, slips) in [
        ("", depot, road, bay, garage_slips),
        (" Bay", bay, ramp, depot, slips),
    ] {
        let named = |name: &str| format!("{name}{end}");
        let takes = || (TakeArc::new(from).named("bus"),);
        let reads = (ReadArc::new(from).named("bus"),);
        b.transition(named("Look"), reads, (), |_: &Net| ())
            .inline();
        b.transition(named("Scrap"), takes(), (), |_: Lent<Net>| ())
            .inline();
        b.transition(named("Break"), takes(), (), |_: Lent<Net>| {
            Err::<(), _>(std::io::Error::other("a flat tyre"))
        })
        .inline();
        let puts = (slips.named("slip"), within.named("bus").passing_on("bus"));
        b.transition(named("Drive"), takes(), puts, |bus: Lent<Net>| {
            (0, bus.pass_on())
        })
        .inline();
        let puts = (across.named("bus").passing_on("bus"),);
        b.transition(named("Cross"), takes(), puts, |bus: Lent<Net>| {
            (bus.pass_on(),)
        })
        .inline();
    }
    b.build().expect("the depots")
}

/// A subnet counts the ids of its tokens apart from the net around it, so that a token of each
/// may have the same id. The `held` lines of a firing name the net that its own token carries,
/// at the place where that token is, whatever the ids of the tokens in the other nets are.
#[test]
fn a_held_line_never_names_the_net_of_another_token_with_the_same_id() {
    let place = |bus: Bus, outer: &str, inner: &str, id: u32| match bus {
        Bus::InDepot => format!("{outer} {id}"),
        Bus::InBay => format!("Garage/{inner} {id}"),
    };
    let mut wrong = Vec::new();
    for (before_depot, before_bay) in [(0, 0), (1, 1), (0, 1), (1, 0)] {
        for bus in [Bus::InDepot, Bus::InBay] {
            let (id, other, before_other, end) = match bus {
                Bus::InDepot => (before_depot, Bus::InBay, before_bay, ""),
                Bus::InBay => (before_bay, Bus::InDepot, before_depot, " Bay"),
            };
            let was = &place(bus, "Depot", "Bay", id);
            let driven = &place(bus, "Road", "Ramp", id);
            let crossed = &place(other, "Depot", "Bay", before_other + 1);
            // The firings of each story, made in one change so that its lines are written once
            // the last has ended, and where each `held` line has the bus, and held by which.
            for (story, expected) in [
                (&["Look"][..], &[(was, &[1][..]), (was, &[])][..]),
                (&["Break"], &[(was, &[1]), (was, &[])]),
                (&["Drive"], &[(was, &[1]), (driven, &[])]),
                (&["Cross"], &[(was, &[1]), (crossed, &[])]),
                (&["Scrap"], &[(was, &[1])]),
                (&["Look", "Scrap"], &[(was, &[1]), (was, &[]), (was, &[2])]),
                (&["Break", "Scrap"], &[(was, &[1]), (was, &[]), (was, &[2])]),
            ] {
                let story: Vec<String> = story.iter().map(|name| format!("{name}{end}")).collect();
                for within in ["", "Town/"] {
                    let expected: Vec<String> = expected
                        .iter()
                        .map(|(at, holders)| format!("the bus at {within}{at}: {holders:?}"))
                        .collect();
                    let depots = depots(before_depot, before_bay);
                    let told = told_in_one_change(depots, !within.is_empty(), &story, bus);
                    if told != expected {
                        wrong.push(format!(
                            "{story:?} in {within:?}, ids {before_depot} and {before_bay}: \
                             told {told:?} and not {expected:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What the `held` lines say ([`held_buses`]) as a program fires each of `story` in `depots` in
/// one change, `depots` the net that is served or, `in_town`, a subnet of that net.
fn told_in_one_change(depots: Net, in_town: bool, story: &[String], bus: Bus) -> Vec<String> {
    let mut b = NetBuilder::new();
    b.exposed();
    let (net, address, town) = if in_town {
        let town = b.subnet_place("Town", depots);
        let net = b.build().expect("a town");
        (net, json!({"path": [{"place": "Town"}]}), Some(town.id()))
    } else {
        (depots, json!({}), None)
    };
    let mut host = Host::new("depots", net);
    let ask = json!({"id": "1", "method": "get_state", "params": address});
    let state = parsed(host.request(&ask.to_string()))[0]["result"].clone();
    let fires = |net: &mut Net| {
        for name in story {
            let transition = net.transition_named(name).expect("a transition");
            net.fire(transition).expect("a firing");
        }
    };
    let ((), lines) = host.change(|net| match town {
        Some(town) => net.subnet_scope(town, fires).expect("the town"),
        None => fires(net),
    });
    let places = &state["marking"]["places"];
    let place = match bus {
        Bus::InDepot => &places["Depot"],
        Bus::InBay => &places["Garage"]["ports"]["Bay"],
    };
    let of = place["tokens"][0]["nets"][0]["nested_id"].as_str();
    held_buses(&parsed(lines), of.expect("a bus is there"))
}

/// A bus that is put in and driven on within one change is told held where it was taken from,
/// though it is elsewhere by the time that the lines are written.
#[test]
fn a_net_put_in_and_passed_on_in_one_change_is_told_held_where_it_was_taken_from() {
    for (bus, was, rests) in [
        (Bus::InDepot, "Depot 1", "Road 1"),
        (Bus::InBay, "Garage/Bay 1", "Garage/Ramp 1"),
    ] {
        let mut host = Host::new("depots", depots(0, 0));
        let (of, lines) = host.change(|net| {
            let place = |net: &Net, outer: &str, inner: &str| match bus {
                Bus::InDepot => net.place_ref::<Net>(outer),
                Bus::InBay => net.port_ref::<Net>(net.place_named("Garage").unwrap(), inner),
            };
            let from = place(net, "Depot", "Bay").expect("a place");
            let to = place(net, "Road", "Ramp").expect("a place");
            let end = if bus == Bus::InBay { " Bay" } else { "" };
            let fire = |net: &mut Net, name: &str| {
                let transition = net.transition_named(&format!("{name}{end}"));
                net.fire(transition.expect("a transition"))
                    .expect("a firing");
            };
            fire(net, "Scrap");
            let token = net.put(from, NetBuilder::new().build().expect("a bus"));
            fire(net, "Drive");
            let nets = net.nested(to.id(), token).expect("the bus was driven");
            nets[0].1.id().to_string()
        });
        let told = held_buses(&parsed(lines), &of);
        let of_the_bus: Vec<&String> = told
            .iter()
            .filter(|line| line.starts_with("the bus"))
            .collect();
        assert_eq!(
            of_the_bus,
            [
                &format!("the bus at {was}: [2]"),
                &format!("the bus at {rests}: []")
            ]
        );
    }
}

/// A program's `Coast`, which holds a harbour. There `Sail` reads the ship in `Ships` and, with
/// `whole`, the whole subnet `Dock`. It has two tries, a minute apart, and its function waits at
/// the gate. `Scrap` takes the harbour for good.
struct Coast {
    host: Host,
    gate: Gate,
    hand: ManualTime,
    returned: Receiver<()>,
}

impl Coast {
    fn new(whole: bool) -> Coast {
        let (gate, hand) = (Gate::new(), ManualTime::new(UNIX_EPOCH));
        let mut b = NetBuilder::new();
        b.exposed();
        let ships = b.place_nested::<Net>("Ships");
        b.seed(ships, [shed()]);
        let dock = b.subnet_place("Dock", shed());
        let held = gate.clone();
        let ship = ReadArc::new(ships).named("ship");
        let mut sail = if whole {
            let dock = ReadArc::new(dock).named("dock");
            b.transition("Sail", (ship, dock), (), move |_: &Net, _: &Net| {
                held.pass()
            })
        } else {
            b.transition("Sail", (ship,), (), move |_: &Net| held.pass())
        };
        sail.real_time_limit(LIMIT)
            .tries(2)
            .wait_between_tries(Timing::after(Duration::from_secs(60)));
        let harbour = b.build().expect("a harbour");
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let coast = b.place_nested::<Net>("Coast");
        b.seed(coast, [harbour]);
        let takes = (TakeArc::new(coast).named("harbour"),);
        b.transition("Scrap", takes, (), |_: Lent<Net>| ()).inline();
        let mut net = b.build().expect("a coast");
        let (tell, returned) = channel();
        net.wake_on_return(move || {
            let _ = tell.send(());
        });
        Coast {
            host: Host::new("coast", net),
            gate,
            hand,
            returned,
        }
    }

    /// What the `held` lines say of a change in which `Sail` is launched, each of its tries runs
    /// out of its limit and its function then returns, and last `Scrap` takes the harbour.
    fn told_in_one_change(self) -> Vec<String> {
        let Coast {
            mut host,
            gate,
            hand,
            returned,
        } = self;
        let place = |net: &Net, name: &str| net.place_named(name).expect("a place");
        let (coast, token, ship) = {
            let net = host.net();
            let coast = place(net, "Coast");
            let (token, _) = net.tokens(coast).next().expect("a harbour");
            let harbour = net.nested(coast, token).expect("a net")[0].1;
            let ships = place(harbour, "Ships");
            let (ship, _) = harbour.tokens(ships).next().expect("a ship");
            let ship = harbour.nested(ships, ship).expect("a net")[0].1.id();
            (coast, token, ship.to_string())
        };
        let ((), lines) = host.change(|net| {
            net.nested_scope(coast, token, |nets| {
                let sail = nets[0].1.transition_named("Sail").expect("Sail");
                nets[0].1.fire(sail).expect("launched");
            })
            .expect("nothing holds the harbour");
            for call in [1, 2] {
                gate.arrivals(call);
                hand.move_on(LIMIT);
                net.catch_up_deep().expect("the try runs out of time");
                gate.let_one();
                returned.recv_timeout(PATIENCE).expect("its function");
                net.catch_up_deep().expect("its function has returned");
                hand.move_on(Duration::from_secs(60));
                net.catch_up_deep().expect("the next try");
            }
            let scrap = net.transition_named("Scrap").expect("Scrap");
            net.fire(scrap).expect("launched");
        });
        held_buses(&parsed(lines), &ship)
    }
}

/// The lines are written once no net is there any more, and they tell what each function kept,
/// and when it let go.
#[test]
fn what_an_abandoned_function_kept_is_told_though_its_net_is_gone_by_then() {
    assert_eq!(
        Coast::new(true).told_in_one_change(),
        [
            // The launch, and the first try's end and its function's return.
            "the bus at Coast 0/Ships 0: [1]",
            "the bus at Coast 0/Ships 0: [1]",
            "another at Coast 0/Dock: [1]",
            "another at Coast 0/Dock: []",
            // The launch of the second try, its end and its function's return.
            "the bus at Coast 0/Ships 0: [1]",
            "another at Coast 0/Dock: [1]",
            "the bus at Coast 0/Ships 0: []",
            "another at Coast 0/Dock: []",
            // `Scrap`.
            "another at Coast 0: [1]",
        ]
    );
}

/// The return of the first try's function lets go of nothing, since the firing is between tries.
/// The return of the second's lets go of the ship, and is told after the launch of that try.
#[test]
fn each_return_of_a_function_in_one_change_tells_what_it_let_go_of() {
    assert_eq!(
        Coast::new(false).told_in_one_change(),
        [
            "the bus at Coast 0/Ships 0: [1]",
            "the bus at Coast 0/Ships 0: [1]",
            "the bus at Coast 0/Ships 0: [1]",
            "the bus at Coast 0/Ships 0: []",
            "another at Coast 0: [1]",
        ]
    );
}

fn parsed(lines: Vec<String>) -> Vec<Value> {
    lines
        .iter()
        .map(|line| serde_json::from_str(line).expect("JSON"))
        .collect()
}

/// What each `held` line among `lines` says: whether it is about the bus whose nested id is
/// `of`, the path of the net it is about, and the firings that hold that net.
fn held_buses(lines: &[Value], of: &str) -> Vec<String> {
    let held = lines
        .iter()
        .map(|line| &line["params"])
        .filter(|params| params["event"]["method"] == "held");
    held.map(|params| {
        let which = if params["nested_id"] == of {
            "the bus"
        } else {
            "another"
        };
        let steps = params["path"].as_array().expect("a path").iter();
        let steps: Vec<String> = steps
            .map(
                |step| match (step["place"].as_str(), step["token"].as_str()) {
                    (Some(place), Some(token)) => format!("{place} {token}"),
                    (place, _) => place.expect("a place").to_owned(),
                },
            )
            .collect();
        let holders = params["event"]["params"]["held_by"].as_array();
        let holders: Vec<u64> = holders
            .expect("holders")
            .iter()
            .map(|by| by["firing"].as_u64().expect("a firing"))
            .collect();
        format!("{which} at {}: {holders:?}", steps.join("/"))
    })
    .collect()
}
