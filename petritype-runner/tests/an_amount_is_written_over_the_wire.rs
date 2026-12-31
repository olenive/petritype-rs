//! Writes of a quantitative place asked for over the wire (PROTOCOL.md §3, §6.4, §6.6,
//! §12.5): `inject` with an amount adds it, `remove_amount` takes it away and
//! `set_amount` sets the number, each done whole or refused with every reason; what a
//! control's press may write there; a launch value for no function; and a net with
//! such a place, saved and sent as a token.

use std::sync::Mutex;

use petritype::control::{self, Control};
use petritype::{
    AnyAmount, Command, Lent, Net, NetBuilder, Params, PlaceId, QuantityRef, TakeArc, Templates,
    TokenId,
};
use serde_json::{Value, json};

use crate::gate::Gate;
use crate::served::{Served, error, moves, result, told, waits};

/// Commands that name a place by its id alone, as a program may that does not know
/// what it holds.
fn extend<T: Send + Sync + 'static>(place: PlaceId, token: T) -> Command {
    let tokens = vec![Box::new(token) as Box<dyn std::any::Any + Send + Sync>];
    let net = None;
    Command::Extend { place, tokens, net }
}

fn remove(place: PlaceId) -> Command {
    let token: TokenId = serde_json::from_value(json!(1)).unwrap();
    let net = None;
    Command::Remove { place, token, net }
}

fn add(place: PlaceId, amount: AnyAmount) -> Command {
    let net = None;
    Command::AddAmount { place, amount, net }
}

/// `Tank`, real, of 1 to 4 with a tolerance, holds 1.5; `Till`, whole, holds 20. `Look`
/// reads 18 of the till and waits for its launch, `Pay` takes 5, and `Dole`, which has
/// no transition function, takes 1 and waits for its launch.
fn works() -> Net {
    let mut b = NetBuilder::new();
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 1.5);
    b.capacity(tank, 4.0);
    b.minimum(tank, 1.0);
    b.absolute_tolerance(tank, 0.01);
    let till = b.quantitative_place::<i64>("Till");
    b.seed_amount(till, 20);
    let orders = b.place::<i64>("Orders");
    b.serializable(orders);
    waits(&mut b, "Look").amount_arc(till.read(18).named("till"));
    moves(&mut b, "Pay").amount_arc(till.take(5).named("till"));
    let dole = b
        .transition_no_function("Dole")
        .amount_arc(till.take(1).named("till"))
        .waits_for_launch()
        .id();
    b.exposed();
    for (name, command) in [
        ("fill", Command::add_amount(tank, 1.0)),
        ("overfill", Command::add_amount(tank, 99.0)),
        ("take", Command::remove_amount(till, 3)),
        ("set", Command::set_amount(till, 7)),
        ("put", extend(tank.id(), 1.0_f64)),
        ("drop", remove(tank.id())),
        ("slips", add(orders.id(), AnyAmount::Whole(1))),
        ("half", add(till.id(), AnyAmount::Real(0.5))),
        ("hand", Command::launch(dole, control::Value::Number(3.0))),
    ] {
        let command = Mutex::new(Some(command));
        b.control(Control::button(name, name, move |_, _| {
            Ok(command.lock().unwrap().take())
        }));
    }
    b.build().unwrap()
}

// ----- a write that is done -------------------------------------------------------------

/// The methods of the lines that tell a write of an amount.
fn writes(lines: &[Value]) -> Vec<&str> {
    let methods = lines.iter().filter_map(|line| line.get("method")?.as_str());
    methods
        .filter(|method| method.starts_with("amount"))
        .collect()
}

