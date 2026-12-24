//! An `inject` into a net a firing holds, or at a port of a subnet one holds
//! there, tells what else is wrong with it first (PROTOCOL.md §3, §12.3):
//! `invalid_params`, `unknown_place` and `not_serializable` alone, then
//! `invalid_token`, `encapsulated_net` and `place_full`, which
//! `held_by_firing` follows in `data.also`. Each key of the token is asked
//! once, as for any `inject`, and a refusal leaves everything as it was, the
//! firing included.
//!
//! The first table's codes are the Python runner's answers to the same
//! requests, on the same net.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, PassOn, ReadArc, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

/// A type with no JSON form.
#[derive(Clone, Debug)]
struct Odd;

/// The tokens the key functions were asked about.
type Asked = Arc<Mutex<Vec<i64>>>;

/// A net whose place `port`, a port, is full; `Back`, no port, keyed as it
/// is; `Odd`, whose tokens have no JSON form; and `Free`, a port with room.
/// The key of a token of 14 panics.
fn inner(port: &str, exposed: bool, asked: &Asked) -> Net {
    let mut b = NetBuilder::new();
    let place = b.place::<i64>(port);
    let back = b.place::<i64>("Back");
    b.place::<Odd>("Odd");
    let free = b.place::<i64>("Free");
    b.port(place);
    b.port(free);
    b.capacity(place, 1);
    b.seed(place, [1]);
    for keyed in [place, back] {
        let asked = Arc::clone(asked);
        b.key(keyed, "size", move |token: &i64| {
            asked.lock().unwrap().push(*token);
            assert!(*token != 14, "no scales");
            *token
        });
    }
    for named in [place, back, free] {
        b.serializable(named);
    }
    if exposed {
        b.exposed();
    }
    let mut net = b.build().expect("a net");
    net.check_kept_answers(false);
    net
}

/// `Yard`, which holds a crate, and the subnet `Level`. `Look` reads the
/// crate and `Enter` the token at the port `Lobby`, each reserved once
/// fired; `Haul` takes the crate, its function held at the gate.
fn yard(exposed: bool, inside_exposed: bool, gate: &Gate, asked: &Asked) -> Net {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [inner("Note", inside_exposed, asked)]);
    let level = b.subnet_place("Level", inner("Lobby", inside_exposed, asked));
    let lobby = b.port_of::<i64>(level, "Lobby");
    let seen = b.place::<i64>("Seen");
    b.transition(
        "Look",
        (ReadArc::new(yard).named("net"),),
        (seen.named("y"),),
        |_: &Net| (1,),
    )
    .waits_for_launch();
    b.transition(
        "Enter",
        (ReadArc::new(lobby).named("key"),),
        (seen.named("y"),),
        |_: &i64| (1,),
    )
    .waits_for_launch();
    let held = gate.clone();
    b.transition(
        "Haul",
        (TakeArc::new(yard).reaching(["Free"]).named("net"),),
        (yard.named("back").passing_on("net"),),
        move |net: Lent<Net>| -> (PassOn<Net>,) {
            held.pass();
            (net.pass_on(),)
        },
    );
    if exposed {
        b.exposed();
    }
    let mut net = b.build().expect("a yard");
    net.check_kept_answers(false);
    net
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    asked: Asked,
}

impl H {
    fn new(exposed: bool, inside_exposed: bool) -> H {
        let (gate, asked) = (Gate::new(), Asked::default());
        let nets = vec![NetEntry::new("yard", {
            let (gate, asked) = (gate.clone(), Arc::clone(&asked));
            move |_| Ok(yard(exposed, inside_exposed, &gate, &asked))
        })];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            asked,
        };
        let loaded = h.ask("load", json!({"net": "yard"}));
        assert!(loaded.get("result").is_some(), "{loaded}");
        h
    }

    fn input(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("a JSON line")),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.input(Input::Request(Request {
            id: "1".into(),
            method: method.into(),
            params,
        }))
        .into_iter()
        .find(|line| line.get("id").is_some())
        .expect("an answer")
    }

    /// The answer's code, `None` for a result, and what the keys were asked.
    fn inject(&mut self, params: &Value) -> (Option<String>, Vec<i64>, Value) {
        self.asked.lock().unwrap().clear();
        let answer = self.ask("inject", params.clone());
        let code = answer["error"]["code"].as_str().map(str::to_owned);
        let asked = std::mem::take(&mut *self.asked.lock().unwrap());
        (code, asked, answer)
    }

    /// The marking and the stamp of the net `id`.
    fn marked(&mut self, id: &Value) -> [Value; 2] {
        let state = self.ask("get_state", json!({"nested_id": id}));
        ["marking", "marking_stamp"].map(|field| state["result"][field].clone())
    }

    /// The nested ids of the crate and of the subnet.
    fn ids(&mut self) -> (Value, Value) {
        let state = self.ask("get_state", json!({}));
        let places = &state["result"]["marking"]["places"];
        (
            places["Yard"]["tokens"][0]["nets"][0]["nested_id"].clone(),
            places["Level"]["subnet"]["nested_id"].clone(),
        )
    }
}

