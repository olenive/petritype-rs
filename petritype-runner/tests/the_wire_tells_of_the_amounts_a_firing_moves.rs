//! The lines and the log of a net with quantitative places (PROTOCOL.md §6.3, §7.1,
//! §8, §12.7): what a firing moves and reads there, each amount with what its place
//! holds once the line's change is done, so that a reader adds and subtracts nothing;
//! and an amount added or removed from outside a firing.

use std::sync::{Mutex, mpsc};

use petritype::control::Control;
use petritype::{
    AmountArc, BindingFunction, Command, Lent, Net, NetBuilder, PlaceRef, QuantityRef, TakeArc,
};
use petritype_runner::protocol::Notification;
use serde_json::{Value, json};

use crate::served::{Served, result, told, waits};

/// `lines`, each notification of which a reader takes back as it was sent.
fn read(lines: Vec<Value>) -> Vec<Value> {
    for line in lines.iter().filter(|line| line.get("method").is_some()) {
        let back: Notification = serde_json::from_value(line.clone()).expect("a line");
        assert_eq!(&serde_json::to_value(&back).expect("JSON"), line);
        assert_eq!(line["method"], back.method());
    }
    lines
}

/// `Pump` takes 1 of `Water`, reads 0.5 there and puts 2 into `Tank`; what it does
/// besides, and whether it waits for its launch.
fn pump(function: fn(), waits_for_launch: bool) -> impl Fn() -> Net + Send + Sync + 'static {
    move || {
        let mut b = NetBuilder::new();
        let (water, tank) = water_and_tank(&mut b);
        let mut pump = b.transition("Pump", (), (), function);
        pump.inline()
            .amount_arc(water.take(1.0).named("water"))
            .amount_arc(water.read(0.5).named("gauge"))
            .amount_arc(tank.put(2.0).named("tank"));
        if waits_for_launch {
            pump.waits_for_launch();
        }
        b.build().unwrap()
    }
}

fn water_and_tank(b: &mut NetBuilder) -> (QuantityRef<f64>, QuantityRef<f64>) {
    let water = b.quantitative_place::<f64>("Water");
    b.seed_amount(water, 3.0);
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 1.5);
    b.capacity(tank, 4.0);
    (water, tank)
}

/// The amounts of `Pump` with what `Water` and `Tank` then hold.
fn amounts(water: Value, tank: Value) -> Value {
    json!([
        {"arc": "water", "place": "Water", "does": "take", "amount": 1.0, "level": water},
        {"arc": "gauge", "place": "Water", "does": "read", "amount": 0.5, "level": water},
        {"arc": "tank", "place": "Tank", "does": "put", "amount": 2.0, "level": tank},
    ])
}

fn under_way() -> Value {
    amounts(
        json!({"amount": 2.0, "out": 1.0, "reading": 0.5}),
        json!({"amount": 1.5, "out": 0.0, "coming": 2.0}),
    )
}

fn landed() -> Value {
    amounts(
        json!({"amount": 2.0, "out": 0.0}),
        json!({"amount": 3.5, "out": 0.0, "coming": 0.0}),
    )
}

fn failed() -> Value {
    amounts(
        json!({"amount": 3.0, "out": 0.0}),
        json!({"amount": 1.5, "out": 0.0, "coming": 0.0}),
    )
}

// ----- a firing -------------------------------------------------------------------------

#[test]
fn a_firing_tells_each_amount_with_the_level_as_it_launches() {
    let lines = read(Served::new(pump(|| (), false)).fire("Pump"));
    let launched = told(&lines, "launched")[0];
    assert_eq!(launched["amounts"], under_way());
    assert_eq!(launched["tokens"], json!([]));
}

#[test]
fn a_firing_tells_each_amount_with_the_level_as_it_lands() {
    let lines = read(Served::new(pump(|| (), false)).fire("Pump"));
    let landing = told(&lines, "landed")[0];
    assert_eq!(landing["amounts"], landed());
    assert_eq!(landing["produced"], json!([]));
}

#[test]
fn a_firing_reserved_tells_its_amounts_once() {
    let mut net = Served::new(pump(|| (), true));
    let reserving = read(net.fire("Pump"));
    assert_eq!(told(&reserving, "reserved")[0]["amounts"], under_way());
    let launching = read(net.ask("launch", json!({"transition": "Pump"})));
    let launched = told(&launching, "launched")[0];
    assert_eq!(
        (launched.get("amounts"), launched.get("tokens")),
        (None, None)
    );
    assert_eq!(told(&launching, "landed")[0]["amounts"], landed());
}