#[test]
fn an_amount_is_added_removed_or_set_from_outside() {
    let both = &["amount_removed", "amount_added"][..];
    for (method, params, status, tells, amount) in [
        (
            "inject",
            json!({"place": "Tank", "amount": 0.5}),
            "injected",
            &both[1..],
            json!(2.0),
        ),
        (
            "inject",
            json!({"place": "Tank", "amount": 2}),
            "injected",
            &both[1..],
            json!(3.5),
        ),
        (
            "remove_amount",
            json!({"place": "Tank", "amount": 0.25}),
            "removed",
            &both[..1],
            json!(1.25),
        ),
        (
            "set_amount",
            json!({"place": "Tank", "amount": 3}),
            "set",
            both,
            json!(3.0),
        ),
        (
            "remove_amount",
            json!({"place": "Till", "amount": 5}),
            "removed",
            &both[..1],
            json!(15),
        ),
    ] {
        let mut net = Served::new(works);
        let lines = net.ask(method, params.clone());
        assert_eq!(writes(&lines), tells, "{method} {params}");
        assert_eq!(
            result(&lines),
            &json!({"status": status, "marking_stamp": tells.len(), "running": false,
                    "running_stamp": 0})
        );
        let state = net.state();
        let place = params["place"].as_str().unwrap();
        assert_eq!(state["marking"]["places"][place]["amount"], amount);
    }
}

/// As JavaScript writes 1.2345678901234568e+20, in digits that no real holds exactly;
/// and one that the JSON reader alone reads a last digit off.
#[test]
fn an_amount_is_read_as_the_real_nearest_to_its_text() {
    for (text, amount) in [
        ("123456789012345680000", 1.234_567_890_123_456_8e20),
        ("1.7546217903306627", 1.754_621_790_330_662_7),
        ("1e-07", 1e-7),
        ("0.100", 0.1),
    ] {
        let mut net = Served::new(|| {
            let mut b = NetBuilder::new();
            b.quantitative_place::<f64>("Sea");
            b.exposed();
            b.build().unwrap()
        });
        let line = format!(
            r#"{{"id": "1", "method": "inject", "params": {{"place": "Sea", "amount": {text}}}}}"#
        );
        let lines = net.line(&line);
        assert_eq!(
            told(&lines, "amount_added")[0]["amount"],
            json!(amount),
            "{text}"
        );
    }
}

#[test]
fn a_write_takes_its_number_among_a_viewer_s_requests() {
    for (method, amount) in [
        ("inject", 0.5),
        ("remove_amount", 0.25),
        ("set_amount", 2.0),
    ] {
        let mut net = Served::new(works);
        let asked = |number: u64| json!({"place": "Tank", "amount": amount, "viewer": "anna", "request_number": number});
        result(&net.ask(method, asked(4)));
        assert_eq!(
            error(&net.ask(method, asked(3)))["code"],
            "overtaken",
            "{method}"
        );
    }
}

// ----- a write that is refused ----------------------------------------------------------

#[track_caller]
fn refused(method: &str, params: Value, code: &str, why: &str) {
    let mut net = Served::new(works);
    let lines = net.ask(method, params.clone());
    let refused = error(&lines);
    let said = refused["message"].as_str().unwrap();
    assert_eq!(
        (&refused["code"], lines.len()),
        (&json!(code), 1),
        "{method} {params}: {said}"
    );
    assert!(said.contains(why), "{method} {params}: {said}");
    assert_eq!(refused.get("data"), None, "{said}");
    assert_eq!(net.state()["marking_stamp"], 0);
}

#[test]
fn a_write_past_a_limit_is_refused() {
    for (method, amount, code, why) in [
        (
            "inject",
            3.0,
            "place_full",
            "place \"Tank\" has a capacity of 4.0",
        ),
        (
            "remove_amount",
            1.0,
            "below_minimum",
            "place \"Tank\" keeps 1.0",
        ),
        (
            "set_amount",
            0.5,
            "below_minimum",
            "place \"Tank\" keeps 1.0",
        ),
        ("set_amount", 5.0, "place_full", "5.0 is above it"),
        (
            "inject",
            1e-16,
            "within_tolerance",
            "the absolute tolerance 0.01",
        ),
        (
            "inject",
            0.005,
            "within_tolerance",
            "the absolute tolerance 0.01",
        ),
        (
            "remove_amount",
            0.005,
            "within_tolerance",
            "the absolute tolerance 0.01",
        ),
    ] {
        refused(
            method,
            json!({"place": "Tank", "amount": amount}),
            code,
            why,
        );
    }
}

