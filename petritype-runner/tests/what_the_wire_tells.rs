//! What the wire tells of the firings in flight, read by a reader that joins
//! while they fly (PROTOCOL.md §5.2, §5.3): from one `get_state` it has
//! every firing's id, its launch and its tokens, taken and read, every token
//! a firing holds, and what outranks a transition; every token entry, in a
//! place's page, a query's match and a single token alike, says which
//! firings hold it; and a refusal is passed on in the library's words. A
//! `launched` carries the launch's time, which the log starts the firing
//! at; a change addressed into a net a firing holds is refused, naming the
//! firings; and the tokens a failure puts back are told through the
//! connection's filter whatever landed meanwhile. A `landed` tells each
//! token it placed as it was when it landed, though the same call takes it
//! again.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::style::{Rgb, Style};
use petritype::{Lent, Net, NetBuilder, PassOn, Reach, ReadArc, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

#[path = "../examples/parcel_runner/nets.rs"]
#[allow(dead_code)]
mod nets;

/// `Receiving -Sort-> Sorted` at priority 2, `Sort` reading the rate in
/// `Rates`, up to two firings of it in flight, each transition function
/// held at `gate`; and `Hold`, at 0, taking from `Lows`.
fn sorting(_: &Params, gate: &Gate) -> Result<petritype::Net, LoadError> {
    let mut b = NetBuilder::new();
    let receiving = b.place::<u32>("Receiving");
    let rates = b.place::<f64>("Rates");
    let sorted = b.place::<u32>("Sorted");
    let lows = b.place::<u32>("Lows");
    b.seed(receiving, [7, 9]);
    b.seed(rates, [1.5]);
    b.seed(lows, [1]);
    let gate = gate.clone();
    b.transition(
        "Sort",
        (
            TakeArc::new(receiving).named("parcel"),
            ReadArc::new(rates).named("rate"),
        ),
        (sorted.named("sorted").passing_on("parcel"),),
        move |parcel: Lent<u32>, _: &f64| {
            gate.pass();
            (parcel.pass_on(),)
        },
    )
    .priority(2.0)
    .auto_concurrency(2);
    b.transition(
        "Hold",
        (TakeArc::new(lows).named("low"),),
        (),
        |_: Lent<u32>| (),
    );
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    next: u64,
}

/// What builds a net here, its functions held at the gate it is handed.
type Factory = fn(&Params, &Gate) -> Result<petritype::Net, LoadError>;

impl H {
    fn loaded() -> H {
        H::with("sorting", sorting)
    }

    /// The net `factory` builds, loaded as `name`.
    fn with(name: &'static str, factory: Factory) -> H {
        let gate = Gate::new();
        let held = gate.clone();
        H::over(name, gate, move |params: &Params| factory(params, &held))
    }

    /// The net `build` builds, loaded as `name`, `gate` being the gate
    /// [`let_go`](H::let_go) opens.
    fn over(
        name: &'static str,
        gate: Gate,
        build: impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static,
    ) -> H {
        let nets = vec![NetEntry::new(name, build)];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            next: 0,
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
        lines.last().expect("an answer")["result"].clone()
    }

    /// Lets the `calls` held go, and feeds their returns.
    fn let_go(&mut self, calls: usize) -> Vec<Value> {
        let gate = self.gate.clone();
        self.let_go_at(&gate, calls)
    }

    /// Lets the `calls` held at `gate` go, and feeds their returns.
    fn let_go_at(&mut self, gate: &Gate, calls: usize) -> Vec<Value> {
        self.wakes.all_taken();
        gate.open();
        self.wakes.take(calls);
        settle(&mut self.owner, &self.wakes, Input::Returned, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }
}

/// `value` with each `launched_at` checked to be a time and masked.
fn timeless(mut value: Value) -> Value {
    match &mut value {
        Value::Object(fields) => {
            for (key, field) in fields.iter_mut() {
                if key == "launched_at" {
                    assert!(field.is_string(), "a time: {field}");
                    *field = json!("<time>");
                } else {
                    *field = timeless(field.take());
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                *item = timeless(item.take());
            }
        }
        _ => {}
    }
    value
}

/// A reader that joins while two firings of `Sort` fly reads from one state
/// each firing's id, launch and tokens, the parcel each took with its label
/// and the rate both read, marked with both; the rate as its place lists it,
/// marked the same; and `Hold`, held back by the earliest firing of `Sort`.
/// A page, a query and a single token mark the rate too. Once both land,
/// nothing is in flight, held or outranked.
#[test]
fn a_reader_that_joins_mid_flight_has_everything_from_one_state() {
    let mut h = H::loaded();
    let before = h.result("get_state", json!({}));
    let places = &before["marking"]["places"];
    let parcels: Vec<Value> = places["Receiving"]["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| token["id"].clone())
        .collect();
    let rate = places["Rates"]["tokens"][0]["id"].clone();
    assert!(
        places["Rates"]["tokens"][0].get("held_by").is_none(),
        "free before"
    );
    h.send("fire", json!({"transition": "Sort"}));
    h.send("fire", json!({"transition": "Sort"}));
    h.gate.arrivals(2);

    let state = timeless(h.result("get_state", json!({})));
    let both = json!([{"firing": 1, "transition": "Sort"}, {"firing": 2, "transition": "Sort"}]);
    let rate_held = json!({"arc": "rate", "place": "Rates", "does": "read", "id": rate,
                           "label": "1.5", "held_by": both});
    assert_eq!(
        state["transitions"]["Sort"]["in_flight"],
        json!([
            {"firing": 1, "launched_at": "<time>", "tokens": [
                {"arc": "parcel", "place": "Receiving", "does": "take", "id": parcels[0],
                 "label": "7"},
                rate_held]},
            {"firing": 2, "launched_at": "<time>", "tokens": [
                {"arc": "parcel", "place": "Receiving", "does": "take", "id": parcels[1],
                 "label": "9"},
                rate_held]},
        ])
    );
    assert_eq!(state["transitions"]["Hold"]["in_flight"], json!([]));
    assert_eq!(
        state["marking"]["places"]["Rates"]["tokens"],
        json!([{"id": rate, "label": "1.5", "held_by": both}])
    );
    assert_eq!(state["marking"]["places"]["Receiving"]["count"], 0, "taken");
    assert_eq!(
        state["transitions"]["Hold"]["outranked_by"],
        json!({"transition": "Sort", "priority": 2.0, "firing": 1}),
        "held back by Sort's earliest firing"
    );
    assert!(state["transitions"]["Sort"].get("outranked_by").is_none());

    let page = h.result("get_place_tokens", json!({"place": "Rates"}));
    assert_eq!(page["tokens"][0]["held_by"], both);
    let found = h.result("query", json!({"places": ["Rates"]}));
    assert_eq!(found["matches"][0]["token"]["held_by"], both);
    let token = h.result("get_token", json!({"id": rate}));
    assert_eq!(token["held_by"], both);

    let lines = h.let_go(2);
    assert_eq!(
        lines
            .iter()
            .filter(|line| line["method"] == "landed")
            .count(),
        2
    );
    let state = h.result("get_state", json!({}));
    assert_eq!(state["transitions"]["Sort"]["in_flight"], json!([]));
    assert!(
        state["marking"]["places"]["Rates"]["tokens"][0]
            .get("held_by")
            .is_none()
    );
    assert!(state["transitions"]["Hold"].get("outranked_by").is_none());
    assert_eq!(state["transitions"]["Hold"]["firable"], true);
}

/// A refusal is the library's words, passed on unchanged after what was
/// refused: a transition named by its name, no id beside it.
#[test]
fn a_refusal_is_passed_on_in_the_librarys_words() {
    let mut h = H::loaded();
    let lines = h.send("fire", json!({"transition": "Hold"}));
    let message = lines[0]["error"]["message"].as_str().expect("refused");
    assert_eq!(lines[0]["error"]["code"], "outranked");
    assert_eq!(
        message,
        "firing \"Hold\" by name is refused: transition \"Hold\" is outranked, since transition \
         \"Sort\", of priority 2, is firable; a priority holds the transitions of lower \
         priority in its net back"
    );
    h.send("switch_off", json!({"transition": "Hold"}));
    let lines = h.send("fire", json!({"transition": "Hold"}));
    assert_eq!(
        lines[0]["error"]["message"],
        "firing \"Hold\" by name is refused: transition \"Hold\" is not enabled: switched off"
    );
}

/// `Harbour`, a subnet place whose subnet has the port `Bay`, holding 5;
/// and `Look`, which reads the bay through the port, its transition
/// function held at `gate`.
fn harbour(_: &Params, gate: &Gate) -> Result<petritype::Net, LoadError> {
    let mut b = NetBuilder::new();
    let bay = b.place::<u32>("Bay");
    b.port(bay);
    b.serializable(bay);
    b.seed(bay, [5]);
    let dock = b.build()?;
    let mut b = NetBuilder::new();
    let harbour = b.subnet_place("Harbour", dock);
    let window = b.port_of::<u32>(harbour, "Bay");
    let gate = gate.clone();
    b.transition(
        "Look",
        (ReadArc::new(window).named("bay"),),
        (),
        move |_: &u32| gate.pass(),
    );
    Ok(b.build()?)
}

/// A token at a port that a firing of the net around reads is held from
/// that side in every answer that lists it: the port as the net around
/// lists it, and the subnet's own place, addressed by its nested id, in
/// its state, a page, a single token and a query. The holder is a firing
/// of the loaded net, so it carries no nested id.
#[test]
fn a_port_token_held_from_the_other_side_says_so_in_both_nets() {
    let mut h = H::with("harbour", harbour);
    let state = h.result("get_state", json!({}));
    let subnet = state["marking"]["places"]["Harbour"]["subnet"]["nested_id"].clone();
    assert!(subnet.is_string(), "{state}");
    h.send("fire", json!({"transition": "Look"}));
    h.gate.arrivals(1);

    let holder = json!([{"firing": 1, "transition": "Look"}]);
    let state = h.result("get_state", json!({}));
    let port = &state["marking"]["places"]["Harbour"]["ports"]["Bay"]["tokens"][0];
    assert_eq!(port["held_by"], holder, "as the net around lists it");
    let dock = h.result("get_state", json!({"nested_id": subnet}));
    assert_eq!(
        dock["marking"]["places"]["Bay"]["tokens"][0]["held_by"], holder,
        "as the subnet lists it"
    );
    let page = h.result(
        "get_place_tokens",
        json!({"place": "Bay", "nested_id": subnet}),
    );
    assert_eq!(page["tokens"][0]["held_by"], holder);
    let token = h.result("get_token", json!({"id": port["id"], "nested_id": subnet}));
    assert_eq!(token["held_by"], holder);
    let found = h.result("query", json!({"nested_id": subnet}));
    assert_eq!(found["matches"][0]["token"]["held_by"], holder);

    h.let_go(1);
    let dock = h.result("get_state", json!({"nested_id": subnet}));
    assert!(
        dock["marking"]["places"]["Bay"]["tokens"][0]
            .get("held_by")
            .is_none()
    );
}

/// The connection's filter hides a token in a firing's entry as it hides
/// it in its place: limited to `Receiving`, the firing lists the parcel it
/// took, judged where it was taken from, and not the rate it reads;
/// limited to `Rates`, the rate and not the parcel.
#[test]
fn the_connections_filter_covers_the_tokens_of_a_firing_in_flight() {
    let mut h = H::loaded();
    h.send("fire", json!({"transition": "Sort"}));
    h.gate.arrivals(1);
    let arcs = |h: &mut H| -> Vec<Value> {
        let state = h.result("get_state", json!({}));
        state["transitions"]["Sort"]["in_flight"][0]["tokens"]
            .as_array()
            .expect("a firing in flight")
            .iter()
            .map(|token| token["arc"].clone())
            .collect()
    };
    assert_eq!(arcs(&mut h), [json!("parcel"), json!("rate")]);
    h.result("set_filter", json!({"places": ["Receiving"]}));
    assert_eq!(arcs(&mut h), [json!("parcel")]);
    h.result("set_filter", json!({"places": ["Rates"]}));
    assert_eq!(arcs(&mut h), [json!("rate")]);
    h.let_go(1);
}

/// A bay: a bare net with the port `In`, empty, where a request may put a
/// number.
fn bay() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    b.serializable(inbox);
    b.port(inbox);
    Ok(b.build()?)
}

/// `Tower` and `Street` each hold a bay; `Watch` reads the tower's, up to
/// two firings in flight, and `Tow` takes the street's on to `Yard`, each
/// transition function held at `gate`. Declared exposed, so that a request
/// may write into the bays.
fn garage(_: &Params, gate: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let tower = b.place_nested::<Net>("Tower");
    let street = b.place_nested::<Net>("Street");
    let yard = b.place_nested::<Net>("Yard");
    b.seed(tower, [bay()?]);
    b.seed(street, [bay()?]);
    let watching = gate.clone();
    b.transition(
        "Watch",
        (ReadArc::new(tower).named("bay"),),
        (),
        move |_: &Net| watching.pass(),
    )
    .auto_concurrency(2);
    let towing = gate.clone();
    b.transition(
        "Tow",
        (TakeArc::new(street).named("bay"),),
        (yard.named("bay").passing_on("bay"),),
        move |bay: Lent<Net>| {
            towing.pass();
            (bay.pass_on(),)
        },
    );
    b.exposed();
    Ok(b.build()?)
}

/// A change addressed into a net a firing holds is refused with
/// `held_by_firing`, naming each firing that holds it, oldest first, and
/// nothing changes: by its nested id, or by a path through the token both
/// firings of `Watch` read; and by its nested id into the bay `Tow` took,
/// whose path names no net. A place the net does not have is told first.
/// A read and `set_filter` are served there, and a method that takes no
/// address refuses one first. Once the firings land, the inject is made.
#[test]
fn a_change_into_a_net_a_firing_holds_is_refused_naming_the_firings() {
    let mut h = H::with("garage", garage);
    let state = h.result("get_state", json!({}));
    let bay = |place: &str| state["marking"]["places"][place]["tokens"][0]["nets"][0].clone();
    let (tower, street) = (bay("Tower"), bay("Street"));
    let (towers, streets) = (
        tower["nested_id"].as_str().unwrap().to_owned(),
        street["nested_id"].as_str().unwrap().to_owned(),
    );
    for transition in ["Watch", "Watch", "Tow"] {
        h.send("fire", json!({ "transition": transition }));
    }
    h.gate.arrivals(3);

    let refused = |h: &mut H, address: (&str, &Value), place: &str| -> Value {
        let mut params = json!({"place": place, "token": 4});
        params[address.0] = address.1.clone();
        let lines = h.send("inject", params);
        assert_eq!(lines.len(), 1, "nothing is told: {lines:#?}");
        lines[0]["error"].clone()
    };
    // Each firing is a reason of its own.
    let second = "firing 2 of transition \"Watch\" of net \"garage\" reads the token that carries \
                  the net, until it lands";
    let watched = json!({"code": "held_by_firing", "message": format!(
        "an inject into the net with nested_id {towers} is refused: firing 1 of \"Watch\" holds it; \
         the change can be made once that firing has landed; also, {second}"
    ), "data": {"also": [{"code": "held_by_firing", "message": second}]}});
    assert_eq!(
        refused(&mut h, ("nested_id", &tower["nested_id"]), "In"),
        watched
    );
    assert_eq!(
        refused(&mut h, ("path", &tower["path"]), "In"),
        watched,
        "a path through a token read names the net"
    );
    assert_eq!(
        refused(&mut h, ("nested_id", &tower["nested_id"]), "Nowhere")["code"],
        "unknown_place",
        "a fault of its own is told before who holds the net"
    );
    assert_eq!(
        refused(&mut h, ("nested_id", &street["nested_id"]), "In"),
        json!({"code": "held_by_firing", "message": format!(
            "an inject into the net with nested_id {streets} is refused: firing 3 of \"Tow\" \
             holds it; the change can be made once that firing has landed"
        )})
    );
    assert_eq!(
        refused(&mut h, ("path", &street["path"]), "In")["code"],
        "unknown_net",
        "a path through a token taken names no net"
    );
    let lines = h.send("fire", json!({"nested_id": towers}));
    assert_eq!(
        lines[0]["error"]["code"], "invalid_params",
        "fire takes no address"
    );
    let filtered = h.send("set_filter", json!({"places": ["In"], "nested_id": towers}));
    assert!(filtered[0].get("result").is_some(), "{filtered:#?}");
    let held = h.result("get_state", json!({"nested_id": towers}));
    assert_eq!(
        held["marking"]["places"]["In"]["count"], 0,
        "nothing changed"
    );
    assert_eq!(
        held["held_by"],
        json!([{"firing": 1, "transition": "Watch"}, {"firing": 2, "transition": "Watch"}])
    );

    h.let_go(3);
    let lines = h.send(
        "inject",
        json!({"place": "In", "token": 4, "nested_id": towers}),
    );
    assert_eq!(
        lines.last().unwrap()["result"]["status"],
        "injected",
        "{lines:#?}"
    );
}

/// `Parcels` and `Labels`: `Sort` takes a parcel and a label, up to two
/// firings in flight; the transition function of the one that takes 7 waits
/// at `first` and lands, and the function of the one that takes 9 waits at
/// `second` and fails.
fn sorter(first: &Gate, second: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let parcels = b.place::<u32>("Parcels");
    let labels = b.place::<String>("Labels");
    let sorted = b.place::<u32>("Sorted");
    b.seed(parcels, [7, 9]);
    b.seed(labels, ["A".to_owned(), "B".to_owned()]);
    let (first, second) = (first.clone(), second.clone());
    b.transition(
        "Sort",
        (
            TakeArc::new(parcels).named("parcel"),
            TakeArc::new(labels).named("label"),
        ),
        (sorted.named("sorted").passing_on("parcel"),),
        move |parcel: Lent<u32>, _: Lent<String>| -> Result<(PassOn<u32>,), Refused> {
            if *parcel == 7 {
                first.pass();
                Ok((parcel.pass_on(),))
            } else {
                second.pass();
                Err(Refused)
            }
        },
    )
    .auto_concurrency(2);
    Ok(b.build()?)
}

#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// With the connection's filter set and two firings in flight, the first
/// lands and then the second fails: the reader is told of every token the
/// failure puts back that the filter lets it see, the parcel and not the
/// label, though another firing landed while it flew.
#[test]
fn a_failure_after_another_landing_tells_what_it_put_back_through_the_filter() {
    let (first, second) = (Gate::new(), Gate::new());
    let (landing, failing) = (first.clone(), second.clone());
    let mut h = H::over("sorter", first, move |_: &Params| {
        sorter(&landing, &failing)
    });
    let state = h.result("get_state", json!({}));
    let nine = state["marking"]["places"]["Parcels"]["tokens"][1]["id"].clone();
    assert_eq!(
        state["marking"]["places"]["Parcels"]["tokens"][1]["label"],
        "9"
    );
    h.result("set_filter", json!({"places": ["Parcels"]}));
    h.send("fire", json!({"transition": "Sort"}));
    h.send("fire", json!({"transition": "Sort"}));
    h.gate.arrivals(1);
    second.arrivals(1);

    let lines = h.let_go(1);
    assert_eq!(
        lines
            .iter()
            .filter(|line| line["method"] == "landed")
            .count(),
        1,
        "{lines:#?}"
    );
    let lines = h.let_go_at(&second, 1);
    let failed = lines
        .iter()
        .find(|line| line["method"] == "failed")
        .unwrap_or_else(|| panic!("no failed in {lines:#?}"));
    assert_eq!(
        failed["params"]["put_back"],
        json!([{"arc": "parcel", "place": "Parcels", "id": nine}])
    );
    let page = h.result("get_place_tokens", json!({"place": "Parcels"}));
    assert_eq!(page["tokens"][0]["id"], nine, "shown again, as it was told");
}

/// `Dock`, a subnet place whose subnet has the port `Lot`, holding a bay;
/// `Look` reads the lot through the port, its transition function held at
/// `gate`. Both nets are declared exposed.
fn dock(_: &Params, gate: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let lot = b.place_nested::<Net>("Lot");
    b.port(lot);
    b.seed(lot, [bay()?]);
    b.exposed();
    let pier = b.build()?;
    let mut b = NetBuilder::new();
    let dock = b.subnet_place("Dock", pier);
    let window = b.port_of::<Net>(dock, "Lot");
    let gate = gate.clone();
    b.transition(
        "Look",
        (ReadArc::new(window).named("lot"),),
        (),
        move |_: &Net| gate.pass(),
    );
    b.exposed();
    Ok(b.build()?)
}

/// A net carried by a token at a subnet's port, which a firing of the net
/// around reads through the port, is held by that firing: an inject into
/// it is refused, naming the firing, and made once it has landed.
#[test]
fn a_net_read_at_a_port_by_the_net_around_takes_no_inject() {
    let mut h = H::with("dock", dock);
    let state = h.result("get_state", json!({}));
    let lot = &state["marking"]["places"]["Dock"]["ports"]["Lot"]["tokens"][0]["nets"][0];
    let bay = lot["nested_id"].as_str().expect("a nested id").to_owned();
    h.send("fire", json!({"transition": "Look"}));
    h.gate.arrivals(1);
    let inject = json!({"place": "In", "token": 4, "nested_id": bay});
    let lines = h.send("inject", inject.clone());
    // The firing holds the subnet at its port too.
    let at_the_port = "the subnet of place \"Dock\", which it is inside, is held still while \
                       firing 1 of transition \"Look\", which has an arc on one of its ports, is in \
                       flight";
    assert_eq!(
        lines[0]["error"],
        json!({"code": "held_by_firing", "message": format!(
            "an inject into the net with nested_id {bay} is refused: firing 1 of \"Look\" holds \
             it; the change can be made once that firing has landed; also, {at_the_port}"
        ), "data": {"also": [{"code": "held_by_firing", "message": at_the_port}]}})
    );
    h.let_go(1);
    let lines = h.send("inject", inject);
    assert_eq!(
        lines.last().unwrap()["result"]["status"],
        "injected",
        "{lines:#?}"
    );
}

/// An owner over `nets` loaded with `net` on a simulated clock that stands
/// still, and the lines of each request sent to it, every transition
/// function's return followed.
struct Still {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl Still {
    fn loaded(nets: Vec<NetEntry>, net: &str) -> Still {
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut still = Still {
            owner,
            wakes,
            next: 0,
        };
        let load = still.send(
            "load",
            json!({"net": net, "threads": 4,
                   "clock": {"kind": "simulated", "start": "2026-12-14T08:00:00.000Z"}}),
        );
        assert_eq!(load.last().unwrap()["result"]["status"], "loaded");
        still
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let input = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, input, true)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }
}

/// The methods of `lines`, an answer as `result`.
fn methods(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .map(|line| line["method"].as_str().unwrap_or("result"))
        .collect()
}

/// A `landed` tells each token it placed with the label it had when it
/// landed: the workshop's `Polish` lands a pot on the shelf at its second
/// try, and the step that lands it reserves `Pack` on that pot, so the pot
/// is on no shelf by the time the step's lines are written. Its label is
/// the one its `added` told.
#[test]
fn landed_tells_the_label_of_a_token_the_same_call_takes_again() {
    let pool = nets::executor::Pool::new(1);
    let mut h = Still::loaded(nets::workshop_registry(&pool.steps()), "workshop");
    let added = h.send("inject", json!({"place": "Rough", "token": "Bowl"}))[0]["params"].clone();
    assert_eq!(added["label"], "\"Bowl\"");
    h.send("fire", json!({"transition": "Polish"}));
    h.send("advance", json!({}));
    let lines = h.send("step", json!({}));
    assert_eq!(
        methods(&lines),
        ["try_launched", "landed", "reserved", "result"]
    );
    assert_eq!(
        lines[1]["params"]["produced"],
        json!([{"arc": "pot", "place": "Shelf", "id": added["id"], "label": "\"Bowl\""}])
    );
    assert_eq!(
        lines[2]["params"]["tokens"][0]["id"], added["id"],
        "Pack took the pot in the same step"
    );
}

/// What a first coat fails with.
#[derive(Debug)]
struct Streaky;

impl std::fmt::Display for Streaky {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the pot needs another coat")
    }
}

impl std::error::Error for Streaky {}

/// `Rough -Polish-> Shelf -Pack-> Crate`, as the workshop's: `Polish`
/// inline, of 2 tries, failing the first coat of every pot; `Pack` inline
/// and waiting for its launch. A pot on the shelf is filled blue and keyed
/// by its name. Declared exposed.
fn glazing(params: &Params) -> Result<Net, LoadError> {
    glazing_with(params, true)
}

/// [`glazing`], `Pack` waiting for its launch where `waits` and launched as
/// it is chosen otherwise.
fn glazing_with(_: &Params, waits: bool) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let rough = b.place::<String>("Rough");
    let shelf = b.place::<String>("Shelf");
    let crated = b.place::<String>("Crate");
    for place in [rough, shelf, crated] {
        b.serializable(place);
    }
    b.key(shelf, "name", |pot: &String| pot.clone());
    b.style(shelf, |_: &String| {
        Style::default().with_fill(Rgb(0, 0, 0xff))
    });
    let mut pack = b.transition(
        "Pack",
        (TakeArc::new(shelf).named("pot"),),
        (crated.named("pot").passing_on("pot"),),
        |pot: Lent<String>| (pot.pass_on(),),
    );
    pack.inline();
    if waits {
        pack.waits_for_launch();
    }
    let coated: Arc<Mutex<Vec<String>>> = Arc::default();
    b.transition(
        "Polish",
        (TakeArc::new(rough).named("pot"),),
        (shelf.named("pot").passing_on("pot"),),
        move |pot: Lent<String>| {
            let mut coated = coated.lock().unwrap();
            if !coated.contains(&*pot) {
                coated.push((*pot).clone());
                return Err(Streaky);
            }
            Ok((pot.pass_on(),))
        },
    )
    .inline()
    .tries(2);
    b.exposed();
    Ok(b.build()?)
}

/// As the workshop's pot, a pot whose place keys it and fills it: its
/// `landed` tells both as they were when it landed, though `Pack` took it
/// in the same step.
#[test]
fn landed_tells_the_fill_and_keys_of_a_token_the_same_call_takes_again() {
    let mut h = Still::loaded(vec![NetEntry::new("glazing", glazing)], "glazing");
    let added = h.send("inject", json!({"place": "Rough", "token": "Bowl"}))[0]["params"].clone();
    h.send("fire", json!({"transition": "Polish"}));
    h.send("advance", json!({}));
    let lines = h.send("step", json!({}));
    assert_eq!(
        methods(&lines),
        ["try_launched", "landed", "reserved", "result"]
    );
    assert_eq!(
        lines[1]["params"]["produced"],
        json!([{"arc": "pot", "place": "Shelf", "id": added["id"], "label": added["label"],
                "fill": "#0000ff", "keys": {"name": "Bowl"}}])
    );
}

/// The connection's filter judges a token as it was at its event, not as
/// the net stands when the line is written: the pot `Polish` lands on the
/// shelf, which the same step takes again, reserved by `Pack` or launched
/// and landed by it, is in the `landed` and in `Pack`'s first line under a
/// filter that keeps every pot, and in neither under one that keeps no
/// bowl.
#[test]
fn a_filter_judges_a_token_the_same_call_takes_again_as_it_was_at_its_event() {
    let keep_all = json!({"places": ["Rough", "Shelf", "Crate"]});
    let keep_jugs = json!({"filter": {"function": "equal", "key": "name", "value": "Jug"},
                           "places": ["Shelf"]});
    for (waits, taking) in [(true, "reserved"), (false, "launched")] {
        for (filter, shown) in [(&keep_all, true), (&keep_jugs, false)] {
            let entry = NetEntry::new("glazing", move |params: &Params| {
                glazing_with(params, waits)
            });
            let mut h = Still::loaded(vec![entry], "glazing");
            h.send("set_filter", filter.clone());
            let bowl = h
                .send("inject", json!({"place": "Rough", "token": "Bowl"}))
                .last()
                .unwrap()["result"]["id"]
                .clone();
            h.send("fire", json!({"transition": "Polish"}));
            h.send("advance", json!({}));
            let lines = h.send("step", json!({}));
            let polished = lines
                .iter()
                .find(|line| line["method"] == "landed" && line["params"]["transition"] == "Polish")
                .unwrap_or_else(|| panic!("{lines:#?}"));
            let took = lines
                .iter()
                .find(|line| line["method"] == taking && line["params"]["transition"] == "Pack")
                .unwrap_or_else(|| panic!("{lines:#?}"));
            let ids = |tokens: &Value| -> Vec<Value> {
                tokens
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|token| token["id"].clone())
                    .collect()
            };
            let expected = if shown {
                vec![bowl.clone()]
            } else {
                Vec::new()
            };
            assert_eq!(
                (
                    ids(&polished["params"]["produced"]),
                    ids(&took["params"]["tokens"])
                ),
                (expected.clone(), expected),
                "Pack waits: {waits}, filter {filter}: {lines:#?}"
            );
        }
    }
}