#[test]
fn a_firing_cancelled_gives_its_amounts_back() {
    let mut net = Served::new(pump(|| (), true));
    net.fire("Pump");
    let cancelling = read(net.ask("cancel", json!({"transition": "Pump"})));
    let cancelled = told(&cancelling, "failed")[0];
    assert_eq!(
        (&cancelled["kind"], &cancelled["amounts"]),
        (&json!("cancelled"), &failed())
    );
}

#[test]
fn a_firing_that_fails_tells_what_came_back() {
    let lines = read(Served::new(pump(|| panic!("a leak"), false)).fire("Pump"));
    let failing = told(&lines, "failed")[0];
    assert_eq!(
        (&failing["amounts"], &failing["put_back"]),
        (&failed(), &json!([]))
    );
}

/// `Dissolve` puts the 0.5 its function gives into `Water`, of at most 2 or any.
fn dissolving(any: bool) -> impl Fn() -> Net + Send + Sync + 'static {
    move || {
        let mut b = NetBuilder::new();
        let water = b.quantitative_place::<f64>("Water");
        let gas = water.put_by_function();
        if any {
            let gas = gas.at_most_any().named("gas");
            b.transition("Dissolve", (), (gas,), || (0.5,)).inline();
        } else {
            b.capacity(water, 3.0);
            let gas = gas.at_most(2.0).named("gas");
            b.transition("Dissolve", (), (gas,), || (0.5,)).inline();
        }
        b.build().unwrap()
    }
}

#[test]
fn an_amount_left_to_the_function_is_its_most_until_it_lands() {
    let lines = read(Served::new(dissolving(false)).fire("Dissolve"));
    assert_eq!(
        told(&lines, "launched")[0]["amounts"],
        json!([{"arc": "gas", "place": "Water", "does": "put", "amount": 2.0,
                "level": {"amount": 0.0, "out": 0.0, "coming": 2.0}}])
    );
    assert_eq!(
        told(&lines, "landed")[0]["amounts"],
        json!([{"arc": "gas", "place": "Water", "does": "put", "amount": 0.5,
                "level": {"amount": 0.5, "out": 0.0, "coming": 0.0}}])
    );
}

#[test]
fn one_of_any_amount_is_told_as_it_lands_alone() {
    let lines = read(Served::new(dissolving(true)).fire("Dissolve"));
    assert_eq!(told(&lines, "launched")[0].get("amounts"), None);
    assert_eq!(
        told(&lines, "landed")[0]["amounts"],
        json!([{"arc": "gas", "place": "Water", "does": "put", "amount": 0.5,
                "level": {"amount": 0.5, "out": 0.0}}])
    );
}

#[test]
fn the_answer_to_a_fire_tells_the_amounts_of_a_firing_that_landed() {
    let lines = Served::new(pump(|| (), false)).fire("Pump");
    let firing = &result(&lines)["firings"][0];
    assert_eq!(
        (&firing["status"], &firing["amounts"]),
        (&json!("landed"), &landed())
    );
    let lines = Served::new(pump(|| panic!("a leak"), false)).fire("Pump");
    let firing = &result(&lines)["firings"][0];
    assert_eq!(
        (&firing["status"], firing.get("amounts")),
        (&json!("failed"), None)
    );
}

/// The amounts of a line, as a log entry has them.
fn without_levels(mut amounts: Value) -> Value {
    for each in amounts.as_array_mut().unwrap() {
        each.as_object_mut().unwrap().remove("level");
    }
    amounts
}

#[test]
fn a_log_entry_lists_the_amounts_and_no_level() {
    let nets: [(fn(), &str); 2] = [(|| (), "landed"), (|| panic!("a leak"), "failed")];
    for (function, outcome) in nets {
        let mut net = Served::new(pump(function, false));
        net.fire("Pump");
        let log = net.ask("get_log", json!({}));
        let entry = &result(&log)["entries"][0];
        assert_eq!(entry["outcome"], outcome);
        assert_eq!(entry["amounts"], without_levels(under_way()));
        let back: petritype_runner::protocol::LogEntry =
            serde_json::from_value(entry.clone()).unwrap();
        assert_eq!(&serde_json::to_value(back).unwrap(), entry);
    }
}