#[test]
fn an_amount_that_is_none_the_place_takes_is_refused() {
    let past = petritype::json_from_text("9223372036854775808").unwrap();
    for (method, place, amount, why) in [
        ("inject", "Tank", json!(0), "above 0"),
        ("remove_amount", "Tank", json!(-1.5), "above 0"),
        (
            "inject",
            "Tank",
            json!("1.5"),
            "is a string, not a real number",
        ),
        (
            "inject",
            "Tank",
            json!(true),
            "is a boolean, not a real number",
        ),
        ("inject", "Tank", json!(null), "is null, not a real number"),
        (
            "remove_amount",
            "Till",
            json!(0.5),
            "a real number, not a whole number",
        ),
        (
            "set_amount",
            "Till",
            past,
            "past the range of a whole number",
        ),
    ] {
        refused(
            method,
            json!({"place": place, "amount": amount}),
            "invalid_params",
            why,
        );
    }
    for method in ["inject", "remove_amount", "set_amount"] {
        let why = format!("{method} at place \"Tank\" needs an \"amount\"");
        refused(method, json!({"place": "Tank"}), "invalid_params", &why);
    }
}

#[test]
fn a_write_of_the_other_kind_of_place_is_refused() {
    let holds = "an inject at place \"Tank\" is refused: place \"Tank\" is a quantitative place, \
                 which holds a number and no tokens";
    for params in [
        json!({"place": "Tank", "token": 1}),
        json!({"place": "Tank", "token": 1, "amount": 1}),
        json!({"place": "Tank", "token": "no number"}),
    ] {
        refused("inject", params, "quantitative_place", holds);
    }
    let holds = "place \"Orders\" holds tokens and is no quantitative place";
    let orders = json!({"place": "Orders", "amount": 1});
    refused("inject", orders.clone(), "invalid_params", holds);
    refused(
        "inject",
        orders.clone(),
        "invalid_params",
        "needs a \"token\"",
    );
    refused("remove_amount", orders.clone(), "invalid_params", holds);
    refused("set_amount", orders, "invalid_params", holds);
    refused(
        "inject",
        json!({"place": "Orders"}),
        "invalid_params",
        "needs a \"token\"",
    );
}

#[test]
fn a_place_that_is_not_there_is_refused_as_for_a_token() {
    let sea = "no place named \"Sea\"";
    refused(
        "inject",
        json!({"place": "Sea", "amount": 1}),
        "unknown_place",
        sea,
    );
    refused(
        "remove_amount",
        json!({"place": "Sea", "amount": 1}),
        "unknown_place",
        sea,
    );
    let tap = json!({"place": "Tank", "port": "Tap", "amount": 1});
    refused(
        "set_amount",
        tap,
        "unknown_place",
        "\"Tank\" is not a subnet place",
    );
    refused(
        "remove_amount",
        json!({"amount": 1}),
        "invalid_params",
        "\"place\"",
    );
}

#[test]
fn a_write_is_refused_while_a_firing_reads_what_it_would_leave_too_little_of() {
    let mut net = Served::new(works);
    net.fire("Look");
    for (method, amount) in [("remove_amount", 3), ("set_amount", 30)] {
        let lines = net.ask(method, json!({"place": "Till", "amount": amount}));
        let refused = error(&lines);
        assert_eq!(refused["code"], "amount_being_read");
        let said = refused["message"].as_str().unwrap();
        assert!(
            said.contains("firings read 18 of the 20 that place \"Till\" holds"),
            "{said}"
        );
    }
    let lines = net.fire("Pay");
    let refused = error(&lines);
    assert_eq!(refused["code"], "amount_being_read");
    let said = refused["message"].as_str().unwrap();
    assert!(
        said.contains("transition \"Pay\" waits for a read to end"),
        "{said}"
    );
    result(&net.ask("remove_amount", json!({"place": "Till", "amount": 2})));
}

/// The definition's reason leads: the net takes nothing from outside but at a port.
#[test]
fn every_reason_is_told_at_once() {
    let mut net = Served::new(|| {
        let mut b = NetBuilder::new();
        let till = b.quantitative_place::<i64>("Till");
        b.seed_amount(till, 20);
        b.minimum(till, 19);
        waits(&mut b, "Look").amount_arc(till.read(18).named("till"));
        b.build().unwrap()
    });
    net.fire("Look");
    let lines = net.ask("remove_amount", json!({"place": "Till", "amount": 3}));
    let refused = error(&lines);
    let also: Vec<_> = refused["data"]["also"].as_array().unwrap().iter().collect();
    let codes: Vec<_> = also.iter().map(|each| each["code"].clone()).collect();
    assert_eq!(refused["code"], "encapsulated_net");
    assert_eq!(codes, ["below_minimum", "amount_being_read"]);
    let lines = net.ask("set_amount", json!({"place": "Till", "amount": 2.5}));
    let refused = error(&lines);
    assert_eq!(refused["code"], "invalid_params");
    assert_eq!(refused["data"]["also"][0]["code"], "encapsulated_net");
}

