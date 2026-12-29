//! JSON may write the whole number 0 as `-0`, and a request that does is
//! answered as one that writes `0`, wherever a number stands in it. `-0.0`
//! and `-0e0` are written as numbers with a fraction, and are refused where
//! a whole number is asked for, as `1.0` is.

use petritype::control::{Control, ControlKind};
use petritype::{AskFiring, FiringInfo, Net, NetBuilder, TakeArc};
use serde_json::{Value, json};

use crate::served::{Served, error};

/// `Marks` holds tokens that are whole numbers with a key `size`, `Till` a
/// whole amount and `Tank` a real one. `Approve` waits for its launch, and the
/// slider `hand` launches it with its value. `spares` is a parameter.
fn desk() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let marks = b.place::<u32>("Marks");
    b.serializable(marks);
    b.key(marks, "size", |mark: &u32| i64::from(*mark));
    b.seed(marks, [0, 1]);
    let till = b.quantitative_place::<i64>("Till");
    b.seed_amount(till, 5);
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 1.5);
    b.param("spares", 2_u32);
    let approve = b
        .transition("Approve", (AskFiring,), (), |_: FiringInfo| {})
        .inline()
        .waits_for_launch()
        .id();
    let kind = ControlKind::Slider {
        start: -1.0,
        stop: 1.0,
        step: 1.0,
    };
    b.control(
        Control::launch("hand", "Hand", approve)
            .with_kind(kind)
            .unwrap(),
    );
    b.transition(
        "File",
        (TakeArc::new(marks).named("mark"),),
        (),
        |_: petritype::Lent<u32>| {},
    );
    b.build().unwrap()
}

/// The lines a desk just loaded, one firing of `Approve` reserved, answers
/// `method` with, its parameters `shape` with `number` for its `#`.
fn asked(method: &str, shape: &str, number: &str) -> Vec<Value> {
    let start = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z"});
    let mut net = Served::on(desk, start);
    net.fire("Approve");
    let params = shape.replace('#', number);
    let mut lines = net.line(&format!(
        r#"{{"id": "1", "method": "{method}", "params": {params}}}"#
    ));
    // How long a function took is told by the real clock.
    for line in &mut lines {
        if let Some(landed) = line.get_mut("params").and_then(Value::as_object_mut) {
            landed.remove("duration_ms");
        }
    }
    lines
}

/// Each place a request may hold a number, with the code `-0.0` is refused
/// by there, a whole number being asked for, or `None` where a number with a
/// fraction serves.
#[test]
fn a_request_that_writes_minus_0_is_answered_as_one_that_writes_0() {
    let params = Some("invalid_params");
    for (method, shape, refused) in [
        ("get_state", r#"{"token_limit": #}"#, params),
        ("query", r#"{"token_limit": #}"#, params),
        (
            "get_place_tokens",
            r#"{"place": "Marks", "limit": #}"#,
            params,
        ),
        (
            "get_place_tokens",
            r#"{"place": "Marks", "offset": #}"#,
            params,
        ),
        ("get_log", r#"{"after": #}"#, params),
        ("get_log", r#"{"limit": #}"#, params),
        ("launch", r#"{"firing": #}"#, params),
        ("cancel", r#"{"firing": #}"#, params),
        ("set_amount", r#"{"place": "Till", "amount": #}"#, params),
        ("set_param", r#"{"param": "spares", "value": #}"#, params),
        (
            "inject",
            r#"{"place": "Marks", "token": #}"#,
            Some("invalid_token"),
        ),
        ("set_amount", r#"{"place": "Tank", "amount": #}"#, None),
        (
            "query",
            r#"{"filter": {"function": "at_most", "key": "size", "value": #}}"#,
            params,
        ),
        ("launch", r#"{"transition": "Approve", "value": #}"#, None),
        ("press", r#"{"control": "hand", "value": #}"#, None),
        ("advance", r#"{"by": #}"#, None),
    ] {
        let case = format!("{method} {shape}");
        let minus = asked(method, shape, "-0");
        assert_eq!(minus, asked(method, shape, "0"), "{case}");
        for real in ["-0.0", "-0e0"] {
            let lines = asked(method, shape, real);
            let code = lines.iter().find_map(|line| line["error"]["code"].as_str());
            assert_eq!(code, refused, "{case}, {real}");
        }
        assert_eq!(
            asked(method, shape, "-0e0"),
            asked(method, shape, "-0.0"),
            "{case}"
        );
    }
}

/// `-0` is no other number than 0: `-1` and `-0.5` are read as they were.
#[test]
fn only_a_zero_is_0() {
    for number in ["-1", "-0.5"] {
        let lines = asked("get_log", r#"{"limit": #}"#, number);
        assert_eq!(error(&lines)["code"], "invalid_params", "{number}");
    }
}