/// What the first try of `Load` fails with.
#[derive(Debug)]
struct Slipped;

impl std::fmt::Display for Slipped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the first load slips")
    }
}

impl std::error::Error for Slipped {}

/// `Crates` holds a crate, a net whose port `Hold` holds numbers. `Load`
/// takes the crate, inline, of 2 tries, its first slipping, puts 8 into
/// its hold through its reach and passes it on to `Dock`; `Ship` takes it
/// from there, waiting for its launch. Declared exposed.
fn loading(_: &Params) -> Result<Net, LoadError> {
    let mut inside = NetBuilder::new();
    let hold = inside.place::<u32>("Hold");
    inside.serializable(hold);
    inside.port(hold);
    let crate_net = inside.build()?;
    let mut b = NetBuilder::new();
    let crates = b.place_nested::<Net>("Crates");
    let dock = b.place_nested::<Net>("Dock");
    b.seed(crates, [crate_net]);
    let slipped = Arc::new(AtomicBool::new(false));
    b.transition(
        "Load",
        (TakeArc::new(crates)
            .reaching([Reach::new("Hold")])
            .named("crate"),),
        (dock.named("crate").passing_on("crate"),),
        move |carried: Lent<Net>| {
            if !slipped.swap(true, Ordering::SeqCst) {
                return Err(Slipped);
            }
            let hold = carried
                .place_ref::<u32>("Hold")
                .expect("a crate has a hold");
            carried.net().put(hold, 8).expect("the hold takes the load");
            Ok((carried.pass_on(),))
        },
    )
    .inline()
    .tries(2);
    b.transition(
        "Ship",
        (TakeArc::new(dock).named("crate"),),
        (),
        |_: Lent<Net>| (),
    )
    .waits_for_launch();
    b.exposed();
    Ok(b.build()?)
}