#[test]
fn a_net_of_tokens_answers_an_inject_with_no_token_as_it_did() {
    for params in [
        json!({"place": "Orders"}),
        json!({"place": "Orders", "amount": 1}),
        json!({"place": "Sea", "amount": 1}),
        json!({"place": "Orders", "nested_id": "99"}),
    ] {
        let mut net = Served::new(|| {
            let mut b = NetBuilder::new();
            b.place::<String>("Orders");
            b.exposed();
            b.build().unwrap()
        });
        assert_eq!(
            error(&net.ask("inject", params)),
            &json!({"code": "invalid_params", "message": "inject needs a \"token\""})
        );
    }
}

// ----- at a port, and in a net inside ---------------------------------------------------

/// `Pour`, of the net around, takes 3 of the port `Keg` of the subnet `Cellar`; its
/// controls add 2 there.
fn tavern() -> Net {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place::<i64>("Keg");
    b.seed_amount(keg, 5);
    b.capacity(keg, 9);
    b.port(keg);
    b.exposed();
    let inside = b.build().unwrap();
    let mut b = NetBuilder::new();
    let cellar = b.subnet_place("Cellar", inside);
    let keg: QuantityRef<i64> = b.quantitative_port_of(cellar, "Keg");
    waits(&mut b, "Pour").amount_arc(keg.take(3).named("beer"));
    b.control(Control::button("brew", "Brew", move |_, _| {
        Ok(Some(Command::add_amount(keg, 2)))
    }));
    b.control(Control::button("roll", "Roll", move |_, _| {
        Ok(Some(extend(keg.id(), 1_i64)))
    }));
    b.exposed();
    b.build().unwrap()
}

#[test]
fn an_amount_is_written_at_a_port_by_either_net() {
    let mut net = Served::new(tavern);
    let lines = net.ask(
        "inject",
        json!({"place": "Cellar", "port": "Keg", "amount": 2}),
    );
    let added = told(&lines, "amount_added")[0];
    assert_eq!(
        (&added["place"], &added["port"]),
        (&json!("Cellar"), &json!("Keg"))
    );
    assert_eq!(added["subnet_marking_stamps"], json!({"Cellar": 1}));
    let path = json!([{"place": "Cellar"}]);
    let inside = json!({"place": "Keg", "amount": 1, "path": path});
    let lines = net.ask("remove_amount", inside);
    let nested = &told(&lines, "nested")[0]["event"];
    assert_eq!(nested["method"], "amount_removed");
    assert_eq!(nested["params"]["outer_marking_stamp"], 2);
    let answer = result(&lines);
    assert_eq!(
        (&answer["status"], &answer["path"]),
        (&json!("removed"), &path)
    );
    assert!(answer["nested_id"].is_string(), "{answer}");
    assert_eq!(answer["marking_stamp"], 2);
    let state = net.state();
    let keg = &state["marking"]["places"]["Cellar"]["ports"]["Keg"];
    assert_eq!(keg, &json!({"amount": 6, "out": 0, "coming": 0}));
}

#[test]
fn a_subnet_a_firing_holds_takes_no_amount() {
    let mut net = Served::new(tavern);
    net.fire("Pour");
    let at_the_port = json!({"place": "Cellar", "port": "Keg", "amount": 2});
    let inside = json!({"place": "Keg", "amount": 2, "path": [{"place": "Cellar"}]});
    for params in [at_the_port, inside] {
        for method in ["inject", "remove_amount", "set_amount"] {
            let lines = net.ask(method, params.clone());
            let refused = error(&lines);
            assert_eq!(
                refused["code"], "held_by_firing",
                "{method} {params}: {refused}"
            );
            assert_eq!(refused.get("data"), None, "{refused}");
        }
    }
    let past = json!({"place": "Keg", "amount": 8, "path": [{"place": "Cellar"}]});
    let lines = net.ask("inject", past);
    let refused = error(&lines);
    assert_eq!(refused["code"], "place_full");
    assert_eq!(refused["data"]["also"][0]["code"], "held_by_firing");
}

