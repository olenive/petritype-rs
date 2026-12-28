//! The state of a net with quantitative places (PROTOCOL.md §5, §5.2, §5.3):
//! what each such place holds, what each firing under way moves and reads there,
//! what holds a transition back, in numbers, and what the net waits for where
//! that is an amount. A request for tokens that names such a place is refused,
//! and one that names none passes it by.

use std::sync::{Mutex, mpsc};

use petritype::{
    AmountArc, BindingFunction, Candidates, Lent, Net, NetBuilder, Params, QuantityRef, ResetArc,
    TakeArc, Templates,
};
use serde_json::{Value, json};

use crate::served::{Served, error, moves, result, told, waits};

fn places(state: &Value) -> &Value {
    &state["marking"]["places"]
}

// ----- what a place holds -------------------------------------------------------------

#[test]
fn a_marking_tells_what_a_quantitative_place_holds() {
    let mut net = Served::new(|| {
        let mut b = NetBuilder::new();
        let water = b.quantitative_place::<f64>("Water");
        b.seed_amount(water, 3.0);
        let tank = b.quantitative_place::<f64>("Tank");
        b.seed_amount(tank, 1.5);
        b.capacity(tank, 4.0);
        let till = b.quantitative_place::<i64>("Till");
        b.seed_amount(till, -2);
        b.minimum(till, -5);
        let orders = b.place::<String>("Orders");
        b.seed(orders, ["tea".to_owned()]);
        b.build().unwrap()
    });
    assert_eq!(
        places(&net.state()),
        &json!({
            "Water": {"amount": 3.0, "out": 0.0},
            "Tank": {"amount": 1.5, "out": 0.0, "coming": 0.0},
            "Till": {"amount": -2, "out": 0},
            "Orders": {"count": 1, "tokens": [{"id": "0", "label": "\"tea\""}]},
        })
    );
}

/// `Pump` takes 1 of `Water`, reads 0.5 there and puts 2 into `Tank`, and waits
/// for its launch.
fn pump() -> Net {
    pump_of(|| ())
}

fn pump_of(function: impl Fn() + Send + Sync + 'static) -> Net {
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<f64>("Water");
    b.seed_amount(water, 3.0);
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 1.5);
    b.capacity(tank, 4.0);
    b.transition("Pump", (), (), function)
        .inline()
        .auto_concurrency(9)
        .waits_for_launch()
        .tries(2)
        .amount_arc(water.take(1.0).named("water"))
        .amount_arc(water.read(0.5).named("gauge"))
        .amount_arc(tank.put(2.0).named("tank"));
    b.build().unwrap()
}

fn moved() -> Value {
    json!([
        {"arc": "water", "place": "Water", "does": "take", "amount": 1.0},
        {"arc": "gauge", "place": "Water", "does": "read", "amount": 0.5},
        {"arc": "tank", "place": "Tank", "does": "put", "amount": 2.0},
    ])
}

#[test]
fn a_marking_tells_what_firings_took_keep_room_for_and_read() {
    let mut net = Served::new(pump);
    net.fire("Pump");
    assert_eq!(
        places(&net.state()),
        &json!({
            "Water": {"amount": 2.0, "out": 1.0, "reading": 0.5},
            "Tank": {"amount": 1.5, "out": 0.0, "coming": 2.0},
        })
    );
}

#[test]
fn a_firing_reserved_lists_what_it_moves_and_reads() {
    let mut net = Served::new(pump);
    net.fire("Pump");
    let state = net.state();
    let reserved = &state["transitions"]["Pump"]["reserved"][0];
    assert_eq!(reserved["amounts"], moved());
    assert_eq!(reserved["tokens"], json!([]));
    assert_eq!(
        reserved.get("room_reserved"),
        None,
        "the room is told as the amount put"
    );
}

