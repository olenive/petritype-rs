//! A `reset`, or a `load`, ends every firing of the net it replaces and tells
//! each `failed` before `reloaded` (PROTOCOL.md §6.3): also one that waits in
//! a net whose token an abandoned function keeps, where no call would end it
//! later. The clock stands still, and `Move`'s function waits at a gate.

use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, ReadArc, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

const MINUTE: Duration = Duration::from_secs(60);

fn send(owner: &mut Owner, wakes: &Wakes, method: &str, params: Value) -> Vec<Value> {
    let request = Input::Request(Request {
        id: "1".into(),
        method: method.into(),
        params,
    });
    settle(owner, wakes, request, false)
        .into_iter()
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
            Outgoing::Exit => None,
        })
        .collect()
}

/// What waits, in `Depot`, the van's net, as the runner replaces `City`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum What {
    /// `Charge`, between tries, its cancel asked.
    Asked,
    /// `Charge`, between tries, past its deadline, which switches it off.
    Past,
    /// `Tow`, reserved, and `Charge`, reserved in the net of the token `Tow`
    /// took.
    Reserved,
}

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

/// `Charge`, inline, which declines.
fn charging(b: &mut NetBuilder, what: What) {
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let take = (TakeArc::new(orders).named("order"),);
    let mut charge = b.transition("Charge", take, (), |_: Lent<u32>| {
        Err::<(), _>(std::io::Error::other("declined"))
    });
    charge.inline();
    match what {
        What::Reserved => charge.waits_for_launch(),
        _ => charge
            .tries(2)
            .wait_between_tries(Timing::after(2 * MINUTE))
            .net_time_deadline(Timing::after(MINUTE))
            .switched_off_when_failed(true),
    };
}

fn depot(what: What) -> Net {
    let mut b = exposed();
    if what != What::Reserved {
        charging(&mut b, what);
        return b.build().unwrap();
    }
    let mut car = exposed();
    charging(&mut car, what);
    let cars = b.place_nested::<Net>("Cars");
    b.seed(cars, [car.build().unwrap()]);
    b.transition(
        "Tow",
        (TakeArc::new(cars).named("car"),),
        (cars.named("out").passing_on("car"),),
        |car: Lent<Net>| (car.pass_on(),),
    )
    .inline()
    .waits_for_launch();
    let mut net = b.build().unwrap();
    // `Charge` is reserved before `Tow` takes the car.
    net.had_its_turn();
    net
}

/// The lines `method` gives as `Move`'s function runs in `City`, reading the
/// van whose net `what` waits in; and those that tell the function's return.
fn replaced(what: What, method: &str, params: Value) -> (Vec<Value>, Vec<Value>) {
    let gate = Gate::new();
    let held = gate.clone();
    let entry = NetEntry::new("city", move |_: &Params| -> Result<Net, LoadError> {
        let mut b = exposed();
        let vans = b.place_nested::<Net>("Vans");
        b.seed(vans, [depot(what)]);
        let held = held.clone();
        let read = (ReadArc::new(vans).named("van"),);
        b.transition("Move", read, (), move |_: &Net| held.pass());
        Ok(b.build()?)
    });
    let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
    let wakes = Wakes::of(&mut owner);
    let mut done = |method: &str, params: Value| {
        let lines = send(&mut owner, &wakes, method, params);
        let result = lines.iter().find_map(|line| line.get("result")).cloned();
        (result.unwrap_or_else(|| panic!("{lines:#?}")), lines)
    };
    let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z"});
    done("load", json!({"net": "city", "clock": clock}));
    // Unnamed, `Move` off, each falls to the nets inside.
    done("switch_off", json!({"transition": "Move"}));
    done("fire", json!({}));
    if what == What::Reserved {
        done("fire", json!({}));
    }
    done("switch_on", json!({"transition": "Move"}));
    done("fire", json!({"transition": "Move"}));
    gate.arrivals(1);
    if what == What::Past {
        done("advance", json!({}));
    }
    let lines = done(method, params).1;
    gate.open();
    wakes.take(1);
    (lines, done("get_state", json!({})).1)
}

/// Each `failed` and `switched`, and the `reloaded`, of `lines`, out of the
/// `nested` lines they come in: the method, its transition, its kind and the
/// tokens put back.
fn told(lines: &[Value]) -> Vec<(String, Value, Value, Value)> {
    lines
        .iter()
        .filter_map(|line| {
            let event = match line["method"].as_str()? {
                "nested" => &line["params"]["event"],
                _ => line,
            };
            let params = &event["params"];
            Some((
                event["method"].as_str()?.to_owned(),
                params["transition"].clone(),
                params["kind"].clone(),
                params["put_back"][0]["place"].clone(),
            ))
        })
        .filter(|(method, ..)| ["failed", "switched", "reloaded"].contains(&method.as_str()))
        .collect()
}

#[test]
fn what_waits_there_is_told_failed_before_reloaded() {
    let line = |method: &str, transition, kind, place| {
        (
            method.to_owned(),
            json!(transition),
            json!(kind),
            json!(place),
        )
    };
    let none = None::<&str>;
    let failed = |transition, kind, place| line("failed", Some(transition), Some(kind), place);
    let moved = || failed("Move", "cancelled", none);
    let reloaded = || line("reloaded", none, none, none);
    for (what, expected) in [
        (
            What::Asked,
            vec![
                moved(),
                failed("Charge", "cancelled", Some("Orders")),
                reloaded(),
            ],
        ),
        (
            What::Past,
            vec![
                moved(),
                failed("Charge", "deadline_passed", Some("Orders")),
                line("switched", Some("Charge"), none, none),
                reloaded(),
            ],
        ),
        (
            What::Reserved,
            vec![
                moved(),
                failed("Tow", "cancelled", Some("Cars")),
                failed("Charge", "cancelled", Some("Orders")),
                reloaded(),
            ],
        ),
    ] {
        for (method, params) in [("reset", json!({})), ("load", json!({"net": "city"}))] {
            let (lines, after) = replaced(what, method, params);
            assert_eq!(told(&lines), expected, "{what:?}, {method}: {lines:#?}");
            let after: Vec<_> = told(&after)
                .into_iter()
                .map(|(method, ..)| method)
                .collect();
            assert!(after.is_empty(), "{what:?}, {method}: told once, {after:?}");
            let words = lines.iter().map(Value::to_string).collect::<String>();
            assert_eq!(
                words.contains("the function of firing 1 of transition \\\"Move\\\""),
                what == What::Past,
                "it says which function held its net: {words}"
            );
        }
    }
}