/// `Van` carries a net whose `Look` reads 4 of the port `Keg` of its subnet, and whose
/// `Count` reads 18 of its till; `Watch` reads the van. Each waits for its launch.
fn road(exposed: bool) -> Net {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place::<i64>("Keg");
    b.seed_amount(keg, 5);
    b.port(keg);
    b.exposed();
    let inside = b.build().unwrap();
    let mut b = NetBuilder::new();
    let cellar = b.subnet_place("Cellar", inside);
    let keg: QuantityRef<i64> = b.quantitative_port_of(cellar, "Keg");
    let till = b.quantitative_place::<i64>("Till");
    b.seed_amount(till, 20);
    for (name, arc) in [
        ("Look", keg.read(4).named("beer")),
        ("Count", till.read(18).named("till")),
    ] {
        waits(&mut b, name).auto_concurrency(1).amount_arc(arc);
    }
    b.exposed();
    let carried = b.build().unwrap();
    let mut b = NetBuilder::new();
    let van = b.place_nested::<Net>("Van");
    b.seed(van, [carried]);
    let read = petritype::ReadArc::new(van).named("van");
    b.transition("Watch", (read,), (), |_: &Net| ())
        .waits_for_launch();
    if exposed {
        b.exposed();
    }
    b.build().unwrap()
}

/// The code of each reason a write is refused for, and which of `named` its words name.
fn reasons(lines: &[Value], named: [&str; 2]) -> Vec<Value> {
    let refused = error(lines);
    let also = refused["data"]["also"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let all = std::iter::once(refused).chain(&also);
    all.map(|each| {
        let said = each["message"].as_str().unwrap();
        let first = said.split("; also, ").next().unwrap();
        let named = named.into_iter().find(|name| first.contains(name));
        json!([each["code"], named])
    })
    .collect()
}

/// The net that carries the place is told before its subnet, and what is read there
/// last.
#[test]
fn what_holds_the_net_is_told_before_what_holds_its_subnet_and_what_is_read() {
    let mut net = Served::new(|| road(true));
    // The van's own two, `Watch` off.
    net.ask("switch_off", json!({"transition": "Watch"}));
    for _ in 0..2 {
        net.ask("fire", json!({}));
    }
    net.ask("switch_on", json!({"transition": "Watch"}));
    net.fire("Watch");
    let path = json!([{"place": "Van", "token": "0", "net": ""}]);
    let named = ["\"Watch\"", "\"Look\""];
    let till = json!({"place": "Till", "amount": 3, "path": path});
    assert_eq!(
        reasons(&net.ask("remove_amount", till), named),
        [
            json!(["held_by_firing", named[0]]),
            json!(["amount_being_read", null])
        ]
    );
    let keg = json!({"place": "Cellar", "port": "Keg", "amount": 3, "path": path});
    assert_eq!(
        reasons(&net.ask("remove_amount", keg), named),
        [
            json!(["held_by_firing", named[0]]),
            json!(["held_by_firing", named[1]]),
            json!(["amount_being_read", null]),
        ]
    );
}

/// An encapsulated net shields every net inside it, a held one too, whose other reasons
/// are told as well.
#[test]
fn a_net_inside_an_encapsulated_net_takes_no_amount() {
    let mut net = Served::new(|| road(false));
    let path = json!([{"place": "Van", "token": "0", "net": ""}]);
    let mut codes = |amount: Value| -> Vec<Value> {
        let lines = net.ask(
            "inject",
            json!({"place": "Till", "amount": amount, "path": path}),
        );
        let told = reasons(&lines, ["", ""]);
        net.fire("Watch");
        told.into_iter().map(|each| each[0].clone()).collect()
    };
    assert_eq!(codes(json!(1)), ["encapsulated_net"]);
    assert_eq!(codes(json!(1)), ["encapsulated_net", "held_by_firing"]);
    assert_eq!(
        codes(json!(0.5)),
        ["invalid_params", "encapsulated_net", "held_by_firing"]
    );
}

#[test]
fn a_token_at_a_port_that_holds_an_amount_is_refused_by_both_names() {
    let mut net = Served::new(tavern);
    let lines = net.ask(
        "inject",
        json!({"place": "Cellar", "port": "Keg", "token": 1}),
    );
    let refused = error(&lines);
    assert_eq!(refused["code"], "quantitative_place");
    let words = "an inject at port \"Keg\" of subnet place \"Cellar\" is refused: ";
    assert!(
        refused["message"].as_str().unwrap().starts_with(words),
        "{refused}"
    );
}

#[test]
fn a_subnet_place_named_alone_takes_no_amount() {
    let mut net = Served::new(tavern);
    let lines = net.ask("inject", json!({"place": "Cellar", "amount": 2}));
    let refused = error(&lines);
    assert_eq!(refused["code"], "invalid_params");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("is a subnet place"),
        "{refused}"
    );
}

