//! A subnet that the abandoned function of a firing still reads whole, on the wire
//! (`rules/nets-inside-nets.md` 5, PROTOCOL.md §5.3, §7.2 and §12.3): its state carries
//! `held_by`, a `held` line follows the failure and another the function's return, and a
//! change there is refused as `held_by_firing`, naming the function.

use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, ReadArc, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params, StatusCell};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

const MINUTE: Duration = Duration::from_secs(60);

/// A hold with a crate to stow, in a harbour whose `Sail` reads it whole at `gate`, and
/// whose `Load` puts a crate into it.
fn harbour(tries: u32, gate: &Gate, source: &ManualTime) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let hatch = b.place::<String>("Hatch");
    let crates = b.place::<String>("Crates");
    b.port(hatch);
    b.serializable(hatch);
    b.serializable(crates);
    b.seed(hatch, ["tea".to_owned()]);
    b.transition(
        "Stow",
        (TakeArc::new(hatch).named("crate"),),
        (crates.named("crates").passing_on("crate"),),
        |one: Lent<String>| (one.pass_on(),),
    )
    .inline();
    let hold = b.build().unwrap();
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(source.clone()));
    let hold = b.subnet_place("Hold", hold);
    let hatch = b.port_of::<String>(hold, "Hatch");
    let orders = b.place::<u32>("Orders");
    let lorry = b.place::<String>("Lorry");
    b.serializable(orders);
    b.serializable(lorry);
    b.seed(orders, [1]);
    b.seed(lorry, ["tea".to_owned()]);
    b.transition(
        "Load",
        (TakeArc::new(lorry).named("crate"),),
        (hatch.named("hatch").passing_on("crate"),),
        |one: Lent<String>| (one.pass_on(),),
    )
    .inline();
    let held = gate.clone();
    let mut sail = b.transition(
        "Sail",
        (
            ReadArc::new(hold).named("hold"),
            TakeArc::new(orders).named("order"),
        ),
        (),
        move |_: &Net, _: Lent<u32>| held.pass(),
    );
    sail.real_time_limit(MINUTE);
    if tries > 1 {
        sail.tries(tries).wait_between_tries(Timing::after(MINUTE));
    }
    b.build().unwrap()
}

struct H {
    owner: Owner,
    wakes: Wakes,
}

