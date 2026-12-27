//! An observer of the program's own that panics as it is told of a change
//! ends the call that made it, the change whole. A request that makes a
//! change and launches nothing, an `inject`, a `switch_on`, a `switch_off`, a
//! `set_param` or a press, is then answered `internal`, its change told and
//! standing, and it takes its number: sent again, it would be applied twice.
//! One that is `internal` and changed nothing takes none (PROTOCOL.md §6.7).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use petritype::control::Control;
use petritype::{
    Clock, Command, Event, Inside, Lent, ManualTime, Net, NetBuilder, Observing, TakeArc, Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

/// A number whose reading panics at 13.
#[derive(Debug, Clone, serde::Serialize)]
struct Lucky(u32);

impl<'de> serde::Deserialize<'de> for Lucky {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Lucky, D::Error> {
        let number = u32::deserialize(deserializer)?;
        assert!(number != 13, "13 is not lucky");
        Ok(Lucky(number))
    }
}

/// `In`, a port, `Ink`, a quantitative place that is one too, and `Move`, which
/// nothing enables.
fn room() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    let input = b.place::<Lucky>("In");
    let nothing = b.place::<u32>("Nothing");
    b.port(input);
    b.serializable(input);
    let ink = b.quantitative_place::<f64>("Ink");
    b.seed_amount(ink, 1.0);
    b.port(ink);
    b.transition(
        "Move",
        (TakeArc::new(nothing).named("x"),),
        (),
        |_: Lent<u32>| {},
    );
    b
}

/// `net` with an observer, told of the nets inside too, that panics as it
/// is told of anything `seen` picks.
fn watched(mut net: Net, seen: fn(&Event) -> bool) -> Net {
    net.observe_with(
        move |event, _, _| assert!(!seen(event), "the observer broke"),
        Observing {
            inside: Inside::Yes,
            stop_on_failure: true,
        },
    );
    net
}

/// A [`room`] with another in its subnet place `Hall`, the parameter
/// `limit`, controls, and an observer that panics at every change.
fn house(_: &Params) -> Result<Net, LoadError> {
    let mut b = room();
    b.subnet_place("Hall", room().build()?);
    b.param("limit", Lucky(1));
    let place = b.place::<u32>("Pressed");
    b.control(Control::inject("add", "Add", place, |_, _| 3));
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 9);
    b.control(Control::button("fill", "Fill", move |_, _| {
        Ok(Some(Command::add_amount(vat, 1)))
    }));
    b.control(Control::button("drain", "Drain", move |_, _| {
        Ok(Some(Command::remove_amount(vat, 1)))
    }));
    b.control(Control::button("raise", "Raise", |_, _| {
        Ok(Some(Command::set_param("limit", Lucky(2))))
    }));
    b.control(Control::button("broken", "Broken", |_, _| {
        panic!("the control broke")
    }));
    b.control(Control::button("no", "No", |_, _| Err("not now".into())));
    Ok(watched(b.build()?, |_| true))
}

/// `Work`, inline, fails its first try, the next due a second after, in a
/// net whose observer panics as a transition is switched on; the control
/// `on` switches it on. Real time read on `hand`.
fn retried(hand: &ManualTime) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    let failed = AtomicBool::new(false);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(jobs).named("job"),),
            (),
            move |_: Lent<u32>| assert!(failed.swap(true, Ordering::SeqCst), "not yet"),
        )
        .tries(2)
        .wait_between_tries(Timing::after(Duration::from_secs(1)))
        .inline()
        .id();
    b.control(Control::button("on", "On", move |_, _| {
        Ok(Some(Command::switch_on(work)))
    }));
    Ok(watched(b.build()?, |event| {
        matches!(
            event,
            Event::Switched {
                switched_on: true,
                ..
            }
        )
    }))
}

struct H {
    owner: Owner,
    next: u64,
}

impl H {
    fn loaded(factory: impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static) -> H {
        let entry = NetEntry::new("net", factory);
        let mut h = H {
            owner: Owner::new(vec![entry], Default::default(), Duration::from_secs(30)),
            next: 0,
        };
        h.send("load", json!({"net": "net"}));
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.owner
            .handle(Input::Request(Request {
                id: self.next.to_string(),
                method: method.into(),
                params,
            }))
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }
}

fn numbered(number: u64, mut params: Value) -> Value {
    params["viewer"] = "anna".into();
    params["request_number"] = number.into();
    params
}