/// Nothing runs, so nothing takes time (§7.1).
#[test]
fn a_firing_with_no_transition_function_takes_no_time() {
    let mut net = Served::new(|| {
        let mut b = NetBuilder::new();
        let (water, tank) = water_and_tank(&mut b);
        b.transition_no_function("Pump")
            .amount_arc(water.take(1.0).named("water"))
            .amount_arc(tank.put(2.0).named("tank"));
        b.build().unwrap()
    });
    let lines = read(net.fire("Pump"));
    assert_eq!(told(&lines, "landed")[0]["duration_ms"], json!(0.0));
    let log = net.ask("get_log", json!({}));
    assert_eq!(result(&log)["entries"][0]["duration_ms"], json!(0.0));
}

#[test]
fn nor_does_one_of_a_net_inside() {
    let mut net = Served::new(|| {
        let mut b = NetBuilder::new();
        let (water, tank) = water_and_tank(&mut b);
        b.transition_no_function("Pump")
            .amount_arc(water.take(1.0).named("water"))
            .amount_arc(tank.put(2.0).named("tank"));
        let inside = b.build().unwrap();
        let mut b = NetBuilder::new();
        b.subnet_place("Works", inside);
        b.build().unwrap()
    });
    let lines = read(net.ask("fire", json!({})));
    let landing = told(&lines, "nested")
        .into_iter()
        .find(|line| line["event"]["method"] == "landed");
    let landing = &landing.expect("it landed")["event"]["params"];
    assert_eq!(landing["duration_ms"], json!(0.0));
    let log = net.ask("get_log", json!({}));
    assert_eq!(result(&log)["entries"][0]["duration_ms"], json!(0.0));
}

/// A net a host program drives while no viewer listens keeps the same log, and raises
/// the stamps the lines would have.
#[test]
fn a_hosted_net_logs_and_counts_them_with_no_one_listening() {
    let mut b = NetBuilder::new();
    let (water, tank) = water_and_tank(&mut b);
    let pump = b
        .transition_no_function("Pump")
        .amount_arc(water.take(1.0).named("water"))
        .amount_arc(tank.put(2.0).named("tank"))
        .id();
    b.exposed();
    let mut host = petritype_runner::Host::new("pump", b.build().unwrap());
    host.set_listening(false);
    host.change(|net| {
        net.fire(pump).expect("it launches");
        net.add_amount(water, 0.5).expect("there is room");
    });
    let mut ask = |method: &str| {
        let asked = json!({"id": "1", "method": method, "params": {}}).to_string();
        petritype::json_from_text(&host.request(&asked)[0]).expect("JSON")["result"].clone()
    };
    let entry = &ask("get_log")["entries"][0];
    assert_eq!(entry["duration_ms"], json!(0.0));
    assert_eq!(
        entry["amounts"],
        json!([{"arc": "water", "place": "Water", "does": "take", "amount": 1.0},
               {"arc": "tank", "place": "Tank", "does": "put", "amount": 2.0}])
    );
    assert_eq!(ask("get_state")["marking_stamp"], 3);
}

#[test]
fn a_net_of_tokens_says_nothing_of_amounts() {
    let mut net = Served::new(|| {
        let mut b = NetBuilder::new();
        let orders: PlaceRef<String> = b.place("Orders");
        b.seed(orders, ["tea".to_owned()]);
        let order = TakeArc::new(orders).named("order");
        b.transition("Serve", (order,), (), |_: Lent<String>| ())
            .inline();
        b.build().unwrap()
    });
    let mut lines = net.fire("Serve");
    lines.extend(net.ask("get_log", json!({})));
    assert!(!json!(lines).to_string().contains("amount"), "{lines:?}");
}

// ----- from outside ---------------------------------------------------------------------

/// A tank its controls fill, drain and set, and from which `Sip` waits to take.
fn tank() -> Net {
    let mut b = NetBuilder::new();
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 1.5);
    b.capacity(tank, 4.0);
    b.place::<String>("Orders");
    waits(&mut b, "Sip").amount_arc(tank.take(0.25).named("tank"));
    b.control(Control::button("fill", "Fill", move |_, _| {
        Ok(Some(Command::add_amount(tank, 0.5)))
    }));
    b.control(Control::button("drain", "Drain", move |_, _| {
        Ok(Some(Command::remove_amount(tank, 1.0)))
    }));
    b.control(Control::button("set", "Set", move |_, _| {
        Ok(Some(Command::set_amount(tank, 0.0)))
    }));
    b.build().unwrap()
}

