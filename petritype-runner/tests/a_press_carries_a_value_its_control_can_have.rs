//! A press whose value its control cannot have is `invalid_params`, and the
//! control's function is asked nothing (`rules/from-outside.md` 7,
//! PROTOCOL.md §6.6).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use petritype::NetBuilder;
use petritype::control::{Control, ControlKind};
use serde_json::{Value, json};

use crate::served::{Served, error, result};

/// Each kind of control, with values it cannot have and one that it can.
fn kinds() -> [(&'static str, ControlKind, Vec<Value>, Value); 5] {
    let slider = ControlKind::Slider {
        start: 0.0,
        stop: 10.0,
        step: 1.0,
    };
    let select = ControlKind::Select {
        options: vec!["red".into(), "green".into()],
    };
    let text = ControlKind::Text { placeholder: None };
    [
        ("button", ControlKind::Button, vec![json!(5)], json!(null)),
        (
            "toggle",
            ControlKind::Toggle,
            vec![json!(5), json!("on"), json!(null)],
            json!(false),
        ),
        (
            "slider",
            slider,
            vec![json!(11), json!(-0.5), json!(true), json!("3"), json!(null)],
            json!(10),
        ),
        (
            "select",
            select,
            vec![json!("blue"), json!(1), json!(null)],
            json!("red"),
        ),
        ("text", text, vec![json!(3), json!(null)], json!("")),
    ]
}

#[test]
fn a_press_of_a_value_its_control_cannot_have_is_refused_and_its_function_is_not_asked() {
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let mut net = Served::new(move || {
        let mut b = NetBuilder::new();
        let tins = b.place::<u32>("Tins");
        for (name, kind, ..) in kinds() {
            let counted = Arc::clone(&counted);
            let mix = Control::inject(name, "Mix", tins, move |_, _| {
                counted.fetch_add(1, Ordering::SeqCst);
                1
            });
            b.control(mix.with_kind(kind).expect("a kind"));
        }
        b.exposed();
        b.build().expect("a shop")
    });
    for (at, (name, _, unfit, fits)) in kinds().into_iter().enumerate() {
        for value in unfit {
            let lines = net.ask("press", json!({"control": name, "value": value}));
            assert_eq!(error(&lines)["code"], "invalid_params", "{name}: {value}");
        }
        assert_eq!(asked.load(Ordering::SeqCst), at, "{name} was not asked");
        result(&net.ask("press", json!({"control": name, "value": fits})));
        assert_eq!(asked.load(Ordering::SeqCst), at + 1, "{name}");
    }
}