#[test]
fn a_firing_between_tries_lists_them_too() {
    let clock = json!({"kind": "simulated", "start": "2026-01-01T00:00:00.000Z"});
    let mut net = Served::on(|| pump_of(|| panic!("a leak")), clock);
    net.fire("Pump");
    net.ask("launch", json!({"transition": "Pump"}));
    let state = net.state();
    let between = &state["transitions"]["Pump"]["between_tries"][0];
    assert_eq!(between["amounts"], moved(), "{state}");
}

#[test]
fn a_firing_that_moves_no_amount_says_nothing_of_amounts() {
    let mut net = Served::new(|| {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        b.seed(orders, ["tea".to_owned()]);
        b.quantitative_place::<f64>("Water");
        b.transition(
            "Serve",
            (TakeArc::new(orders).named("order"),),
            (),
            |_: Lent<String>| (),
        )
        .waits_for_launch();
        b.build().unwrap()
    });
    net.fire("Serve");
    let state = net.state();
    let reserved = &state["transitions"]["Serve"]["reserved"][0];
    assert!(
        reserved.is_object() && reserved.get("amounts").is_none(),
        "{reserved}"
    );
}

#[test]
fn a_batch_firing_tells_its_times_and_the_whole_of_what_it_moves() {
    let mut net = Served::new(|| {
        let mut b = NetBuilder::new();
        let syrup = b.quantitative_place::<i64>("Syrup");
        b.seed_amount(syrup, 20);
        let crates = b.quantitative_place::<i64>("Crates");
        b.seed_amount(crates, 4);
        b.capacity(crates, 9);
        waits(&mut b, "Bottle")
            .amount_arc(syrup.take(3).named("syrup"))
            .amount_arc(crates.put(2).named("crate"))
            .batch();
        b.build().unwrap()
    });
    net.fire("Bottle");
    let state = net.state();
    let reserved = &state["transitions"]["Bottle"]["reserved"][0];
    let amounts = reserved["amounts"].as_array().unwrap().iter();
    let amounts: Vec<_> = amounts.map(|each| each["amount"].clone()).collect();
    assert_eq!(
        (&reserved["times"], amounts),
        (&json!(2), vec![json!(6), json!(4)])
    );
    assert_eq!(
        places(&state),
        &json!({"Syrup": {"amount": 14, "out": 6}, "Crates": {"amount": 4, "out": 0, "coming": 4}})
    );
}

// ----- at a port ----------------------------------------------------------------------

/// `Pour` takes 3 of the port `Keg` of the subnet `Cellar` and `Look` reads 2
/// there, each waiting for its launch; inside, `Draw` takes 4 of it.
fn tavern() -> Net {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place::<f64>("Keg");
    b.seed_amount(keg, 5.0);
    b.capacity(keg, 9.0);
    b.port(keg);
    let rats = b.place::<String>("Rats");
    b.seed(rats, ["Roland".to_owned()]);
    moves(&mut b, "Draw").amount_arc(keg.take(4.0).named("beer"));
    let inside = b.build().unwrap();
    let mut b = NetBuilder::new();
    let cellar = b.subnet_place("Cellar", inside);
    let keg: QuantityRef<f64> = b.quantitative_port_of(cellar, "Keg");
    waits(&mut b, "Pour").amount_arc(keg.take(3.0).named("beer"));
    waits(&mut b, "Look").amount_arc(keg.read(2.0).named("gauge"));
    waits(&mut b, "Drain").amount_arc(keg.take(9.0).named("beer"));
    b.build().unwrap()
}

#[test]
fn a_port_tells_the_same_level_in_the_states_of_both_nets() {
    let mut net = Served::new(tavern);
    net.fire("Pour");
    let level = json!({"amount": 2.0, "out": 3.0, "coming": 0.0});
    let state = net.state();
    let cellar = &places(&state)["Cellar"];
    assert_eq!(cellar["ports"], json!({"Keg": level}));
    assert_eq!(cellar["subnet"]["count"], 1, "a number is no token");
    assert_eq!(
        state["transitions"]["Pour"]["reserved"][0]["amounts"],
        json!([{"arc": "beer", "place": "Cellar", "port": "Keg", "does": "take", "amount": 3.0}])
    );
    let inside = net.state_of(json!({"path": [{"place": "Cellar"}]}));
    assert_eq!(places(&inside)["Keg"], level);
}