/// The change is told, then the error; and the same request sent again
/// under its own number is refused, the state as the first left it.
#[test]
fn an_internal_error_whose_change_stands_takes_its_number() {
    let hall = json!([{"place": "Hall"}]);
    for (method, params, told) in [
        ("inject", json!({"place": "In", "token": 5}), "added"),
        (
            "inject",
            json!({"place": "Hall", "port": "In", "token": 5}),
            "added",
        ),
        (
            "inject",
            json!({"place": "In", "token": 5, "path": hall}),
            "nested",
        ),
        (
            "inject",
            json!({"place": "Ink", "amount": 0.5}),
            "amount_added",
        ),
        (
            "remove_amount",
            json!({"place": "Hall", "port": "Ink", "amount": 0.5}),
            "amount_removed",
        ),
        (
            "remove_amount",
            json!({"place": "Ink", "amount": 0.5, "path": hall}),
            "nested",
        ),
        ("switch_off", json!({"transition": "Move"}), "switched"),
        (
            "set_param",
            json!({"param": "limit", "value": 2}),
            "param_changed",
        ),
        ("press", json!({"control": "add"}), "added"),
        ("press", json!({"control": "raise"}), "param_changed"),
        ("press", json!({"control": "fill"}), "amount_added"),
        ("press", json!({"control": "drain"}), "amount_removed"),
    ] {
        let case = format!("{method} {params}");
        let mut h = H::loaded(house);
        let lines = h.send(method, numbered(4, params.clone()));
        assert_eq!(lines[0]["method"], told, "{case}: {lines:#?}");
        let error = &lines.last().expect("an answer")["error"];
        assert_eq!(error["code"], "internal", "{case}: {lines:#?}");
        let words = error["message"].as_str().expect("words");
        assert!(words.ends_with("the observer broke"), "{case}: {words}");

        let before = h.send("get_state", json!({}));
        let again = h.send(method, numbered(4, params));
        assert_eq!(again.len(), 1, "{case}: {again:#?}");
        assert_eq!(again[0]["error"]["code"], "overtaken", "{case}");
        assert_eq!(again[0]["error"]["data"]["last_applied"], 4, "{case}");
        let after = h.send("get_state", json!({}));
        assert_eq!(
            after[0]["result"]["marking"], before[0]["result"]["marking"],
            "{case}"
        );
    }
}

#[test]
fn an_internal_error_that_changed_nothing_takes_no_number() {
    for (method, params, words) in [
        (
            "inject",
            json!({"place": "In", "token": 13}),
            "13 is not lucky",
        ),
        (
            "inject",
            json!({"place": "In", "token": 13, "path": [{"place": "Hall"}]}),
            "13 is not lucky",
        ),
        (
            "set_param",
            json!({"param": "limit", "value": 13}),
            "13 is not lucky",
        ),
        ("press", json!({"control": "broken"}), "the control broke"),
        ("press", json!({"control": "no"}), "not now"),
    ] {
        let case = format!("{method} {params}");
        let mut h = H::loaded(house);
        let lines = h.send(method, numbered(4, params));
        let [line] = &lines[..] else {
            panic!("{case}: {lines:#?}");
        };
        assert_eq!(line["error"]["code"], "internal", "{case}: {line}");
        let said = line["error"]["message"].as_str().expect("words");
        assert!(said.ends_with(words), "{case}: {said}");
        let lines = h.send("stop", numbered(1, json!({})));
        assert!(lines[0].get("result").is_some(), "{case}: {lines:#?}");
    }
}

/// The switch stands, so the try that came due while its transition was
/// off launches at once, as after a `switch_on` that is answered.
#[test]
fn a_switch_whose_observer_panics_lets_a_try_due_go() {
    for (method, params) in [
        ("switch_on", json!({"transition": "Work"})),
        ("press", json!({"control": "on"})),
    ] {
        let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
        let source = hand.clone();
        let mut h = H::loaded(move |_: &Params| retried(&source));
        h.send("fire", json!({"transition": "Work"}));
        h.send("switch_off", json!({"transition": "Work"}));
        hand.move_on(Duration::from_secs(1));
        // A read, so that the instant the try is due is behind the last look.
        h.send("get_state", json!({}));
        let _ = h.owner.handle(Input::Tick);
        assert_ne!(h.owner.wake_in(), Some(Duration::ZERO), "{method}");
        let lines = h.send(method, params);
        assert_eq!(lines.last().unwrap()["error"]["code"], "internal");
        assert_eq!(h.owner.wake_in(), Some(Duration::ZERO), "{method}");
        let lines: Vec<String> = h
            .owner
            .handle(Input::Tick)
            .into_iter()
            .map(|outgoing| format!("{outgoing:?}"))
            .collect();
        assert!(lines[0].contains("try_launched"), "{method}: {lines:#?}");
    }
}