// ----- a control ------------------------------------------------------------------------

fn press(net: &mut Served, control: &str) -> Vec<Value> {
    net.ask("press", json!({"control": control}))
}

#[test]
fn a_press_writes_an_amount() {
    for (control, tells) in [
        ("fill", &["amount_added"][..]),
        ("take", &["amount_removed"]),
        ("set", &["amount_removed", "amount_added"]),
    ] {
        let lines = press(&mut Served::new(works), control);
        assert_eq!(
            (writes(&lines), &result(&lines)["status"]),
            (tells.to_vec(), &json!("pressed"))
        );
    }
}

#[test]
fn a_press_is_refused_as_a_request_is() {
    for (control, code, why) in [
        (
            "overfill",
            "place_full",
            "place \"Tank\" has a capacity of 4.0",
        ),
        (
            "half",
            "invalid_params",
            "a real number, not a whole number",
        ),
        (
            "slips",
            "invalid_params",
            "holds tokens and is no quantitative place",
        ),
        (
            "put",
            "quantitative_place",
            "place \"Tank\" is a quantitative place",
        ),
        (
            "drop",
            "quantitative_place",
            "place \"Tank\" is a quantitative place",
        ),
    ] {
        let lines = press(&mut Served::new(works), control);
        let refused = error(&lines);
        assert_eq!(refused["code"], code, "{control}: {refused}");
        assert!(
            refused["message"].as_str().unwrap().contains(why),
            "{control}: {refused}"
        );
    }
}

#[test]
fn a_press_writes_at_a_port_and_is_refused_where_the_subnet_is_held() {
    let mut net = Served::new(tavern);
    assert_eq!(writes(&press(&mut net, "brew")), ["amount_added"]);
    net.fire("Pour");
    let lines = press(&mut net, "brew");
    assert_eq!(error(&lines)["code"], "held_by_firing");
    let lines = press(&mut net, "roll");
    assert_eq!(error(&lines)["code"], "quantitative_place");
}

// ----- a launch value -------------------------------------------------------------------

#[test]
fn a_launch_hands_no_value_where_there_is_no_function_to_hand_it_to() {
    for (method, params) in [
        ("launch", json!({"transition": "Dole", "value": 3})),
        ("launch", json!({"firing": 1, "value": 3})),
        ("press", json!({"control": "hand"})),
    ] {
        let mut net = Served::new(works);
        net.fire("Dole");
        let lines = net.ask(method, params);
        let refused = error(&lines);
        assert_eq!(refused["code"], "invalid_params", "{refused}");
        let said = refused["message"].as_str().unwrap();
        let why = "transition \"Dole\" has no transition function to hand it to";
        assert!(said.contains(why), "{said}");
        let launching = net.ask("launch", json!({"transition": "Dole"}));
        assert_eq!(
            told(&launching, "landed").len(),
            1,
            "the reservation stands"
        );
    }
}