#[test]
fn a_net_a_token_carries_tells_its_own() {
    let mut net = Served::new(|| {
        let mut templates = Templates::new();
        templates.register("a cellar", |_: &Params| {
            let mut b = NetBuilder::new();
            let keg = b.quantitative_place::<f64>("Keg");
            b.seed_amount(keg, 1.5);
            b.build()
        });
        let mut b = NetBuilder::new();
        let cellars = b.place_nested::<Net>("Cellars");
        b.seed(
            cellars,
            [templates.build("a cellar", &Params::new()).unwrap()],
        );
        b.quantitative_place::<f64>("Water");
        b.build().unwrap()
    });
    let state = net.state_of(json!({"path": [{"place": "Cellars", "token": "0", "net": ""}]}));
    assert_eq!(places(&state), &json!({"Keg": {"amount": 1.5, "out": 0.0}}));
    let astray = json!({"path": [{"place": "Water", "token": "0", "net": ""}]});
    let refused = net.ask("get_state", astray);
    assert_eq!(error(&refused)["code"], "unknown_net", "it carries no net");
}

/// `Dig` puts a cellar with 1.5 in its keg into `Cellars`.
fn street() -> Net {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    b.seed(orders, ["dig".to_owned()]);
    let cellars = b.place_nested::<Net>("Cellars");
    b.transition(
        "Dig",
        (TakeArc::new(orders).named("order"),),
        (cellars.named("cellar"),),
        |_: Lent<String>| {
            let mut b = NetBuilder::new();
            let keg = b.quantitative_place::<f64>("Keg");
            b.seed_amount(keg, 1.5);
            (b.build().unwrap(),)
        },
    )
    .inline();
    b.build().unwrap()
}

#[test]
fn a_net_that_arrives_as_the_loaded_net_runs_is_told_and_a_reset_takes_it_away() {
    let mut net = Served::new(street);
    net.fire("Dig");
    let state = net.state();
    let cellar = &places(&state)["Cellars"]["tokens"][0]["nets"][0];
    assert_eq!(cellar["count"], 0, "a number is no token");
    let inside = net.state_of(json!({"nested_id": cellar["nested_id"]}));
    assert_eq!(
        places(&inside),
        &json!({"Keg": {"amount": 1.5, "out": 0.0}})
    );
    net.ask("reset", json!({}));
    assert_eq!(places(&net.state())["Cellars"]["count"], 0);
}

#[test]
fn a_reset_gives_each_number_back_as_the_net_was_built_with_it() {
    let mut net = Served::new(pump);
    net.fire("Pump");
    net.ask("reset", json!({}));
    assert_eq!(
        places(&net.state()),
        &json!({"Water": {"amount": 3.0, "out": 0.0},
                "Tank": {"amount": 1.5, "out": 0.0, "coming": 0.0}})
    );
}

#[test]
fn a_net_a_host_serves_tells_its_own() {
    let mut host = petritype_runner::Host::new("pump", pump());
    let asked = json!({"id": "1", "method": "get_state", "params": {}}).to_string();
    let answered = host.request(&asked);
    let line = petritype::json_from_text(&answered[0]).expect("JSON");
    assert_eq!(
        places(&line["result"])["Water"],
        json!({"amount": 3.0, "out": 0.0})
    );
}

// ----- what holds a transition back -----------------------------------------------------

