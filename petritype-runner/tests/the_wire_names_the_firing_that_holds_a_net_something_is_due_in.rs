//! What is due in a net a firing holds waits until that firing lets go, and
//! the wire's `waiting` names it, since when and the firing, its `holder`
//! (PROTOCOL.md §5): in the loaded net's state, in the held net's own,
//! whatever is in flight, and as a started net stops or idles. The nets are
//! named as a request addresses them. No test sleeps: clocks stand still or
//! read a source moved by hand, and a function on a thread waits at a gate.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, ReadArc, Stepping, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Hosting, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

const MINUTE: Duration = Duration::from_secs(60);

/// A minute past nine, when something of the till's is due.
const SINCE: &str = "2026-12-12T09:01:00.000Z";

/// The till: `Charge`, timed a minute on; or, `late`, declined once, its
/// next try two minutes on, past its deadline a minute on.
fn till(late: bool) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    let orders = b.place::<u32>("Orders");
    b.serializable(orders);
    b.seed(orders, [7]);
    let calls = AtomicU32::new(0);
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (),
        move |_: Lent<u32>| match late && calls.fetch_add(1, Ordering::SeqCst) == 0 {
            true => Err(std::io::Error::other("declined")),
            false => Ok(()),
        },
    );
    charge.inline();
    if late {
        charge
            .tries(2)
            .wait_between_tries(Timing::after(2 * MINUTE))
            .net_time_deadline(Timing::after(MINUTE));
    } else {
        charge.timing(Timing::after(MINUTE));
    }
    Ok(b.build()?)
}

/// A yard whose `Bay` holds the till: `Look` reads it and `Move` takes it,
/// each for a token of `Go`, none there where `late`, and reserved first,
/// its function at `gate`.
fn yard(late: bool, gate: &Gate) -> Result<NetBuilder, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    let bay = b.place_nested::<Net>("Bay");
    b.seed(bay, [till(late)?]);
    b.stepping(bay, Stepping::OuterFirst);
    let moved = b.place_nested::<Net>("Moved");
    let go = b.place::<u32>("Go");
    b.serializable(go);
    if !late {
        b.seed(go, [1]);
    }
    let held = gate.clone();
    b.transition(
        "Look",
        (
            ReadArc::new(bay).named("till"),
            TakeArc::new(go).named("go"),
        ),
        (),
        move |_: &Net, _: Lent<u32>| held.pass(),
    )
    .waits_for_launch();
    let held = gate.clone();
    b.transition(
        "Move",
        (
            TakeArc::new(bay).named("till"),
            TakeArc::new(go).named("go"),
        ),
        (moved.named("moved").passing_on("till"),),
        move |till: Lent<Net>, _: Lent<u32>| {
            held.pass();
            (till.pass_on(),)
        },
    )
    .waits_for_launch();
    Ok(b)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    hand: ManualTime,
    next: u64,
}

impl H {
    /// A yard, alone or a subnet of `town`, its clock at nine at `rate`.
    fn load(net: &str, late: bool, rate: u32) -> H {
        let gate = Gate::new();
        let hand = ManualTime::new(UNIX_EPOCH);
        let names = [
            "yard",
            "yard-24/7",
            "yard-and-bell",
            "yard-and-bell-24/7",
            "town",
        ];
        let nets = names.map(|name| {
            let (gate, hand) = (gate.clone(), hand.clone());
            let make = move |_: &Params| -> Result<Net, LoadError> {
                let mut b = yard(late, &gate)?;
                if name == "town" {
                    let mut town = NetBuilder::new();
                    town.exposed();
                    town.subnet_place("Yard", b.build()?);
                    b = town;
                }
                if name.starts_with("yard-and-bell") {
                    let bells = b.place::<u32>("Bells");
                    b.seed(bells, [1]);
                    b.transition(
                        "Ring",
                        (TakeArc::new(bells).named("bell"),),
                        (),
                        |_: Lent<u32>| {},
                    )
                    .inline()
                    .timing(Timing::after(2 * MINUTE));
                }
                b.clock(Clock::real().source(hand.clone()));
                Ok(b.build()?)
            };
            let entry = NetEntry::new(name, make);
            match name.ends_with("24/7") {
                true => entry.hosting(Hosting::Continuous),
                false => entry,
            }
        });
        let mut owner = Owner::new(nets.into(), Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            hand,
            next: 0,
        };
        let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z", "rate": rate});
        let answer = h.answer("load", json!({"net": net, "clock": clock}));
        assert_eq!(answer["status"], "loaded");
        h
    }