/// `Leak`, which has no transition function, and `Sip`, which has one, in a
/// net a firing outside holds: as the subnet `Cellar`, whose port `Peek`
/// reads, or on the token of `Van`, which `Watch` reads or `Unload` passes on.
/// Each waits for its launch but `Unload`, whose function waits at `gate`.
fn held_cellar(carried: bool, gate: &Gate) -> Net {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place::<i64>("Keg");
    b.seed_amount(keg, 9);
    b.port(keg);
    b.transition_no_function("Leak")
        .amount_arc(keg.take(1).named("beer"))
        .waits_for_launch();
    waits(&mut b, "Sip")
        .auto_concurrency(1)
        .amount_arc(keg.take(1).named("beer"));
    b.exposed();
    let inside = b.build().unwrap();
    let mut b = NetBuilder::new();
    if carried {
        let van = b.place_nested::<Net>("Van");
        b.seed(van, [inside]);
        let read = petritype::ReadArc::new(van).named("van");
        b.transition("Watch", (read,), (), |_: &Net| ())
            .waits_for_launch();
        let gate = gate.clone();
        let take = TakeArc::new(van).named("van");
        let yard = b.place_nested::<Net>("Yard");
        let kept = yard.named("yard").passing_on("van");
        b.transition("Unload", (take,), (kept,), move |van: Lent<Net>| {
            gate.pass();
            (van.pass_on(),)
        });
    } else {
        let cellar = b.subnet_place("Cellar", inside);
        let keg: QuantityRef<i64> = b.quantitative_port_of(cellar, "Keg");
        waits(&mut b, "Peek").amount_arc(keg.read(2).named("gauge"));
    }
    b.exposed();
    b.build().unwrap()
}

/// Of a `launch` into a net a firing holds, `invalid_params` alone leads
/// (PROTOCOL.md §12.3): a value for a transition with no transition function is
/// one (§6.3), by its transition's name and by its id, `false` and the empty
/// text too, and says what it says of a net nothing holds. Any other launch
/// there is `held_by_firing`, and the reservations stand.
#[test]
fn a_value_for_no_function_leads_the_hold_of_a_net_a_firing_holds() {
    for (carried, holds) in [(false, "Peek"), (true, "Watch"), (true, "Unload")] {
        let gate = Gate::new();
        let held = gate.clone();
        let mut net = Served::new(move || held_cellar(carried, &held));
        let path = match carried {
            true => json!([{"place": "Van", "token": "0", "net": ""}]),
            false => json!([{"place": "Cellar"}]),
        };
        let nested_id = net.state_of(json!({ "path": path }))["nested_id"].clone();
        assert!(nested_id.is_string());
        // Switched off, what may hold it leaves the turns to the net inside.
        let holders = if carried {
            &["Watch", "Unload"][..]
        } else {
            &["Peek"]
        };
        for holder in holders {
            result(&net.ask("switch_off", json!({ "transition": holder })));
        }
        for _ in ["Leak", "Sip"] {
            result(&net.ask("fire", json!({})));
        }
        let there = |mut params: Value| {
            params["nested_id"] = nested_id.clone();
            params
        };
        let inside = net.state_of(there(json!({})));
        let id = |name: &str| inside["transitions"][name]["reserved"][0]["firing"].clone();
        let (leak, sip) = (id("Leak"), id("Sip"));
        assert!(leak.is_u64() && sip.is_u64(), "{inside:#}");
        let refused = |net: &mut Served, params: Value| {
            error(&net.ask("launch", there(params.clone()))).clone()
        };
        let named = json!({"transition": "Leak", "value": 3});
        let numbered = json!({"firing": leak, "value": 3});
        let free = [&named, &numbered].map(|params| refused(&mut net, params.clone()));
        net.ask("switch_on", json!({"transition": holds}));
        result(&net.fire(holds));
        if holds == "Unload" {
            gate.arrivals(1);
        }
        for (params, free) in [&named, &numbered].into_iter().zip(&free) {
            let told = refused(&mut net, params.clone());
            assert_eq!(told["code"], "invalid_params", "{holds}: {told}");
            assert_eq!(&told, free, "{holds}");
        }
        for value in [json!(false), json!(""), json!(0)] {
            let told = refused(&mut net, json!({"transition": "Leak", "value": value}));
            assert_eq!(told["code"], "invalid_params", "{holds}: {told}");
        }
        for params in [
            json!({"transition": "Leak"}),
            json!({"transition": "Leak", "value": null}),
            json!({"firing": leak}),
            json!({"transition": "Sip", "value": 3}),
            json!({"firing": sip, "value": 3}),
            json!({"transition": "Nowhere", "value": 3}),
            json!({"firing": 99, "value": 3}),
        ] {
            let told = refused(&mut net, params.clone());
            assert_eq!(told["code"], "held_by_firing", "{holds}, {params}: {told}");
        }
        let cancel = there(json!({"transition": "Leak", "value": 3}));
        assert_eq!(error(&net.ask("cancel", cancel))["code"], "held_by_firing");
        let after = net.state_of(there(json!({})));
        for name in ["Leak", "Sip"] {
            let reserved = &after["transitions"][name]["reserved"];
            assert_eq!(reserved, &inside["transitions"][name]["reserved"]);
        }
        gate.open();
    }
}