fn press(control: &str) -> (&'static str, Value) {
    ("press", json!({"control": control}))
}

#[test]
fn an_amount_added_or_removed_is_told_with_the_level_after_it() {
    let mut net = Served::new(tank);
    let adding = read(net.ask("press", json!({"control": "fill"})));
    assert_eq!(
        told(&adding, "amount_added"),
        [&json!({
            "place": "Tank", "amount": 0.5, "level": {"amount": 2.0, "out": 0.0, "coming": 0.0},
            "marking_stamp": 1, "running": false, "running_stamp": 0,
        })]
    );
    let removing = read(net.ask("press", json!({"control": "drain"})));
    assert_eq!(
        told(&removing, "amount_removed"),
        [&json!({
            "place": "Tank", "amount": 1.0, "level": {"amount": 1.0, "out": 0.0, "coming": 0.0},
            "marking_stamp": 2, "running": false, "running_stamp": 0,
        })]
    );
    assert_eq!(net.state()["marking_stamp"], 2);
}

#[test]
fn a_set_is_told_as_what_was_present_removed_and_the_number_added() {
    let mut net = Served::new(tank);
    net.fire("Sip");
    let lines = read(net.ask("press", json!({"control": "set"})));
    let writes = lines.iter().filter_map(|line| {
        let method = line.get("method")?.as_str()?;
        let of = &line["params"];
        (method.starts_with("amount")).then(|| (method, of["amount"].clone(), of["level"].clone()))
    });
    let level = json!({"amount": 0.0, "out": 0.25, "coming": 0.0});
    assert_eq!(
        writes.collect::<Vec<_>>(),
        [
            ("amount_removed", json!(1.25), level.clone()),
            ("amount_added", json!(0.0), level)
        ]
    );
}

#[test]
fn a_filter_of_the_connection_hides_no_amount() {
    let mut net = Served::new(tank);
    net.ask("set_filter", json!({"places": ["Orders"]}));
    let lines = net.ask("press", json!({"control": "fill"}));
    assert_eq!(
        (
            told(&lines, "amount_added").len(),
            told(&lines, "hidden").len()
        ),
        (1, 0)
    );
}

// ----- at a port ------------------------------------------------------------------------

/// The net around pours from the port `Keg` of its subnet and looks at it; the subnet
/// brews into it.
fn tavern() -> Net {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place::<i64>("Keg");
    b.seed_amount(keg, 5);
    b.capacity(keg, 9);
    b.port(keg);
    let malt = b.place::<String>("Malt");
    b.seed(malt, ["barley".to_owned()]);
    let taken = TakeArc::new(malt).named("malt");
    b.transition("Brew", (taken,), (), |_: Lent<String>| ())
        .inline()
        .amount_arc(keg.put(2).named("beer"));
    let inside = b.build().unwrap();
    let mut b = NetBuilder::new();
    let cellar = b.subnet_place("Cellar", inside);
    let keg: QuantityRef<i64> = b.quantitative_port_of(cellar, "Keg");
    waits(&mut b, "Pour").amount_arc(keg.take(3).named("beer"));
    waits(&mut b, "Look").amount_arc(keg.read(1).named("beer"));
    b.control(Control::button("brew", "Brew", move |_, _| {
        Ok(Some(Command::add_amount(keg, 1)))
    }));
    b.control(Control::button("draw", "Draw", move |_, _| {
        Ok(Some(Command::remove_amount(keg, 2)))
    }));
    b.exposed();
    b.build().unwrap()
}

#[test]
fn a_write_at_a_port_moves_the_stamps_of_both_nets() {
    let mut net = Served::new(tavern);
    let brewing = read(net.ask("press", json!({"control": "brew"})));
    let drawing = read(net.ask("press", json!({"control": "draw"})));
    let added = told(&brewing, "amount_added")[0];
    let removed = told(&drawing, "amount_removed")[0];
    assert_eq!(
        (&added["place"], &added["port"]),
        (&json!("Cellar"), &json!("Keg"))
    );
    assert_eq!(
        (&removed["place"], &removed["port"]),
        (&json!("Cellar"), &json!("Keg"))
    );
    let stamps = [added, removed].map(|line| line["subnet_marking_stamps"].clone());
    assert_eq!(stamps, [json!({"Cellar": 1}), json!({"Cellar": 2})]);
}