/// A transition function's write into the net its token carries is told
/// with the label of the token it put, and its `landed` with the label the
/// carrier had as it landed, though the step that lands `Load` reserves
/// `Ship` on the crate at once, which holds the crate and its net from then
/// on.
#[test]
fn a_write_into_a_carried_net_tells_its_label_though_the_same_call_takes_the_carrier() {
    let mut h = Still::loaded(vec![NetEntry::new("loading", loading)], "loading");
    h.send("fire", json!({"transition": "Load"}));
    h.send("advance", json!({}));
    let lines = h.send("step", json!({}));
    let added: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "nested" && line["params"]["event"]["method"] == "added")
        .map(|line| &line["params"]["event"]["params"])
        .collect();
    assert_eq!(added.len(), 1, "{lines:#?}");
    assert_eq!(
        (&added[0]["place"], &added[0]["label"]),
        (&json!("Hold"), &json!("8"))
    );
    let told: Vec<&str> = methods(&lines)
        .into_iter()
        .filter(|method| *method != "nested")
        .collect();
    assert_eq!(told, ["try_launched", "landed", "reserved", "result"]);
    let landed = lines
        .iter()
        .find(|line| line["method"] == "landed")
        .unwrap();
    let crate_label = landed["params"]["produced"][0]["label"].as_str().unwrap();
    assert!(
        crate_label.contains("Hold"),
        "the crate as it landed: {lines:#?}"
    );
}