impl H {
    fn input(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str::<Value>(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn lines(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.input(Input::Request(Request {
            id: "1".into(),
            method: method.into(),
            params,
        }))
    }

    fn send(&mut self, method: &str, params: Value) -> Value {
        self.lines(method, params).pop().expect("an answer")
    }

    fn state(&mut self, params: Value) -> Value {
        self.send("get_state", params)["result"].clone()
    }
}

/// Who holds the hold, as each `held` line says it.
fn held_lines(lines: &[Value]) -> Vec<Value> {
    let nested = lines.iter().filter(|line| line["method"] == "nested");
    let events = nested.map(|line| (&line["params"]["path"], &line["params"]["event"]));
    events
        .filter(|(_, event)| event["method"] == "held")
        .map(|(path, event)| {
            assert_eq!(*path, json!([{"place": "Hold"}]));
            event["params"]["held_by"].clone()
        })
        .collect()
}

#[test]
fn the_wire_says_that_an_abandoned_function_keeps_the_subnet() {
    for tries in [1, 2] {
        let (gate, hand) = (Gate::new(), ManualTime::new(UNIX_EPOCH));
        let (held, source) = (gate.clone(), hand.clone());
        let entry = NetEntry::new("harbour", move |_: &Params| {
            Ok(harbour(tries, &held, &source))
        });
        let limit = Duration::from_secs(30);
        let mut owner = Owner::new(vec![entry], StatusCell::default(), limit);
        let wakes = Wakes::of(&mut owner);
        let mut h = H { owner, wakes };
        let clock = json!({"kind": "simulated", "start": "2026-12-31T09:00:00.000Z", "rate": 0});
        let loaded = h.send("load", json!({"net": "harbour", "clock": clock}));
        assert_eq!(loaded["result"]["status"], "loaded", "{loaded}");
        let within = json!({"path": [{"place": "Hold"}]});
        h.lines("fire", json!({"transition": "Sail"}));
        gate.arrivals(1);
        let hold = h.state(within.clone());
        assert!(hold.get("held_by").is_none(), "as for a firing at a port");
        hand.move_on(MINUTE);
        let lines = h.input(Input::Tick);
        let holder = match tries {
            1 => json!({"firing": 1, "transition": "Sail"}),
            _ => json!({"firing": 1, "transition": "Sail", "between_tries": true}),
        };
        assert_eq!(held_lines(&lines), [json!([holder])], "{lines:#?}");
        let ended = if tries == 1 { "failed" } else { "try_failed" };
        let ended = lines.iter().find(|line| line["method"] == ended).unwrap();
        assert_eq!(ended["params"]["abandoned"], true);
        let hold = h.state(within.clone());
        assert_eq!(hold["held_by"], json!([holder]), "{tries}");
        let state = h.state(json!({}));
        assert_eq!(state["abandoned"][0]["transition"], "Sail");
        let load = &state["transitions"]["Load"];
        assert_eq!(load["waiting_for_free_token"], true);
        if tries == 1 {
            let waiting = &state["waiting"];
            assert_eq!(
                json!([
                    waiting["kind"],
                    waiting["token"],
                    waiting["use"],
                    waiting["holder"]
                ]),
                json!([
                    "free_token",
                    {"place": "Hold"},
                    "change",
                    {"firing": 1, "transition": "Sail", "state": "keeps"},
                ])
            );
            for name in ["Load", "Sail"] {
                h.lines("switch_off", json!({"transition": name}));
            }
            let waiting = h.state(json!({}))["waiting"].clone();
            assert_eq!(
                json!([
                    waiting["kind"],
                    waiting["token"],
                    waiting["holder"]["state"]
                ]),
                json!(["held", {"place": "Hold"}, "keeps"]),
                "{waiting}"
            );
        }
        let tar = json!({"path": [{"place": "Hold"}], "place": "Hatch", "token": "tar"});
        let at_the_port = json!({"place": "Hold", "port": "Hatch", "token": "tar"});
        for inject in [&tar, &at_the_port] {
            let refused = h.send("inject", inject.clone())["error"].clone();
            assert_eq!(refused["code"], "held_by_firing", "{refused}");
            let words = refused["message"].as_str().unwrap();
            assert_eq!(words.matches("firing 1 of").count(), 1, "{words}");
            assert!(words.contains("function"), "{words}");
        }
        let refused = h.send("inject", at_the_port.clone())["error"].clone();
        let words = refused["message"].as_str().unwrap();
        assert!(
            words.contains("was handed the whole subnet of \"Hold\", until it returns"),
            "{words}"
        );
        let refused = h.send("fire", json!({"transition": "Load"}))["error"].clone();
        assert_eq!(refused["code"], "function_still_running", "{refused}");
        gate.open();
        h.wakes.take(1);
        let lines = h.input(Input::Returned);
        assert_eq!(lines[0]["method"], "function_returned", "{lines:#?}");
        assert_eq!(held_lines(&lines), [json!([])], "{lines:#?}");
        assert!(h.state(within).get("held_by").is_none());
        let answer = h.send("inject", tar);
        assert_eq!(answer.get("error").is_some(), tries == 2, "{answer}");
    }
}

/// A firing that fails and leaves no function behind has no `held` line.
#[test]
fn the_wire_says_nothing_more_of_a_subnet_whose_reader_failed_and_left_no_function() {
    let (gate, hand) = (Gate::new(), ManualTime::new(UNIX_EPOCH));
    gate.open();
    let entry = NetEntry::new("harbour", move |_: &Params| {
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::real().source(hand.clone()));
        let hold = b.subnet_place("Hold", NetBuilder::new().build().unwrap());
        b.transition(
            "Sail",
            (ReadArc::new(hold).named("hold"),),
            (),
            |_: &Net| Err::<(), _>(std::io::Error::other("the wind dropped")),
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(MINUTE));
        Ok(b.build()?)
    });
    let limit = Duration::from_secs(30);
    let mut owner = Owner::new(vec![entry], StatusCell::default(), limit);
    let wakes = Wakes::of(&mut owner);
    let mut h = H { owner, wakes };
    let clock = json!({"kind": "simulated", "start": "2026-12-31T09:00:00.000Z", "rate": 0});
    h.lines("load", json!({"net": "harbour", "clock": clock}));
    let mut lines = h.lines("fire", json!({"transition": "Sail"}));
    lines.extend(h.lines("cancel", json!({"firing": 1})));
    for ends in ["try_failed", "failed"] {
        let told = lines.iter().any(|line| line["method"] == ends);
        assert!(told, "{ends}: {lines:#?}");
    }
    assert!(held_lines(&lines).is_empty(), "{lines:#?}");
}