#[test]
fn a_change_at_a_port_moves_the_stamps_of_both_nets() {
    let mut net = Served::new(tavern);
    let pouring = read(net.fire("Pour"));
    let launching = read(net.ask("launch", json!({"transition": "Pour"})));
    let looking = read(net.fire("Look"));
    let looked = read(net.ask("cancel", json!({"transition": "Look"})));
    let reserved = told(&pouring, "reserved")[0];
    assert_eq!(
        reserved["amounts"],
        json!([{"arc": "beer", "place": "Cellar", "port": "Keg", "does": "take", "amount": 3,
                "level": {"amount": 2, "out": 3, "coming": 0}}])
    );
    let stamps = [
        reserved,
        told(&launching, "landed")[0],
        told(&looking, "reserved")[0],
        told(&looked, "failed")[0],
    ]
    .map(|line| line["subnet_marking_stamps"]["Cellar"].as_u64());
    // Each raises the subnet's stamp, a read too: what is read there is in its marking.
    assert_eq!(stamps, [Some(1), Some(2), Some(3), Some(4)]);
}

#[test]
fn a_firing_of_the_subnet_at_its_port_moves_the_net_around() {
    let mut net = Served::new(|| {
        let mut tavern = tavern();
        tavern.had_its_turn();
        tavern
    });
    let lines = read(net.ask("fire", json!({})));
    let inner: Vec<&Value> = told(&lines, "nested")
        .into_iter()
        .map(|line| &line["event"])
        .filter(|event| event["method"] == "launched" || event["method"] == "landed")
        .collect();
    let methods: Vec<&Value> = inner.iter().map(|event| &event["method"]).collect();
    assert_eq!(methods, ["launched", "landed"]);
    let stamps: Vec<_> = inner
        .iter()
        .map(|event| &event["params"]["outer_marking_stamp"])
        .collect();
    assert_eq!(stamps, [1, 2]);
    assert_eq!(
        inner[1]["params"]["amounts"],
        json!([{"arc": "beer", "place": "Keg", "does": "put", "amount": 2,
                "level": {"amount": 7, "out": 0, "coming": 0}}])
    );
    let log = net.ask("get_log", json!({}));
    assert_eq!(
        result(&log)["entries"][0]["amounts"],
        json!([{"arc": "beer", "place": "Keg", "does": "put", "amount": 2}])
    );
}

/// A reset cancels what is in flight. The abandoned function has not returned, and what
/// its firing held is free.
#[test]
fn an_abandoned_firing_gives_its_amounts_back_at_once() {
    let (let_go, waits_for) = mpsc::channel::<()>();
    let (begins, begun) = mpsc::channel::<()>();
    let waits_for = Mutex::new(Some(waits_for));
    let mut net = Served::new(move || {
        let mut b = NetBuilder::new();
        let (water, _) = water_and_tank(&mut b);
        let waits_for = Mutex::new(waits_for.lock().unwrap().take());
        let begins = begins.clone();
        b.transition("Pump", (), (), move || {
            let _ = begins.send(());
            let _ = waits_for.lock().unwrap().as_ref().unwrap().recv();
        })
        .amount_arc(water.take(1.0).named("water"));
        b.build().unwrap()
    });
    net.fire("Pump");
    // One that has not begun is let go of uncalled, and abandons nothing.
    begun.recv().unwrap();
    let lines = read(net.ask("reset", json!({})));
    let failing = told(&lines, "failed")[0];
    let_go.send(()).unwrap();
    assert_eq!(failing["abandoned"], true);
    assert_eq!(
        failing["amounts"],
        json!([{"arc": "water", "place": "Water", "does": "take", "amount": 1.0,
                "level": {"amount": 3.0, "out": 0.0}}])
    );
}

// ----- a reader that takes every number as it is told -----------------------------------