/// The nested id of the net the crate in `Crates` carries.
fn crate_id(h: &mut Still) -> Value {
    let state = h.send("get_state", json!({}));
    state[0]["result"]["marking"]["places"]["Crates"]["tokens"][0]["nets"][0]["nested_id"].clone()
}

/// A filter on the crate's own net judges what a transition function wrote
/// into it as it was at the write: the 8 `Load` puts into the hold is told
/// `added`, not hidden, though the step that lands `Load` reserves `Ship`
/// on the crate, which holds the crate and its net from then on.
#[test]
fn a_filter_judges_a_write_into_a_carried_net_as_it_was_though_the_same_call_takes_the_carrier() {
    let mut h = Still::loaded(vec![NetEntry::new("loading", loading)], "loading");
    let crate_net = crate_id(&mut h);
    let set = h.send(
        "set_filter",
        json!({"places": ["Hold"], "nested_id": crate_net}),
    );
    assert!(set[0].get("result").is_some(), "{set:#?}");
    h.send("fire", json!({"transition": "Load"}));
    h.send("advance", json!({}));
    let lines = h.send("step", json!({}));
    let inside: Vec<(&Value, &Value)> = lines
        .iter()
        .filter(|line| line["method"] == "nested" && line["params"]["nested_id"] == crate_net)
        .map(|line| {
            (
                &line["params"]["event"]["method"],
                &line["params"]["event"]["params"]["label"],
            )
        })
        .filter(|(method, _)| *method != "held")
        .collect();
    assert_eq!(inside, [(&json!("added"), &json!("8"))], "{lines:#?}");
}

