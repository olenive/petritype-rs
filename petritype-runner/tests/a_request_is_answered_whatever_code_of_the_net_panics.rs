//! Every request is answered, once, whatever code of the net's own panics as
//! it is served: a guard, a timing, a key, an observer that ends the call it
//! panics in, or a token's own `Debug`, `Serialize` or style. None ends the
//! runner. A request that moves the clock, starts or stops the net, or
//! replaces it launches nothing, and has its result, and so its number, all
//! the same, but that a net whose factory fails is not loaded. A token whose
//! `Debug` panics is labelled by its type, as in the Python runner.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::control::Control;
use petritype::priority::{Offered, Selector};
use petritype::style::Style;
use petritype::{
    ExternalState, Filter, Guard, Inside, Lent, Net, NetBuilder, Observing, Priority, TakeArc,
    Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Hosting, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

thread_local! {
    /// Which code of the net of the test on this thread panics.
    static BROKEN: Cell<&'static str> = const { Cell::new("") };
}

/// What may panic, each asked by some request.
const CODE: [&str; 16] = [
    "clone",
    "control",
    "deadline",
    "debug",
    "deserialize",
    "external",
    "function",
    "guard",
    "key",
    "observer",
    "priority",
    "selector",
    "serialize",
    "style",
    "timing",
    "wait",
];

fn asked(code: &str) {
    assert!(BROKEN.get() != code, "the {code} broke");
}

/// A number whose every trait may panic.
struct Tok(u32);

impl Clone for Tok {
    fn clone(&self) -> Tok {
        asked("clone");
        Tok(self.0)
    }
}

impl std::fmt::Debug for Tok {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        asked("debug");
        write!(f, "Tok{}", self.0)
    }
}

impl serde::Serialize for Tok {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        asked("serialize");
        serializer.serialize_u32(self.0)
    }
}

impl<'de> serde::Deserialize<'de> for Tok {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Tok, D::Error> {
        asked("deserialize");
        u32::deserialize(deserializer).map(Tok)
    }
}

/// `after` the start, for a timing that may panic as `code`.
fn after(code: &'static str, seconds: u64) -> impl Fn(SystemTime) -> Option<SystemTime> {
    move |start| {
        asked(code);
        start.checked_add(Duration::from_secs(seconds))
    }
}