/// The `held_back` of `Pump` once each of `fired` has fired.
fn held_back(build: impl Fn(&mut NetBuilder) + Send + Sync + 'static, fired: &[&str]) -> Value {
    let mut net = Served::new(move || {
        let mut b = NetBuilder::new();
        build(&mut b);
        b.build().unwrap()
    });
    for transition in fired {
        net.fire(transition);
    }
    net.state()["transitions"]["Pump"]["held_back"].clone()
}

#[test]
fn a_shortage_and_a_lack_of_room_are_told_with_their_numbers() {
    let short = held_back(
        |b| {
            let water = b.quantitative_place::<f64>("Water");
            b.seed_amount(water, 3.0);
            b.minimum(water, 1.0);
            moves(b, "Pump").amount_arc(water.take(2.5).named("water"));
        },
        &[],
    );
    assert_eq!(
        short,
        json!({"limit": "minimum", "arc": "water", "place": "Water", "asked": 2.5, "had": 2.0})
    );
    let full = held_back(
        |b| {
            let tank = b.quantitative_place::<i64>("Tank");
            b.seed_amount(tank, 3);
            b.capacity(tank, 4);
            moves(b, "Pump").amount_arc(tank.put(2).named("tank"));
        },
        &[],
    );
    assert_eq!(
        full,
        json!({"limit": "room", "arc": "tank", "place": "Tank", "asked": 2, "had": 1})
    );
}

/// Also at a place with no minimum of its own.
#[test]
fn a_real_that_is_too_little_is_told_and_one_short_by_rounding_is_enough() {
    let told = held_back(
        |b| {
            let water = b.quantitative_place::<f64>("Water");
            b.seed_amount(water, 0.1 + 0.7);
            moves(b, "Pump").amount_arc(water.take(0.801).named("water"));
        },
        &[],
    );
    assert_eq!(
        told,
        json!({"limit": "minimum", "arc": "water", "place": "Water", "asked": 0.801,
               "had": 0.799_999_999_999_999_9})
    );
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<f64>("Water");
    b.seed_amount(water, 0.1 + 0.7);
    let pump = moves(&mut b, "Pump")
        .amount_arc(water.take(0.8).named("water"))
        .id();
    let net = b.build().unwrap();
    assert!(net.transition_status(pump).unwrap().enabled);
}

/// `had` is the place's number, which the amount is too small to change.
#[test]
fn a_put_beside_a_take_is_told_by_what_it_adds_and_so_is_one_too_small() {
    let of = |puts: f64| {
        held_back(
            move |b| {
                let vat = b.quantitative_place::<f64>("Vat");
                b.seed_amount(vat, 1000.0);
                b.capacity(vat, 1000.0);
                moves(b, "Pump")
                    .amount_arc(vat.take(1.0).named("out"))
                    .amount_arc(vat.put(puts).named("back"));
            },
            &[],
        )
    };
    assert_eq!(
        of(1.25),
        json!({"limit": "room", "arc": "back", "place": "Vat", "asked": 0.25, "had": 0.0})
    );
    let puts = 1.000_000_000_000_05;
    assert_eq!(
        of(puts),
        json!({"limit": "room", "arc": "back", "place": "Vat", "asked": puts - 1.0, "had": 1000.0})
    );
}

#[test]
fn what_is_read_there_is_told_beside_the_minimum() {
    let told = held_back(
        |b| {
            let water = b.quantitative_place::<f64>("Water");
            b.seed_amount(water, 5.0);
            b.minimum(water, 1.0);
            waits(b, "Look").amount_arc(water.read(3.0).named("gauge"));
            moves(b, "Pump")
                .amount_arc(water.take(4.5).named("water"))
                .amount_arc(water.read(2.0).named("own"));
        },
        &["Look"],
    );
    assert_eq!(
        told,
        json!({"limit": "minimum", "arc": "water", "place": "Water", "asked": 4.5, "had": 4.0,
        "also": [
            {"limit": "own_read", "arc": "water", "place": "Water", "asked": 4.5, "had": 3.0},
            {"limit": "read", "arc": "water", "place": "Water", "asked": 4.5, "had": 2.0},
        ]})
    );
}

