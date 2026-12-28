//! A whole number past 2^53 either side of 0, which an `f64` need not hold, is
//! told as it was sent (PROTOCOL.md §7.1): the value of a `launch` and of a
//! `press`, and the rate of the clock; and a filter compares a key with it as
//! the number it is. Each holds up to what an `i64` does.

use std::sync::{Arc, Mutex};

use petritype::control::{Control, ControlKind, Value as Handed};
use petritype::{AskFiring, FiringInfo, Net, NetBuilder};
use petritype_runner::protocol::{Clock, Notification};
use serde_json::{Value, json};

use crate::served::{Served, error, result, told};

const TWO_53: i64 = 1 << 53;

/// Whole numbers past 2^53: some no `f64` holds, one that one does, and the
/// last an `i64` holds.
const PAST: [i64; 6] = [
    TWO_53 + 1,
    -TWO_53 - 1,
    TWO_53 + 2,
    (1 << 60) + 1,
    i64::MAX,
    i64::MIN,
];

type Seen = Arc<Mutex<Vec<Handed>>>;

/// `Approve` waits for its launch and keeps what it is handed. The slider
/// `hand`, from -2^53 to 2^53 + 2 and at 2^53 + 1 at first, launches it with
/// its own value.
/// `Scales` holds a token whose key is 2^53, a
/// number with a fraction.
fn desk(seen: &Seen) -> Net {
    let mut b = NetBuilder::new();
    let kept = Arc::clone(seen);
    let approve = b
        .transition("Approve", (AskFiring,), (), move |firing: FiringInfo| {
            kept.lock().unwrap().push(firing.launch_value().clone());
        })
        .inline()
        .waits_for_launch()
        .id();
    let slider = ControlKind::Slider {
        start: -(TWO_53 as f64),
        stop: (TWO_53 + 2) as f64,
        step: 1.0,
    };
    b.control(
        Control::launch("hand", "Hand", approve)
            .with_kind(slider)
            .and_then(|hand| hand.with_initial(Handed::Whole(TWO_53 + 1)))
            .unwrap(),
    );
    let scales = b.place::<i64>("Scales");
    b.key(scales, "weight", |weight: &i64| *weight as f64);
    b.seed(scales, [TWO_53]);
    b.build().unwrap()
}

fn served(seen: &Seen) -> Served {
    let seen = Arc::clone(seen);
    let start = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z"});
    Served::on(move || desk(&seen), start)
}

/// What the `launched` among `lines` tells as its launch value, which a reader
/// takes back as it was sent.
fn launch_value(lines: &[Value]) -> Value {
    let line = lines.iter().find(|line| line["method"] == "launched");
    let line = line.unwrap_or_else(|| panic!("no launch: {lines:?}"));
    let read: Notification = serde_json::from_value(line.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), *line);
    line["params"]["launch_value"].clone()
}

#[test]
fn a_launch_value_is_told_and_handed_as_it_was_sent() {
    let seen = Seen::default();
    let mut net = served(&seen);
    let mut launch = |value: Value| {
        net.fire("Approve");
        let lines = net.ask("launch", json!({"transition": "Approve", "value": value}));
        assert_eq!(launch_value(&lines), value);
        seen.lock().unwrap().pop().expect("it is handed one")
    };
    for number in PAST {
        assert_eq!(launch(json!(number)), Handed::Whole(number));
    }
    // A nearer one is the number a transition function always was handed.
    for number in [0, 3, -7, TWO_53, -TWO_53] {
        assert_eq!(launch(json!(number)), Handed::Number(number as f64));
    }
    assert_eq!(launch(json!(2.5)), Handed::Number(2.5));
}

#[test]
fn a_press_hands_its_value_on_as_it_was_sent() {
    let seen = Seen::default();
    let mut net = served(&seen);
    let config = net.state()["topology"]["controls"][0]["config"].clone();
    assert_eq!(config["value"], json!(TWO_53 + 1));
    let press = |net: &mut Served, value: i64| {
        net.fire("Approve");
        net.ask("press", json!({"control": "hand", "value": value}))
    };
    for value in [TWO_53 + 1, TWO_53 + 2] {
        assert_eq!(launch_value(&press(&mut net, value)), json!(value));
        assert_eq!(seen.lock().unwrap().pop(), Some(Handed::Whole(value)));
    }
    // Judged as the number it is: the ends of the slider are -2^53 and 2^53 + 2.
    for value in [TWO_53 + 3, -TWO_53 - 1, i64::MAX, i64::MIN] {
        let lines = press(&mut net, value);
        let refused = error(&lines);
        assert_eq!(refused["code"], "invalid_params", "{refused}");
        let words = refused["message"].as_str().unwrap();
        assert!(words.contains(&format!("{value} is outside ")), "{words}");
    }
}

/// The rate each line and answer about the clock tells.
fn rate(clock: &Value) -> &Value {
    &clock["rate"]
}

#[test]
fn a_rate_of_the_clock_is_told_as_it_was_sent() {
    for sent in PAST.into_iter().filter(|rate| *rate > 0) {
        let sent = json!(sent);
        let mut net = served(&Seen::default());
        let lines = net.ask("set_clock_rate", json!({"rate": sent}));
        assert_eq!(rate(told(&lines, "clock")[0]), &sent);
        assert_eq!(rate(result(&lines)), &sent);
        let clock = net.state()["clock"].clone();
        assert_eq!(rate(&clock), &sent);
        let read: Clock = serde_json::from_value(clock).unwrap();
        assert_eq!(rate(&serde_json::to_value(&read).unwrap()), &sent);
        // Another rate takes its place, also the one the clock rounded it to.
        let near = sent.as_i64().unwrap() as f64;
        let lines = net.ask("set_clock_rate", json!({"rate": near}));
        assert_eq!(rate(result(&lines)).as_f64(), Some(near));
        assert_ne!(rate(result(&lines)), &json!(TWO_53 + 1));
        let lines = net.ask("set_clock_rate", json!({"rate": 60}));
        assert_eq!(rate(result(&lines)), &json!(60));
    }
}

/// So is the rate a `load` names, which a `reset` gives the clock again.
#[test]
fn a_loaded_rate_is_told_as_it_was_sent_also_after_a_reset() {
    let sent = json!(TWO_53 + 1);
    let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z", "rate": sent});
    let mut net = Served::on(|| desk(&Seen::default()), clock);
    assert_eq!(rate(&net.state()["clock"]), &sent);
    net.ask("set_clock_rate", json!({"rate": 0}));
    assert_eq!(rate(&net.state()["clock"]), &json!(0));
    result(&net.ask("reset", json!({})));
    assert_eq!(rate(&net.state()["clock"]), &sent);
}

/// The token weighs 2^53, less than 2^53 + 1, the number asked with.
#[test]
fn a_filter_compares_with_the_number_it_was_sent() {
    let mut net = served(&Seen::default());
    let mut keeps = |function: &str, value: i64| {
        let filter = json!({"function": function, "key": "weight", "value": value});
        result(&net.ask("query", json!({ "filter": filter })))["count"] == 1
    };
    assert!(keeps("less_than", TWO_53 + 1));
    assert!(!keeps("at_least", TWO_53 + 1));
    assert!(!keeps("less_than", TWO_53));
    assert!(keeps("at_least", TWO_53));
    assert!(keeps("greater_than", TWO_53 - 1));
}
