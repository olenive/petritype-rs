//! What the wire tells of the firings in flight, read by a reader that joins
//! while they fly (PROTOCOL.md §5.2, §5.3): from one `get_state` it has
//! every firing's id, its launch and its tokens, taken and read, every token
//! a firing holds, and what outranks a transition; every token entry, in a
//! place's page, a query's match and a single token alike, says which
//! firings hold it; and a refusal is passed on in the library's words. A
//! `launched` carries the launch's time, which the log starts the firing
//! at; a change addressed into a net a firing holds is refused, naming the
//! firings; and the tokens a failure puts back are told through the
//! connection's filter whatever landed meanwhile.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{Lent, Net, NetBuilder, PassOn, ReadArc, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(1_791_020_102_413)
}

/// `Receiving -Sort-> Sorted` at priority 2, `Sort` reading the rate in
/// `Rates`, up to two firings of it in flight, each body held at `gate`;
/// and `Hold`, at 0, taking from `Lows`.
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
        (sorted.named("sorted"),),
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

/// What builds a net here, its bodies held at the gate it is handed.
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
        settle(&mut self.owner, &self.wakes, input, now(), false)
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

    /// Lets the `bodies` held go, and feeds their returns.
    fn let_go(&mut self, bodies: usize) -> Vec<Value> {
        let gate = self.gate.clone();
        self.let_go_at(&gate, bodies)
    }

    /// Lets the `bodies` held at `gate` go, and feeds their returns.
    fn let_go_at(&mut self, gate: &Gate, bodies: usize) -> Vec<Value> {
        self.wakes.forget();
        gate.open();
        self.wakes.take(bodies);
        settle(&mut self.owner, &self.wakes, Input::Returned, now(), false)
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
        "firing \"Hold\" by name is refused: transition \"Hold\" is outranked: transition \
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
/// and `Look`, which reads the bay through the port, its body held at
/// `gate`.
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
/// body held at `gate`. Declared exposed, so that a request may write into
/// the bays.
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
        (yard.named("bay"),),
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
/// whose path names no net. It is refused before its place is looked for.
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
    let watched = json!({"code": "held_by_firing", "message": format!(
        "an inject into the net with nested_id {towers} is refused: firing 1 of \"Watch\" and \
         firing 2 of \"Watch\" hold it; the change can be made once those firings have landed"
    )});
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
        refused(&mut h, ("nested_id", &tower["nested_id"]), "Nowhere"),
        watched,
        "refused before its place is looked for"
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
/// firings in flight; the body of the one that takes 7 waits at `first` and
/// lands, and the body of the one that takes 9 waits at `second` and fails.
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
        (sorted.named("sorted"),),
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
/// `Look` reads the lot through the port, its body held at `gate`. Both
/// nets are declared exposed.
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
    assert_eq!(
        lines[0]["error"],
        json!({"code": "held_by_firing", "message": format!(
            "an inject into the net with nested_id {bay} is refused: firing 1 of \"Look\" holds \
             it; the change can be made once that firing has landed"
        )})
    );
    h.let_go(1);
    let lines = h.send("inject", inject);
    assert_eq!(
        lines.last().unwrap()["result"]["status"],
        "injected",
        "{lines:#?}"
    );
}