/// A binding function that gives 3 for the amount `extent`.
fn gives() -> BindingFunction {
    BindingFunction::function("give", ("water",), ("extent",), |_: &AmountArc<f64>| {
        Some((3.0,))
    })
}

#[test]
fn an_amount_above_an_arc_s_own_most_names_that_arc() {
    let of_the_input = held_back(
        |b| {
            let water = b.quantitative_place::<f64>("Water");
            b.seed_amount(water, 5.0);
            moves(b, "Pump")
                .amount_arc(water.take_named("extent").at_most(2.0).named("water"))
                .binding_function(gives());
        },
        &[],
    );
    assert_eq!(
        of_the_input,
        json!({"limit": "at_most", "arc": "water", "place": "Water", "asked": 3.0, "had": 2.0})
    );
    let of_the_output = held_back(
        |b| {
            let water = b.quantitative_place::<f64>("Water");
            b.seed_amount(water, 5.0);
            let tank = b.quantitative_place::<f64>("Tank");
            moves(b, "Pump")
                .amount_arc(water.take_named("extent").named("water"))
                .amount_arc(tank.put_named("extent").at_most(2.0).named("tank"))
                .binding_function(gives());
        },
        &[],
    );
    assert_eq!(
        of_the_output,
        json!({"limit": "at_most", "arc": "tank", "place": "Tank", "asked": 3.0, "had": 2.0})
    );
}

#[test]
fn a_given_amount_that_others_reads_leave_too_little_for_is_held_back_by_the_read() {
    let told = held_back(
        |b| {
            let water = b.quantitative_place::<f64>("Water");
            b.seed_amount(water, 5.0);
            waits(b, "Look").amount_arc(water.read(3.0).named("gauge"));
            moves(b, "Pump")
                .amount_arc(water.take_named("extent").named("water"))
                .binding_function(gives());
        },
        &["Look"],
    );
    assert_eq!(
        told,
        json!({"limit": "read", "arc": "water", "place": "Water", "asked": 3.0, "had": 2.0})
    );
}

#[test]
fn a_place_at_a_port_is_named_by_both_names() {
    let mut net = Served::new(tavern);
    assert_eq!(
        net.state()["transitions"]["Drain"]["held_back"],
        json!({"limit": "minimum", "arc": "beer", "place": "Cellar", "port": "Keg",
               "asked": 9.0, "had": 5.0})
    );
}

#[test]
fn enabled_tells_anew_when_only_the_figure_changes() {
    let mut net = Served::new(|| {
        let mut b = NetBuilder::new();
        let water = b.quantitative_place::<i64>("Water");
        b.seed_amount(water, 5);
        moves(&mut b, "Pump").amount_arc(water.take(9).named("water"));
        waits(&mut b, "Sip").amount_arc(water.take(1).named("water"));
        b.build().unwrap()
    });
    let lines = net.fire("Sip");
    let enabled = told(&lines, "enabled");
    assert_eq!(enabled.len(), 1);
    assert_eq!(
        enabled[0]["transitions"]["Pump"]["held_back"],
        json!({"limit": "minimum", "arc": "water", "place": "Water", "asked": 9, "had": 4})
    );
}

fn every<'a>(orders: Candidates<'a, String>) -> Option<(Vec<&'a String>,)> {
    Some((orders.iter().copied().collect(),))
}

#[test]
fn an_arc_of_tokens_above_its_most_tells_no_number_as_ever() {
    let told = held_back(
        |b| {
            let orders = b.place::<String>("Orders");
            b.seed(orders, ["tea".to_owned(), "ale".to_owned()]);
            b.quantitative_place::<f64>("Water");
            let every = BindingFunction::function("every", ("orders",), ("orders",), every);
            b.transition(
                "Pump",
                (ResetArc::new(orders).at_most(1).named("orders"),),
                (),
                |_: Vec<Lent<String>>| (),
            )
            .binding_function(every);
        },
        &[],
    );
    assert_eq!(
        told,
        json!({"limit": "at_most", "arc": "orders", "place": "Orders"})
    );
}