/// `params` addressed to the net `id`.
fn to(mut params: Value, id: &Value) -> Value {
    params["nested_id"] = id.clone();
    params
}

const HELD: &str = "held_by_firing";
const CLOSED: &str = "encapsulated_net";

/// The codes of an answer: its own, then each of `data.also`; none for a
/// result.
fn codes(answer: &Value) -> Vec<&str> {
    let error = &answer["error"];
    let also = error["data"]["also"].as_array();
    let also = also.into_iter().flatten().map(|each| &each["code"]);
    std::iter::once(&error["code"])
        .chain(also)
        .filter_map(Value::as_str)
        .collect()
}

#[test]
fn every_other_fault_of_an_inject_into_a_held_net_comes_first() {
    const UNREAD: &str = "invalid_token";
    const FULL: &str = "place_full";
    for (exposed, inside_exposed) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut h = H::new(exposed, inside_exposed);
        let (crated, level) = h.ids();
        for transition in ["Look", "Enter"] {
            let fired = h.ask("fire", json!({"transition": transition}));
            assert!(fired.get("result").is_some(), "{fired}");
        }
        // What the definitions shut: a place that is no port, and an
        // encapsulated net around.
        let shut = |no_port: bool, around: bool| {
            [no_port && !inside_exposed, around && !exposed]
                .into_iter()
                .filter_map(|shut| shut.then_some(CLOSED))
        };
        let told = |given: Option<&'static str>, no_port: bool, full: bool| -> Vec<&str> {
            given
                .into_iter()
                .chain(shut(no_port, true))
                .chain(full.then_some(FULL))
                .chain([HELD])
                .collect()
        };
        for (id, port) in [(&crated, "Note"), (&level, "Lobby")] {
            let before = h.marked(id);
            for (params, codes_told, asked) in [
                (
                    json!({"place": "Nowhere", "token": 2}),
                    vec!["unknown_place"],
                    &[][..],
                ),
                (json!({"token": 2}), vec!["invalid_params"], &[]),
                (json!({"place": port}), vec!["invalid_params"], &[]),
                (
                    json!({"place": "Odd", "token": 2}),
                    vec!["not_serializable"],
                    &[],
                ),
                (
                    json!({"place": port, "token": "x"}),
                    told(Some(UNREAD), false, true),
                    &[],
                ),
                (
                    json!({"place": port, "token": 14}),
                    told(Some(UNREAD), false, true),
                    &[14],
                ),
                (
                    json!({"place": "Back", "token": 14}),
                    told(Some(UNREAD), true, false),
                    &[14],
                ),
                (
                    json!({"place": "Back", "token": 2}),
                    told(None, true, false),
                    &[2],
                ),
                (
                    json!({"place": port, "token": 2}),
                    told(None, false, true),
                    &[2],
                ),
                (
                    json!({"place": "Free", "token": 2}),
                    told(None, false, false),
                    &[],
                ),
            ] {
                let case = format!("exposed {exposed}, inside {inside_exposed}: {port} {params}");
                let (_, keys, answer) = h.inject(&to(params, id));
                assert_eq!(codes(&answer), codes_told, "{case}: {answer}");
                assert_eq!(keys, asked, "{case}");
                assert_eq!(
                    answer["error"]["data"].is_null(),
                    codes_told.len() == 1,
                    "{case}: no data where there is one reason"
                );
            }
            assert_eq!(h.marked(id), before, "nothing changes");
        }
        // At the port, from the net around it, whose own rule judges it.
        let told = |given: Option<&'static str>, full: bool| -> Vec<&str> {
            given
                .into_iter()
                .chain((!exposed).then_some(CLOSED))
                .chain(full.then_some(FULL))
                .chain([HELD])
                .collect()
        };
        for (params, codes_told, asked) in [
            (
                json!({"port": "Lobby", "token": "x"}),
                told(Some(UNREAD), true),
                &[][..],
            ),
            (
                json!({"port": "Lobby", "token": 14}),
                told(Some(UNREAD), true),
                &[14],
            ),
            (json!({"port": "Lobby", "token": 2}), told(None, true), &[2]),
            (json!({"port": "Free", "token": 2}), told(None, false), &[]),
            (
                json!({"port": "No", "token": 2}),
                vec!["unknown_place"],
                &[],
            ),
            (json!({"token": 2}), vec!["invalid_params"], &[]),
        ] {
            let mut params = params;
            params["place"] = "Level".into();
            let case = format!("exposed {exposed}, inside {inside_exposed}: {params}");
            let (_, keys, answer) = h.inject(&params);
            assert_eq!(codes(&answer), codes_told, "{case}: {answer}");
            assert_eq!(keys, asked, "{case}");
        }
    }
}