/// A net that asks all of [`CODE`]: `Timed` and `Pick` take from `In`, `Hold`
/// too, reserved; `Look` and `Retry` from `Jobs`; `Copy` and `File`, reserved,
/// from `Forms`, `Copy` putting a token in `Made`.
fn net(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    let input = b.place::<Tok>("In");
    let made = b.place::<Tok>("Made");
    for place in [input, made] {
        b.serializable(place);
        b.style(place, |_: &Tok| {
            asked("style");
            Style::default()
        });
    }
    b.key(input, "n", |token: &Tok| {
        asked("key");
        i64::from(token.0)
    });
    b.seed(input, [Tok(1), Tok(2), Tok(3)]);
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1, 2]);
    let forms = b.place::<u32>("Forms");
    b.seed(forms, [1, 2, 3]);
    b.param("limit", Tok(7));
    b.transition(
        "Timed",
        (TakeArc::new(input).named("x"),),
        (),
        |_: Lent<Tok>| {},
    )
    .guard(Guard::function("holds", ("x",), |_: &Tok| {
        asked("guard");
        true
    }))
    .timing(Timing::function("soon", (), after("timing", 2)))
    .inline();
    let large = TakeArc::new(input).filter(Filter::at_least("n", 2_i64));
    b.transition("Pick", (large.named("x"),), (), |_: Lent<Tok>| {})
        .priority(Priority::function("none", ("x",), |_: &Tok| {
            asked("priority");
            0.0
        }))
        .inline();
    b.transition(
        "Hold",
        (TakeArc::new(input).named("x"),),
        (),
        |_: Lent<Tok>| {},
    )
    .inline()
    .waits_for_launch();
    b.transition(
        "Look",
        (TakeArc::new(jobs).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .guard(Guard::function("clear", ("limit",), |_: &Tok| {
        asked("external");
        false
    }))
    .reads_external_state(ExternalState::new().recheck_every(Duration::from_secs(5)))
    .inline();
    let failed = AtomicBool::new(false);
    b.transition(
        "Retry",
        (TakeArc::new(jobs).named("x"),),
        (),
        move |_: Lent<u32>| {
            asked("function");
            assert!(failed.swap(true, Ordering::SeqCst), "not yet");
        },
    )
    .tries(3)
    .wait_between_tries(Timing::wait_function("a second", (), {
        let next = after("wait", 1);
        move |start: SystemTime, _: u32| next(start)
    }))
    .net_time_deadline(Timing::function("late", (), after("deadline", 100)))
    .inline();
    b.transition(
        "Copy",
        (TakeArc::new(forms).named("x"),),
        (made.named("y"),),
        |x: Lent<u32>| (Tok(*x),),
    )
    .inline();
    let file = b
        .transition(
            "File",
            (TakeArc::new(forms).named("x"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .waits_for_launch()
        .id();
    b.control(Control::cancel("cancel", "Cancel", file));
    b.control(Control::button("nothing", "Nothing", |_, _| {
        asked("control");
        Ok(None)
    }));
    b.selector(Selector::function("first", (), |offered: &[Offered]| {
        asked("selector");
        offered.first().map(|each| each.transition)
    }));
    let mut net = b.build()?;
    net.check_kept_answers(false);
    net.observe_with(
        |_, _, _| asked("observer"),
        Observing {
            inside: Inside::Yes,
            stop_on_failure: true,
        },
    );
    Ok(net)
}

/// Every request but `shutdown`, `advance` and `start` with and without what
/// they may name.
fn requests() -> Vec<(&'static str, Value)> {
    let filter = json!({"filter": {"function": "at_least", "key": "n", "value": 1}});
    let clock = json!({"kind": "simulated", "start": "2030-01-01T00:00:00.000Z"});
    vec![
        ("load", json!({"net": "net", "clock": clock})),
        ("reset", json!({})),
        ("start", json!({})),
        ("start", json!({"until": "2030-01-01T01:00:00.000Z"})),
        ("stop", json!({})),
        ("advance", json!({})),
        ("advance", json!({"by": 1})),
        ("set_clock_rate", json!({"rate": 2})),
        ("describe", json!({})),
        ("get_state", json!({})),
        ("get_place_tokens", json!({"place": "In"})),
        ("get_token", json!({"id": "1"})),
        ("get_log", json!({})),
        ("query", filter.clone()),
        ("distinct", json!({"key": "n"})),
        ("set_filter", filter),
        ("inject", json!({"place": "In", "token": 5})),
        ("switch_off", json!({"transition": "Timed"})),
        ("switch_on", json!({"transition": "Timed"})),
        ("set_param", json!({"param": "limit", "value": 3})),
        ("press", json!({"control": "nothing"})),
        ("press", json!({"control": "cancel"})),
        ("fire", json!({})),
        ("fire", json!({"transition": "Retry"})),
        ("fire", json!({"transition": "Copy"})),
        ("step", json!({})),
        ("launch", json!({"transition": "Hold"})),
        ("cancel", json!({"transition": "Hold"})),
    ]
}

/// Sends a request, and a tick each time the run asks for one, asking after
/// each when it is to be woken, as `main` does.
fn send(owner: &mut Owner, method: &str, params: &Value) -> Vec<Value> {
    let mut lines = Vec::new();
    let mut next = Some(Input::Request(Request {
        id: "1".into(),
        method: method.into(),
        params: params.clone(),
    }));
    while let Some(input) = next.take() {
        lines.extend(
            owner
                .handle(input)
                .into_iter()
                .filter_map(|outgoing| match outgoing {
                    Outgoing::Line(line) => {
                        Some(serde_json::from_str::<Value>(&line).expect("JSON"))
                    }
                    Outgoing::Exit => None,
                }),
        );
        let _ = owner.wake_in();
        next = owner.wants_tick().then_some(Input::Tick);
    }
    lines
}

/// An owner of the net, `Hold` and `File` reserved, on a clock that stands
/// still.
fn loaded() -> Owner {
    BROKEN.set("");
    let entry = NetEntry::new("net", net).hosting(Hosting::Continuous);
    let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
    let (load, params) = requests().remove(0);
    send(&mut owner, load, &params);
    for transition in ["Hold", "File"] {
        let lines = send(&mut owner, "fire", &json!({ "transition": transition }));
        assert_eq!(lines[0]["method"], "reserved", "{lines:#?}");
    }
    owner
}

/// What the net has done before the request: nothing more, moved its clock,
/// run, or failed a try.
const BEFORE: [Option<(&str, &str)>; 4] = [
    None,
    Some(("advance", r#"{"by": 1}"#)),
    Some(("start", "{}")),
    Some(("fire", r#"{"transition": "Retry"}"#)),
];

#[test]
fn every_request_is_answered_once_whatever_panics() {
    for code in CODE {
        for (method, params) in requests() {
            for before in BEFORE {
                let case = format!("{method} {params} after {before:?}, the {code} broken");
                let mut owner = loaded();
                if let Some((method, params)) = before {
                    send(&mut owner, method, &serde_json::from_str(params).unwrap());
                }
                let mut params = params.clone();
                params["viewer"] = "anna".into();
                params["request_number"] = 1.into();
                BROKEN.set(code);
                let lines = catch_unwind(AssertUnwindSafe(|| send(&mut owner, method, &params)));
                let lines = lines.unwrap_or_else(|_| panic!("{case}: it ended the runner"));
                let answers: Vec<&Value> = lines.iter().filter(|line| line["id"] == "1").collect();
                let [answer] = answers[..] else {
                    panic!("{case}: {lines:#?}");
                };
                if ![
                    "load",
                    "reset",
                    "start",
                    "stop",
                    "advance",
                    "set_clock_rate",
                ]
                .contains(&method)
                {
                    continue;
                }
                // Its factory works out the keys of the tokens it seeds, and
                // writes its parameter and reads it back.
                if ["key", "deserialize", "serialize"].contains(&code)
                    && ["load", "reset"].contains(&method)
                {
                    assert_eq!(answer["error"]["code"], "load_failed", "{case}");
                    continue;
                }
                assert!(answer.get("result").is_some(), "{case}: {answer}");
                let again = send(&mut owner, method, &params);
                assert_eq!(again[0]["error"]["code"], "overtaken", "{case}");
            }
        }
    }
    BROKEN.set("");
}

/// The token is labelled by its type and has no fill where its style panics,
/// in a state, a listing and a landing alike; one with no JSON form is told
/// as text, and left out of a match.
#[test]
fn a_token_whose_own_code_panics_is_told_all_the_same() {
    let name = std::any::type_name::<Tok>();
    let in_place = |answer: &Value| answer["result"]["tokens"][0].clone();
    let filter = json!({"filter": {"function": "at_least", "key": "n", "value": 1}});

    let mut owner = loaded();
    BROKEN.set("debug");
    let listed = send(&mut owner, "get_place_tokens", &json!({"place": "In"}));
    assert_eq!(in_place(&listed[0])["label"], format!("<{name}>"));
    let state = send(&mut owner, "get_state", &json!({}));
    let hold = &state[0]["result"]["transitions"]["Hold"]["reserved"][0];
    let held = serde_json::to_string(hold).unwrap();
    assert!(held.contains(&format!("<{name}>")), "{held}");
    let lines = send(&mut owner, "fire", &json!({"transition": "Copy"}));
    let landed = lines.iter().find(|line| line["method"] == "landed");
    let produced = &landed.expect("it lands")["params"]["produced"][0];
    assert_eq!(produced["label"], format!("<{name}>"));
    let lines = send(&mut owner, "inject", &json!({"place": "In", "token": 5}));
    assert_eq!(lines[0]["params"]["label"], format!("<{name}>"));

    let mut owner = loaded();
    BROKEN.set("style");
    let listed = send(&mut owner, "get_place_tokens", &json!({"place": "In"}));
    assert_eq!(in_place(&listed[0])["label"], "Tok2");
    assert_eq!(in_place(&listed[0]).get("fill"), None);

    let mut owner = loaded();
    BROKEN.set("serialize");
    let told = send(&mut owner, "get_token", &json!({"id": "1"}));
    assert_eq!(told[0]["result"]["text"], "Tok2", "{told:#?}");
    let found = send(&mut owner, "query", &filter);
    let matched = &found[0]["result"]["matches"][0];
    assert_eq!(matched["place"], "In", "{found:#?}");
    assert_eq!(matched.get("json"), None);
    BROKEN.set("");
}