/// After each request, what a reader has that replaced each level by the one last told
/// is what a state tells.
fn followed(net: &mut Served, requests: &[(&str, Value)]) {
    let levels = |state: Value| -> Value {
        let mut places = state["marking"]["places"].clone();
        let places = places.as_object_mut().unwrap();
        places.retain(|_, entry| entry.get("out").is_some());
        assert!(!places.is_empty(), "it has a quantitative place");
        json!(places)
    };
    let mut kept = levels(net.state());
    for (method, params) in requests {
        for line in read(net.ask(method, params.clone())) {
            let params = &line["params"];
            let moved = params["amounts"].as_array().cloned().unwrap_or_default();
            for each in moved.iter().chain(
                [params]
                    .into_iter()
                    .filter(|each| each["level"].is_object()),
            ) {
                kept[each["place"].as_str().unwrap()] = each["level"].clone();
            }
        }
        assert_eq!(kept, levels(net.state()), "after {method} {params}");
    }
}

#[test]
fn a_reader_adds_and_subtracts_nothing() {
    let of_pump = |method: &'static str| (method, json!({"transition": "Pump"}));
    followed(
        &mut Served::new(pump(|| (), true)),
        &["fire", "launch", "fire", "cancel"].map(of_pump),
    );
    let of_sip = |method: &'static str| (method, json!({"transition": "Sip"}));
    followed(
        &mut Served::new(tank),
        &[
            press("fill"),
            of_sip("fire"),
            press("set"),
            of_sip("cancel"),
            press("fill"),
        ],
    );
}

// ----- the teaching example -------------------------------------------------------------

/// Of what reacts, the share that dissolves: in proportion to the room left in the
/// water. The rest escapes.
fn share_by_room(acid: &AmountArc<f64>, water: &AmountArc<f64>) -> Option<(f64, f64, f64)> {
    let extent = acid.level.available.min(acid.at_most?);
    if extent <= 0.0 {
        return None;
    }
    let room = water.level.room?;
    let into_water = (extent * room / water.level.capacity?).min(room);
    Some((extent, into_water, extent - into_water))
}

/// Up to 1.0 of the 3.0 of acid reacts at each firing, into water of at most 2.0.
fn reaction() -> Net {
    let mut b = NetBuilder::new();
    let acid = b.quantitative_place::<f64>("Acid");
    b.seed_amount(acid, 3.0);
    let water = b.quantitative_place::<f64>("Dissolved");
    b.capacity(water, 2.0);
    let air = b.quantitative_place::<f64>("Escaped");
    b.transition_no_function("React")
        .amount_arc(acid.take_named("extent").at_most(1.0).named("acid"))
        .amount_arc(water.put_named("into_water").named("water"))
        .amount_arc(air.put_named("into_air").named("air"))
        .binding_function(BindingFunction::function(
            "share_by_room",
            ("acid", "water"),
            ("extent", "into_water", "into_air"),
            share_by_room,
        ));
    b.build().unwrap()
}

#[test]
fn the_reaction_runs_over_the_wire_to_its_stated_end() {
    let mut net = Served::new(reaction);
    let arcs = net.state()["topology"]["arcs"].clone();
    assert_eq!(
        arcs[0],
        json!({"name": "acid", "place": "Acid", "transition": "React", "direction": "in",
               "does": "take", "amount": "extent", "at_most": 1.0}),
        "it declares no least"
    );
    let lines = read(net.ask("start", json!({})));
    let landed: Vec<Vec<f64>> = told(&lines, "landed")
        .into_iter()
        .map(|line| {
            let amounts = line["amounts"].as_array().unwrap().iter();
            amounts
                .map(|each| each["amount"].as_f64().unwrap())
                .collect()
        })
        .collect();
    assert_eq!(
        landed,
        [[1.0, 1.0, 0.0], [1.0, 0.5, 0.5], [1.0, 0.25, 0.75]]
    );
    let stopped = told(&lines, "execution_stopped");
    assert_eq!(stopped[0]["reason"], "no_enabled_transitions");
    assert_eq!(
        net.state()["marking"]["places"],
        json!({
            "Acid": {"amount": 0.0, "out": 0.0},
            "Dissolved": {"amount": 1.75, "out": 0.0, "coming": 0.0},
            "Escaped": {"amount": 1.25, "out": 0.0},
        })
    );
    let log = net.ask("get_log", json!({}));
    assert_eq!(result(&log)["entries"].as_array().unwrap().len(), 3);
}

#[test]
fn a_reader_follows_the_reaction_adding_nothing() {
    let step = ("fire", json!({}));
    followed(
        &mut Served::new(reaction),
        &[step.clone(), step.clone(), step.clone(), step],
    );
}