// ----- a net with such a place, as a token -----------------------------------------------

fn cellars() -> Templates {
    let mut templates = Templates::new();
    templates.register("a cellar", |_: &Params| {
        let mut b = NetBuilder::new();
        let keg = b.quantitative_place::<f64>("Keg");
        b.seed_amount(keg, 1.5);
        let till = b.quantitative_place::<i64>("Till");
        b.seed_amount(till, 20);
        b.exposed();
        b.build()
    });
    templates
}

fn street() -> Net {
    let mut b = NetBuilder::new();
    let place = b.place_nested::<Net>("Cellars");
    b.serializable(place);
    b.templates(&cellars());
    b.seed(
        place,
        [cellars().build("a cellar", &Params::new()).unwrap()],
    );
    b.exposed();
    b.build().unwrap()
}

#[test]
fn a_net_that_holds_an_amount_is_read_and_sent_back_as_a_token() {
    let mut net = Served::new(street);
    let path = json!([{"place": "Cellars", "token": "0", "net": ""}]);
    let lines = net.ask(
        "inject",
        json!({"place": "Keg", "amount": 0.1, "path": path}),
    );
    assert_eq!(result(&lines)["marking_stamp"], 1);
    assert_eq!(net.state()["marking_stamp"], 0);
    let saved = result(&net.ask("get_token", json!({"id": "0"})))["value"].clone();
    assert_eq!(saved["marking"], json!({"Keg": 1.6, "Till": 20}));
    let lines = net.ask("inject", json!({"place": "Cellars", "token": saved}));
    let sent = result(&lines)["id"].clone();
    let back = result(&net.ask("get_token", json!({"id": sent})))["value"].clone();
    assert_eq!(back["marking"], saved["marking"]);
}

#[test]
fn a_saved_real_is_read_as_the_number_nearest_to_its_text() {
    for (text, number) in [
        ("2", 2.0),
        ("123456789012345680000", 1.234_567_890_123_456_8e20),
        ("1.7546217903306627", 1.754_621_790_330_662_7),
        ("-0", 0.0),
    ] {
        let mut net = Served::new(street);
        let saved = json!({"template": "a cellar", "params": {}, "switched_on": {},
                           "autonomous": {}, "counts": {}, "marking": {"Keg": "KEG", "Till": 1}});
        let token = saved.to_string().replace("\"KEG\"", text);
        let line = format!(
            r#"{{"id": "1", "method": "inject", "params": {{"place": "Cellars", "token": {token}}}}}"#
        );
        let sent = result(&net.line(&line))["id"].clone();
        let path = json!([{"place": "Cellars", "token": sent, "net": ""}]);
        let state = net.state_of(json!({"path": path}));
        assert_eq!(
            state["marking"]["places"]["Keg"]["amount"],
            json!(number),
            "{text}"
        );
    }
}

#[test]
fn a_token_whose_net_an_arc_reaches_an_amount_in_is_no_token_for_the_place() {
    let mut net = Served::new(|| {
        let mut b = NetBuilder::new();
        let place = b.place_nested::<Net>("Cellars");
        b.serializable(place);
        b.templates(&cellars());
        let taken = TakeArc::new(place).reaching(["Keg"]).named("cellar");
        b.transition("Stock", (taken,), (), |_: Lent<Net>| ())
            .inline();
        b.exposed();
        b.build().unwrap()
    });
    let saved = cellars().build("a cellar", &Params::new()).unwrap();
    let saved = saved.to_json().unwrap();
    let lines = net.ask("inject", json!({"place": "Cellars", "token": saved}));
    let refused = error(&lines);
    assert_eq!(refused["code"], "invalid_token");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("a quantitative place"),
        "{refused}"
    );
}