    fn lines(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        self.input(request)
    }

    fn input(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn answer(&mut self, method: &str, params: Value) -> Value {
        let lines = self.lines(method, params);
        let answer = lines.iter().find(|line| line["id"].is_string()).unwrap();
        assert!(answer["error"].is_null(), "{answer:#}");
        answer["result"].clone()
    }

    fn state(&mut self, nested_id: Option<&str>) -> Value {
        match nested_id {
            Some(id) => self.answer("get_state", json!({"nested_id": id})),
            None => self.answer("get_state", json!({})),
        }
    }

    /// The nested id of the net the one token of `Bay` carries, in the state
    /// of the net `nested_id`.
    fn till_in(&mut self, nested_id: Option<&str>) -> String {
        let state = self.state(nested_id);
        let bay = &state["marking"]["places"]["Bay"]["tokens"][0];
        bay["nets"][0]["nested_id"].as_str().unwrap().to_owned()
    }
}

/// The clock's answer about the till `nested_id` of `Bay`, `Charge` timed or
/// `late`, held as `state` says by the firing 1 of `by`, `until`: the loaded
/// net's, whose words end `inside`.
fn clock(
    nested_id: &str,
    late: bool,
    (by, state, until): (&str, &str, &str),
    inside: bool,
) -> Value {
    let words = if late {
        format!("firing 1 of transition \"Charge\" reached its net_time_deadline at {SINCE}")
    } else {
        format!("transition \"Charge\" has been due to fire since {SINCE}")
    };
    let place = if inside {
        " (in the net of token 0 of place \"Bay\")"
    } else {
        ""
    };
    let mut clock = json!({
        "kind": "clock",
        "words": format!(
            "waits for the clock: {words}, its net held by firing 1 of transition {by:?} of net \
             \"yard\", until it {until}{place}"
        ),
        "at": SINCE,
        "what": if late { "deadline" } else { "fire" },
        "transition": "Charge",
        "switched_off": false,
        "path": [{"place": "Bay", "token": "0", "net": ""}],
        "nested_id": nested_id,
        "holder": {"firing": 1, "transition": by, "state": state},
    });
    if late {
        clock["firing"] = json!(1);
    }
    clock
}

/// The answer of the till itself, where `Charge` is enabled: the firing that
/// holds the net goes before what is due there.
fn held(nested_id: &str, (by, state, until): (&str, &str, &str)) -> Value {
    json!({
        "kind": "held",
        "words": format!(
            "the net has something enabled and is held by firing 1 of transition {by:?} of net \
             \"yard\", until it {until}"
        ),
        "path": [{"place": "Bay", "token": "0", "net": ""}],
        "nested_id": nested_id,
        "holder": {"firing": 1, "transition": by, "state": state},
    })
}

const RESERVED: &str = "lands or is cancelled";

fn beside(by: &str, clock: Value) -> Value {
    json!({
        "kind": "launch",
        "words": format!("firing 1 of transition {by:?} waits for a launch"),
        "firing": 1,
        "transition": by,
        "clock": clock,
    })
}

/// On a clock that stands still and one that moves: the net has nothing else
/// due, so that a started net stops or idles, its timer set for nothing.
#[test]
fn the_loaded_net_the_held_net_and_a_net_that_stops_or_idles_name_the_thing_and_the_firing() {
    for (net, told) in [("yard", "execution_stopped"), ("yard-24/7", "idle")] {
        for (by, held_as) in [("Look", "reads"), ("Move", "reserved")] {
            for rate in [0, 1] {
                let case = format!("{net}, {by}, at rate {rate}");
                let mut h = H::load(net, false, rate);
                let till = h.till_in(None);
                h.answer("fire", json!({"transition": by}));
                let before = h.state(Some(&till))["waiting"].clone();
                h.answer("advance", json!({}));
                let name = |value: Value| match net {
                    "yard" => value,
                    _ => serde_json::from_str(
                        &value
                            .to_string()
                            .replace("\\\"yard\\\"", "\\\"yard-24/7\\\""),
                    )
                    .unwrap(),
                };
                let holds = (by, held_as, RESERVED);
                let waiting = name(beside(by, clock(&till, false, holds, true)));
                assert_eq!(h.state(None)["waiting"], waiting, "{case}");
                let held = name(held(&till, holds));
                assert_eq!(before, held, "{case}: not yet due");
                assert_eq!(h.state(Some(&till))["waiting"], held, "{case}");
                let lines = h.lines("start", json!({}));
                let line = lines.iter().find(|line| line["method"] == told);
                let line = line.unwrap_or_else(|| panic!("{case}: {lines:#?}"));
                assert_eq!(line["params"]["waiting"], waiting, "{case}");
                assert_eq!(h.owner.wake_in(), None, "{case}");
            }
        }
    }
}

/// Something of the loaded net's own is due later than what waits in the
/// held net: a started net on a clock that moves runs on for it, though it
/// says that it waits for the other.
#[test]
fn a_started_net_runs_on_for_what_is_due_later_beside_what_waits_in_a_held_net() {
    for net in ["yard-and-bell", "yard-and-bell-24/7"] {
        let mut h = H::load(net, false, 1);
        h.answer("fire", json!({"transition": "Look"}));
        h.hand.move_on(MINUTE);
        let clock = h.state(None)["waiting"]["clock"].clone();
        assert_eq!(clock["transition"], "Charge", "{net}");
        let lines = h.lines("start", json!({}));
        let ends = ["execution_stopped", "idle"];
        let ended = |line: &Value| ends.iter().any(|end| line["method"] == *end);
        assert!(!lines.iter().any(ended), "{net}: {lines:#?}");
        assert_eq!(h.owner.wake_in(), Some(MINUTE), "{net}");
        h.hand.move_on(MINUTE);
        let lines = h.input(Input::Tick);
        let rung =
            |line: &Value| line["method"] == "launched" && line["params"]["transition"] == "Ring";
        assert!(lines.iter().any(rung), "{net}: {lines:#?}");
        assert!(lines.iter().any(ended), "{net}: {lines:#?}");
    }
}

/// `Look` or `Move` in flight: both nets say it all the same, and the till
/// taken is asked by its nested id.
#[test]
fn both_nets_say_it_while_the_firing_is_in_flight() {
    for (by, held_as) in [("Look", "reads"), ("Move", "in_flight")] {
        let mut h = H::load("yard", false, 0);
        let till = h.till_in(None);
        h.answer("fire", json!({"transition": by}));
        h.answer("launch", json!({"transition": by}));
        h.answer("advance", json!({}));
        let holds = (by, held_as, "lands");
        let waiting = clock(&till, false, holds, true);
        assert_eq!(h.state(None)["waiting"], waiting, "{by}");
        assert_eq!(h.state(Some(&till))["waiting"], held(&till, holds), "{by}");
        h.gate.open();
    }
}

/// The firing that reads the till is of a subnet of the loaded net, told by
/// the way to it and its nested id, and named by that in the words.
#[test]
fn a_holder_in_a_net_inside_is_named_by_the_way_to_it() {
    let mut h = H::load("town", false, 0);
    let yard = h.state(None)["marking"]["places"]["Yard"]["subnet"]["nested_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let till = h.till_in(Some(&yard));
    let fired = h.answer("fire", json!({}));
    assert_eq!(fired["reserved"][0]["transition"], "Look");
    h.answer("advance", json!({}));
    let holder = json!({
        "firing": 1,
        "transition": "Look",
        "path": [{"place": "Yard"}],
        "nested_id": yard,
        "state": "reads",
    });
    let whose = format!("of the net with nested_id {yard}, until it {RESERVED}");
    let asked = [
        h.state(None)["waiting"]["clock"].clone(),
        h.state(Some(&yard))["waiting"]["clock"].clone(),
        h.state(Some(&till))["waiting"].clone(),
    ];
    for clock in asked {
        assert_eq!(clock["holder"], holder, "{clock:#}");
        assert_eq!(clock["nested_id"], till.as_str());
        let words = clock["words"].as_str().unwrap();
        assert!(words.contains(&whose), "{words}");
    }
}

/// A deadline between tries passed while `Look` read the till, reserved: the
/// waiting answers name it, and once `Look` is cancelled the next request
/// that lands fails the firing, whose error says that it failed late and
/// which firing held its net, the net as a request addresses it, in the
/// `failed` line, the log and the message of a started net that stops on it
/// alike.
#[test]
fn a_deadline_told_late_names_the_net_of_the_firing_that_held_it_as_a_request_addresses_it() {
    for (net, method) in [("yard", "fire"), ("yard", "start"), ("town", "fire")] {
        let case = format!("{net}, {method}");
        let mut h = H::load(net, true, 0);
        let (yard, whose) = match net {
            "yard" => (None, "net \"yard\"".to_owned()),
            _ => {
                let places = h.state(None)["marking"]["places"].clone();
                let id = places["Yard"]["subnet"]["nested_id"].as_str().unwrap();
                (Some(id.to_owned()), format!("the net with nested_id {id}"))
            }
        };
        let till = h.till_in(yard.as_deref());
        let on = |mut params: Value| {
            if let Some(id) = &yard {
                params["nested_id"] = json!(id);
            }
            params
        };
        let fired = h.answer("fire", json!({}));
        assert_eq!(fired["firings"][0]["transition"], "Charge", "{case}");
        h.answer("inject", on(json!({"place": "Go", "token": 1})));
        let fired = h.answer("fire", json!({}));
        assert_eq!(fired["reserved"][0]["transition"], "Look", "{case}");
        h.answer("advance", json!({}));
        if net == "yard" {
            let holds = ("Look", "reads", RESERVED);
            let waiting = beside("Look", clock(&till, true, holds, true));
            assert_eq!(h.state(None)["waiting"], waiting, "{case}");
            let held = clock(&till, true, holds, false);
            assert_eq!(h.state(Some(&till))["waiting"], held, "{case}");
        }
        h.answer("cancel", on(json!({"transition": "Look"})));
        let lines = h.lines(method, json!({}));
        let told: Vec<&Value> = lines
            .iter()
            .map(|mut line| {
                while line["method"] == "nested" {
                    line = &line["params"]["event"];
                }
                line
            })
            .collect();
        let failed = told.iter().find(|line| line["method"] == "failed");
        let failed = failed.unwrap_or_else(|| panic!("{case}: {lines:#?}"));
        let error = format!(
            "firing 1 of transition \"Charge\" had not landed by its net-time deadline, {SINCE}: \
             it was between tries, and its next try never runs; it failed late, since firing 1 of \
             transition \"Look\" of {whose} held its net; its try had failed: declined"
        );
        assert_eq!(failed["params"]["kind"], "deadline_passed", "{case}");
        assert_eq!(failed["params"]["error"], error.as_str(), "{case}");
        if method == "start" {
            let stopped = told
                .iter()
                .find(|line| line["method"] == "execution_stopped");
            assert_eq!(
                stopped.unwrap()["params"]["message"],
                error.as_str(),
                "{case}"
            );
        }
        let log = h.answer("get_log", json!({}));
        assert!(
            log.to_string().contains("it failed late, since"),
            "{case}: {log:#}"
        );
        assert!(!log.to_string().contains("NetId("), "{case}: {log:#}");
    }
}