/// A refusal reads as it does where nothing holds the net, with the hold
/// after it; what does not exist is told alone in both.
#[test]
fn a_fault_is_told_in_the_words_it_has_where_nothing_holds_the_net() {
    for exposed in [true, false] {
        let mut h = H::new(exposed, false);
        let (crated, level) = h.ids();
        let requests: Vec<Value> = [&crated, &level]
            .iter()
            .flat_map(|id| {
                [
                    json!({"place": "Nowhere", "token": 2}),
                    json!({"place": "Odd", "token": 2}),
                    json!({"place": "Back", "token": "x"}),
                    json!({"place": "Back", "token": 14}),
                    json!({"place": "Back", "token": 2}),
                ]
                .map(|params| to(params, id))
            })
            .collect();
        let free: Vec<Value> = requests.iter().map(|asked| h.inject(asked).2).collect();
        for transition in ["Look", "Enter"] {
            let fired = h.ask("fire", json!({"transition": transition}));
            assert!(fired.get("result").is_some(), "{fired}");
        }
        for (request, before) in requests.iter().zip(free) {
            assert!(before.get("error").is_some(), "{before}");
            let held = h.inject(request).2;
            if request["place"] != "Back" {
                assert_eq!(held, before, "{request}");
                continue;
            }
            let also = held["error"]["data"]["also"].as_array().expect("others");
            let (hold, others) = also.split_last().expect("the hold");
            assert_eq!(hold["code"], HELD, "{held}");
            let before_also = before["error"]["data"]["also"].as_array();
            assert_eq!(others, before_also.map_or(&[][..], Vec::as_slice));
            let words = before["error"]["message"].as_str().expect("words");
            assert_eq!(
                held["error"]["message"],
                format!(
                    "{}; also, {}",
                    words.trim_end_matches('.'),
                    hold["message"].as_str().expect("words")
                )
            );
        }
    }
}

/// A firing whose function runs with the net it took is told nothing of an
/// `inject` refused there, for whichever reason, and lands.
#[test]
fn a_refused_inject_leaves_the_firing_that_holds_the_net_alone() {
    let mut h = H::new(true, false);
    let (crated, _) = h.ids();
    h.ask("fire", json!({"transition": "Haul"}));
    h.gate.arrivals(1);
    for (params, code) in [
        (json!({"place": "Back", "token": 2}), CLOSED),
        (json!({"place": "Free", "token": 2}), HELD),
        (json!({"place": "Note", "token": 14}), "invalid_token"),
    ] {
        let (found, _, answer) = h.inject(&to(params, &crated));
        assert_eq!(found.as_deref(), Some(code), "{answer}");
    }
    h.gate.open();
    h.wakes.take(1);
    let lines = h.input(Input::Returned);
    let ends: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "landed" || line["method"] == "failed")
        .map(|line| &line["method"])
        .collect();
    assert_eq!(ends, ["landed"], "{lines:#?}");
}