/// A landing that passes a carrier on lets go of the net it carries, and
/// says so where the carrier then stood, `held_by` empty, before the
/// `reserved` of `Ship`, which the same step makes on the carrier: in the
/// order the Python runner tells it.
#[test]
fn a_net_let_go_by_a_landing_is_told_unheld_though_the_same_call_takes_its_carrier() {
    let mut h = Still::loaded(vec![NetEntry::new("loading", loading)], "loading");
    let crate_net = crate_id(&mut h);
    h.send("fire", json!({"transition": "Load"}));
    h.send("advance", json!({}));
    let lines = h.send("step", json!({}));
    let told: Vec<(String, Value, Value)> = lines
        .iter()
        .map(|line| match line["method"].as_str() {
            Some("nested") => {
                assert_eq!(line["params"]["nested_id"], crate_net);
                let event = &line["params"]["event"];
                (
                    format!("nested {}", event["method"].as_str().unwrap()),
                    line["params"]["path"][0]["place"].clone(),
                    event["params"]["held_by"].clone(),
                )
            }
            Some(method) => (method.to_owned(), Value::Null, Value::Null),
            None => ("result".to_owned(), Value::Null, Value::Null),
        })
        .collect();
    let load = json!([{"firing": 1, "transition": "Load"}]);
    let ship = json!([{"firing": 2, "transition": "Ship", "reserved": true}]);
    let expected: Vec<(String, Value, Value)> = vec![
        ("try_launched".into(), Value::Null, Value::Null),
        ("nested held".into(), json!("Crates"), load),
        ("nested added".into(), json!("Dock"), Value::Null),
        ("landed".into(), Value::Null, Value::Null),
        ("nested held".into(), json!("Dock"), json!([])),
        ("reserved".into(), Value::Null, Value::Null),
        ("nested held".into(), json!("Dock"), ship),
        ("result".into(), Value::Null, Value::Null),
    ];
    assert_eq!(told, expected, "{lines:#?}");
}