// ----- what a net waits for -------------------------------------------------------------

/// A transition function that keeps its firing in flight on a thread of its own until
/// it is let go, for the one net that is built with it.
struct Waits(Mutex<Option<mpsc::Receiver<()>>>);

impl Waits {
    fn new() -> (mpsc::Sender<()>, Waits) {
        let (let_go, waits_for) = mpsc::channel();
        (let_go, Waits(Mutex::new(Some(waits_for))))
    }

    fn function(&self) -> impl Fn() + Send + Sync + 'static {
        let waits_for = Mutex::new(self.0.lock().unwrap().take());
        move || {
            let waits_for = waits_for.lock().unwrap();
            waits_for.as_ref().expect("one net").recv().expect("let go");
        }
    }
}

/// `waiting` of `state` but for its words, which start with `words`.
fn waiting(state: &mut Value, words: &str) -> Value {
    let waiting = state["waiting"].as_object_mut().expect("it waits");
    let said = waiting.remove("words").expect("words");
    assert!(said.as_str().unwrap().starts_with(words), "{said}");
    Value::Object(waiting.clone())
}

#[test]
fn a_net_that_waits_for_a_read_to_end_names_the_amount_and_the_firing() {
    let (let_go, waits) = Waits::new();
    let mut net = Served::new(move || {
        let mut b = NetBuilder::new();
        let water = b.quantitative_place::<f64>("Water");
        b.seed_amount(water, 5.0);
        b.transition("Look", (), (), waits.function())
            .amount_arc(water.read(3.0).named("gauge"));
        moves(&mut b, "Pump").amount_arc(water.take(3.0).named("water"));
        b.build().unwrap()
    });
    net.fire("Look");
    let mut state = net.state();
    let_go.send(()).unwrap();
    assert_eq!(state["transitions"]["Pump"]["waiting_for_free_token"], true);
    let flying = &state["transitions"]["Look"]["in_flight"][0];
    let reads = json!([{"arc": "gauge", "place": "Water", "does": "read", "amount": 3.0}]);
    assert_eq!(flying["amounts"], reads);
    let words = "transition \"Pump\" waits for a read to end: firing 1 of transition \"Look\" \
                 reads 3.0 of the 5.0 that place \"Water\" holds";
    assert_eq!(
        waiting(&mut state, words),
        json!({"kind": "free_token", "transition": "Pump",
               "amount": {"place": "Water", "amount": 3.0}, "use": "take",
               "holder": {"firing": 1, "transition": "Look", "state": "reads"}})
    );
}

#[test]
fn an_amount_at_a_port_a_net_waits_for_is_named_by_both_names() {
    let (let_go, waits) = Waits::new();
    let mut net = Served::new(move || {
        let mut b = NetBuilder::new();
        let keg = b.quantitative_place::<f64>("Keg");
        b.seed_amount(keg, 5.0);
        b.port(keg);
        let inside = b.build().unwrap();
        let mut b = NetBuilder::new();
        let cellar = b.subnet_place("Cellar", inside);
        let keg: QuantityRef<f64> = b.quantitative_port_of(cellar, "Keg");
        b.transition("Look", (), (), waits.function())
            .amount_arc(keg.read(2.0).named("gauge"));
        moves(&mut b, "Pour").amount_arc(keg.take(4.0).named("beer"));
        b.build().unwrap()
    });
    net.fire("Look");
    let mut state = net.state();
    let_go.send(()).unwrap();
    let told = waiting(&mut state, "transition \"Pour\" waits for a read to end: ");
    assert_eq!(
        told["amount"],
        json!({"place": "Cellar", "port": "Keg", "amount": 4.0})
    );
}

/// A firing of the net around that reads at the port holds the subnet still, so that
/// is what the subnet waits for, as where one reads a token there.
#[test]
fn a_subnet_whose_amount_the_net_around_reads_waits_for_that_firing() {
    let mut net = Served::new(tavern);
    net.fire("Look");
    let mut inside = net.state_of(json!({"path": [{"place": "Cellar"}]}));
    assert_eq!(
        inside["transitions"]["Draw"]["waiting_for_free_token"],
        true
    );
    let mut told = waiting(
        &mut inside,
        "the net has something enabled and is held by firing 1",
    );
    assert!(told["nested_id"].is_string(), "{told}");
    told.as_object_mut().unwrap().remove("nested_id");
    assert_eq!(
        told,
        json!({"kind": "held", "path": [{"place": "Cellar"}],
               "holder": {"firing": 1, "transition": "Look", "state": "reserved"}})
    );
}

// ----- a request for tokens -------------------------------------------------------------

fn bar() -> Net {
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<f64>("Water");
    b.seed_amount(water, 2.0);
    b.quantitative_place::<f64>("Tank");
    for (name, token) in [("Orders", "tea"), ("Weather", "wet")] {
        let place = b.place::<String>(name);
        b.key(place, "k", |word: &String| word.clone());
        b.seed(place, [token.to_owned()]);
    }
    b.build().unwrap()
}

#[test]
fn a_request_for_the_tokens_of_a_quantitative_place_is_refused() {
    for (method, params, named) in [
        ("get_place_tokens", json!({"place": "Water"}), "Water"),
        ("query", json!({"places": ["Water"]}), "Water"),
        (
            "distinct",
            json!({"key": "k", "places": ["Water"]}),
            "Water",
        ),
        ("set_filter", json!({"places": ["Tank", "Orders"]}), "Tank"),
    ] {
        let mut net = Served::new(bar);
        let lines = net.ask(method, params);
        assert_eq!(
            error(&lines),
            &json!({
                "code": "quantitative_place",
                "message": format!(
                    "asking for the tokens of place {named:?} is refused: place {named:?} is a \
                     quantitative place, which holds a number and no tokens"
                ),
            }),
            "{method}"
        );
    }
}

#[test]
fn a_port_that_holds_an_amount_is_refused_likewise() {
    let port = json!({"place": "Cellar", "port": "Keg"});
    for (method, params) in [
        ("get_place_tokens", port.clone()),
        ("query", json!({"places": [port]})),
        ("distinct", json!({"key": "k", "places": [port]})),
        ("set_filter", json!({"places": [port]})),
    ] {
        let mut net = Served::new(tavern);
        let lines = net.ask(method, params);
        assert_eq!(error(&lines)["code"], "quantitative_place", "{method}");
    }
}

#[test]
fn a_query_that_names_no_place_passes_an_amount_by_and_a_filter_hides_none() {
    let mut net = Served::new(bar);
    let found = |lines: Vec<Value>| -> Vec<Value> {
        let matches = result(&lines)["matches"].as_array().unwrap().iter();
        matches.map(|each| each["place"].clone()).collect()
    };
    assert_eq!(found(net.ask("query", json!({}))), ["Orders", "Weather"]);
    assert_eq!(found(net.ask("query", json!({"prefix": "W"}))), ["Weather"]);
    let filtering = net.ask("set_filter", json!({"prefix": "W"}));
    assert_eq!(result(&filtering)["marking_stamp"], 0);
    let state = net.state();
    let places = places(&state);
    assert_eq!(places["Water"], json!({"amount": 2.0, "out": 0.0}));
    let matching = |name: &str| places[name]["matching"].clone();
    assert_eq!(
        (matching("Orders"), matching("Weather")),
        (json!(0), json!(1))
    );
}
