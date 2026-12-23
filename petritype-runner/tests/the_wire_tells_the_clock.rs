//! The loaded net's clock on the wire: `load` names it, `reset` makes it
//! again, every state tells it directly after `running`, `advance` and
//! `set_clock_rate` move it and are followed by a `clock` notification, and
//! every instant and every real time the runner tells of a net is read
//! from that net's clock and its source of real time. No test sleeps: real
//! time is a `ManualTime` the test moves by hand.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{Clock, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, TakeArc};
use petritype_runner::protocol::{Request, State};
use petritype_runner::{Hosting, Input, LoadError, NetEntry, Outgoing, Owner, Params, StatusCell};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

/// The start of a simulated clock.
const START: &str = "2030-01-01T00:00:00.000Z";

fn start() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_893_456_000)
}

/// `Lamp [1] -Look->`: `Look` reads external state, asked again every ten
/// seconds, its guard false; and a subnet place `Shed` holding an empty
/// net.
fn lookout(_: &Params) -> Result<Net, LoadError> {
    lookout_on(None)
}

/// [`lookout`], its clock reading `source` for real time when given.
fn lookout_on(source: Option<&ManualTime>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    if let Some(source) = source {
        b.clock(Clock::real().source(source.clone()));
    }
    let lamp = b.place::<u32>("Lamp");
    b.seed(lamp, [1]);
    b.transition(
        "Look",
        (TakeArc::new(lamp).named("lamp"),),
        (),
        |_: Lent<u32>| {},
    )
    .guard(Guard::function("dark", ("lamp",), |_: &u32| false))
    .reads_external_state(ExternalState::new().recheck_every(Duration::from_secs(10)));
    b.subnet_place("Shed", NetBuilder::new().build()?);
    Ok(b.build()?)
}

/// `Inbox -Echo-> Out`, run around the clock, with nothing in it.
fn watcher(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.transition(
        "Echo",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
    /// Whether each request is followed while a firing is in flight.
    follow: bool,
}

impl H {
    fn over(nets: Vec<NetEntry>) -> H {
        let mut owner = Owner::new(nets, StatusCell::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        H {
            owner,
            wakes,
            next: 0,
            follow: true,
        }
    }

    fn lookout() -> H {
        H::over(vec![
            NetEntry::new("lookout", lookout),
            NetEntry::new("watcher", watcher).hosting(Hosting::Continuous),
        ])
    }

    /// Feeds `input` and hands back each line as written.
    fn raw(&mut self, input: Input) -> Vec<String> {
        settle(&mut self.owner, &self.wakes, input, self.follow)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(line),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send_raw(&mut self, method: &str, params: Value) -> Vec<String> {
        self.next += 1;
        self.raw(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.send_raw(method, params)
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().unwrap();
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }

    fn error(&mut self, method: &str, params: Value) -> String {
        let lines = self.send(method, params);
        lines.last().unwrap()["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("{method}: an error, not {lines:#?}"))
            .to_owned()
    }

    fn load(&mut self, net: &str, clock: Option<Value>) -> Vec<Value> {
        let mut params = json!({"net": net, "threads": 2});
        if let Some(clock) = clock {
            params["clock"] = clock;
        }
        self.send("load", params)
    }

    fn clock(&mut self) -> Value {
        self.result("get_state", json!({}))["clock"].clone()
    }
}

fn simulated(rate: Option<Value>) -> Value {
    let mut clock = json!({"kind": "simulated", "start": START});
    if let Some(rate) = rate {
        clock["rate"] = rate;
    }
    clock
}

// ----- E1, E2: load, reset and the state ----------------------------------------

/// Without a `clock`, or with `{"kind": "real"}`, the clock is real; a
/// simulated one starts where it is told, at rate 0 unless given one. Real
/// time is a `ManualTime` that never moves, so a clock at rate 2 still
/// reads its start when the state is asked for.
#[test]
fn a_load_names_the_clock() {
    let hand = ManualTime::new(start());
    let mut h = H::over(vec![NetEntry::new("lookout", move |_: &Params| {
        lookout_on(Some(&hand))
    })]);
    h.load("lookout", None);
    let clock = h.clock();
    assert_eq!(clock["kind"], "real");
    assert!(clock["now"].is_string());
    // `Look`'s recheck is due ten seconds after the load's reading.
    assert!(clock["next_due"].is_string(), "{clock}");
    assert_eq!(clock.as_object().unwrap().len(), 3, "no rate: {clock}");
    h.load("lookout", Some(json!({"kind": "real"})));
    assert_eq!(h.clock()["kind"], "real");
    h.load("lookout", Some(simulated(None)));
    assert_eq!(
        h.clock(),
        json!({"kind": "simulated", "now": START, "rate": 0, "next_due": "2030-01-01T00:00:10.000Z"})
    );
    h.load("lookout", Some(simulated(Some(json!(60)))));
    let clock = h.clock();
    assert_eq!(
        (&clock["kind"], &clock["rate"]),
        (&json!("simulated"), &json!(60))
    );
    h.load(
        "lookout",
        Some(json!({"kind": "simulated", "start": "2030-01-01T00:00:00Z", "rate": null})),
    );
    assert_eq!(
        h.clock(),
        json!({"kind": "simulated", "now": START, "rate": 0, "next_due": "2030-01-01T00:00:10.000Z"}),
        "an instant without its fraction, and a null rate absent"
    );
    // A key the protocol does not know is ignored (PROTOCOL.md §2).
    h.load(
        "lookout",
        Some(json!({"kind": "simulated", "start": START, "rate": 2, "speed": 3})),
    );
    assert_eq!(
        h.clock(),
        json!({"kind": "simulated", "now": START, "rate": 2, "next_due": "2030-01-01T00:00:10.000Z"})
    );
    h.load("lookout", Some(json!({"kind": "real", "colour": "red"})));
    assert_eq!(h.clock()["kind"], "real");
}

/// Any other `clock` is `invalid_params`, and the net loaded before stays.
#[test]
fn a_load_refuses_any_other_clock() {
    let mut h = H::lookout();
    h.load("lookout", Some(simulated(Some(json!(2)))));
    for clock in [
        json!("real"),
        json!({}),
        json!({"kind": "fast"}),
        json!({"kind": "simulated"}),
        json!({"kind": "simulated", "start": "2030-01-01"}),
        json!({"kind": "simulated", "start": "2030-01-01T00:00:00.000+00:00"}),
        json!({"kind": "simulated", "start": "1969-12-31T23:59:59.000Z"}),
        json!({"kind": "simulated", "start": START, "rate": -1}),
        json!({"kind": "simulated", "start": START, "rate": "60"}),
        json!({"kind": "real", "rate": 1}),
        json!({"kind": "real", "start": START}),
        json!({"kind": "real", "start": START, "colour": "red"}),
    ] {
        let lines = h.load("watcher", Some(clock.clone()));
        assert_eq!(
            lines.last().unwrap()["error"]["code"],
            "invalid_params",
            "{clock}: {lines:#?}"
        );
    }
    assert_eq!(h.clock()["rate"], 2, "the lookout as it was loaded");
}

/// `Inbox [1] -Approve->`, its one firing reserved by the factory before
/// the net is handed back.
fn reserving(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1]);
    b.transition(
        "Approve",
        (TakeArc::new(inbox).named("inbox"),),
        (),
        |_: Lent<u32>| {},
    )
    .waits_for_launch();
    let mut net = b.build()?;
    net.step().expect("Approve is reserved");
    Ok(net)
}

/// A factory that hands back a net with a firing reserved or in flight:
/// the clock a `load` names is given to a net at rest, so the request is
/// refused as one whose parameters cannot be met, and says why.
#[test]
fn a_load_gives_a_clock_only_to_a_net_at_rest() {
    let mut h = H::over(vec![NetEntry::new("reserving", reserving)]);
    let lines = h.load("reserving", Some(simulated(None)));
    let error = &lines.last().unwrap()["error"];
    assert_eq!(error["code"], "invalid_params", "{lines:#?}");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("reserved, in flight or between tries") && message.contains("at rest"),
        "{message}"
    );
}

/// An instant the wire gives is accepted when given back, whatever its
/// year, up to the last a clock keeps: the one a clock is loaded at, and
/// `next_due`, ten seconds on, as `Look` is asked again.
#[test]
fn an_instant_given_is_accepted_when_given_back() {
    let mut h = H::lookout();
    for (from, due) in [
        ("2255-06-05T23:47:34.741Z", "2255-06-05T23:47:44.741Z"),
        ("4255-11-25T01:22:57.663Z", "4255-11-25T01:23:07.663Z"),
        ("6400-02-29T23:59:59.999Z", "6400-03-01T00:00:09.999Z"),
        ("9999-12-31T23:59:49.999Z", "9999-12-31T23:59:59.999Z"),
    ] {
        h.load("lookout", Some(json!({"kind": "simulated", "start": from})));
        let clock = h.clock();
        assert_eq!(
            (&clock["now"], &clock["next_due"]),
            (&json!(from), &json!(due))
        );
        let moved = h.result("advance", json!({"to": clock["next_due"]}));
        assert_eq!(moved["now"], due);
        let moved = h.result("advance", json!({"to": moved["now"]}));
        assert_eq!(moved["now"], due, "to where it is");
    }
}

/// A `reset` makes the clock again as it was loaded: a simulated one back
/// at its start, at the rate it was loaded with. Real time is a
/// `ManualTime` that never moves, so the clock at rate 0.5 still reads its
/// start when the state is asked for after the reset.
#[test]
fn a_reset_makes_the_clock_again_as_loaded() {
    let hand = ManualTime::new(start());
    let mut h = H::over(vec![NetEntry::new("lookout", move |_: &Params| {
        lookout_on(Some(&hand))
    })]);
    h.load("lookout", Some(simulated(Some(json!(0.5)))));
    h.result("set_clock_rate", json!({"rate": 0}));
    h.result("advance", json!({"to": "2030-01-01T00:00:05.000Z"}));
    assert_eq!(h.clock()["now"], "2030-01-01T00:00:05.000Z");
    h.result("reset", json!({}));
    assert_eq!(
        h.clock(),
        json!({"kind": "simulated", "now": START, "rate": 0.5, "next_due": "2030-01-01T00:00:10.000Z"})
    );
}

/// Every state tells the clock directly after `running`, a whole rate
/// without a fraction; a net inside tells the loaded net's.
#[test]
fn every_state_tells_the_clock_after_running() {
    let mut h = H::lookout();
    h.load("lookout", Some(simulated(None)));
    // The answer is written with its keys in order; a state as its type
    // writes it has the clock after `running`.
    let state: State = serde_json::from_value(h.result("get_state", json!({}))).unwrap();
    let written = serde_json::to_string(&state).unwrap();
    assert!(
        written.contains(&format!(
            r#""running":false,"running_stamp":0,"clock":{{"kind":"simulated","now":"{START}","rate":0,"next_due":"2030-01-01T00:00:10.000Z"}},"topology""#
        )),
        "{written}"
    );
    let inner = h.result("get_state", json!({"path": [{"place": "Shed"}]}));
    assert_eq!(
        inner["clock"],
        json!({"kind": "simulated", "now": START, "rate": 0, "next_due": "2030-01-01T00:00:10.000Z"}),
        "the loaded net's clock, and what is next due in its tree"
    );
    h.result("set_clock_rate", json!({"rate": 0.25}));
    let line = h.send_raw("get_state", json!({})).pop().unwrap();
    assert!(line.contains(r#""rate":0.25}"#), "{line}");
    h.result("set_clock_rate", json!({"rate": 2.0}));
    let line = h.send_raw("get_state", json!({})).pop().unwrap();
    assert!(
        line.contains(r#""rate":2}"#),
        "a whole number without a fraction: {line}"
    );
}

// ----- E3 to E6: advance and set_clock_rate ----------------------------------------

/// `advance` by seconds, to an instant, or to the next time anything is
/// due: the answer is the reading, after a `clock` notification. On a clock
/// that stands still it goes no further than what is due, `Look`'s recheck
/// ten seconds after it was last asked: at the load, at each reading, and
/// at the look the runner takes after each change of the clock, before its
/// `clock` line, which tells the recheck that look set. So no advance is
/// refused for a recheck the clock came to. A refusal changes nothing and
/// tells nothing.
#[test]
fn advance_moves_the_clock_and_tells_it() {
    let mut h = H::lookout();
    h.load("lookout", Some(simulated(None)));
    let lines = h.send("advance", json!({"by": 1.5}));
    assert_eq!(
        lines[0],
        json!({"method": "clock", "params": {"now": "2030-01-01T00:00:01.500Z", "rate": 0,
               "next_due": "2030-01-01T00:00:11.500Z", "marking_stamp": 0,
               "running": false, "running_stamp": 0}}),
        "the look after the advance asked `Look` again"
    );
    assert_eq!(
        lines.last().unwrap()["result"],
        json!({"now": "2030-01-01T00:00:01.500Z", "running": false, "running_stamp": 0})
    );
    assert_eq!(lines.len(), 2, "{lines:#?}");
    let lines = h.send("advance", json!({"to": "2030-01-01T00:00:12.000Z"}));
    assert_eq!(lines.len(), 1, "a refusal tells nothing: {lines:#?}");
    assert_eq!(lines[0]["error"]["code"], "due_first");
    let message = lines[0]["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("\"Look\"") && message.contains("2030-01-01T00:00:11.500Z"),
        "names what is due and when: {message}"
    );
    assert_eq!(
        h.result("advance", json!({})),
        json!({"now": "2030-01-01T00:00:11.500Z", "running": false, "running_stamp": 0}),
        "to the next time anything is due"
    );
    assert_eq!(
        h.result("advance", json!({"by": 0.001})),
        json!({"now": "2030-01-01T00:00:11.501Z", "running": false, "running_stamp": 0}),
        "the recheck the clock came to was asked at the look after it"
    );
    assert_eq!(
        h.result("advance", json!({"to": "2030-01-01T00:00:20Z"})),
        json!({"now": "2030-01-01T00:00:20.000Z", "running": false, "running_stamp": 0})
    );
    h.result("get_state", json!({}));
    for params in [
        json!({"to": "2030-01-01T00:00:00.000Z"}),
        json!({"to": "1969-12-31T23:59:59.999Z"}),
        json!({"to": "soon"}),
        json!({"to": 5}),
        json!({"by": -1}),
        json!({"by": "5"}),
        json!({"by": 1e12}),
        json!({"to": "2030-01-02T00:00:00.000Z", "by": 1}),
    ] {
        assert_eq!(
            h.error("advance", params.clone()),
            "invalid_params",
            "{params}"
        );
    }
    assert_eq!(
        h.clock()["now"],
        "2030-01-01T00:00:20.000Z",
        "nothing moved"
    );
}

/// With nothing due, an `advance` to the next time anything is due is
/// `invalid_params`.
#[test]
fn advance_with_nothing_due_is_refused() {
    let mut h = H::lookout();
    h.load("watcher", Some(simulated(None)));
    assert_eq!(h.error("advance", json!({})), "invalid_params");
}

/// `set_clock_rate` is told as an advance is: the runner looks at the net,
/// asking `Look` again, then tells `clock`, with the recheck that look set,
/// and answers the reading and the rate, one reading for the line and the
/// answer. Real time is a `ManualTime` moved by hand.
#[test]
fn set_clock_rate_changes_the_rate_and_tells_it() {
    let hand = ManualTime::new(start());
    let source = hand.clone();
    let mut h = H::over(vec![NetEntry::new("lookout", move |_: &Params| {
        lookout_on(Some(&source))
    })]);
    h.load("lookout", Some(simulated(None)));
    let lines = h.send_raw("set_clock_rate", json!({"rate": 60}));
    assert!(
        lines[0].contains(&format!(
            r#""params":{{"now":"{START}","rate":60,"next_due":"2030-01-01T00:00:10.000Z","#
        )),
        "{lines:#?}"
    );
    assert!(
        lines.last().unwrap().contains(&format!(
            r#""result":{{"now":"{START}","rate":60,"running":false,"running_stamp":0}}"#
        )),
        "{lines:#?}"
    );
    assert_eq!(lines.len(), 2, "{lines:#?}");
    // A tenth of a second on the source is six seconds on the clock.
    hand.move_on(Duration::from_millis(100));
    let lines = h.send("set_clock_rate", json!({"rate": 1}));
    assert_eq!(
        lines[0],
        json!({"method": "clock", "params": {"now": "2030-01-01T00:00:06.000Z", "rate": 1,
               "next_due": "2030-01-01T00:00:16.000Z", "marking_stamp": 0,
               "running": false, "running_stamp": 0}}),
        "the look after the change asked `Look` again"
    );
    assert_eq!(
        lines[1]["result"],
        json!({"now": "2030-01-01T00:00:06.000Z", "rate": 1,
               "running": false, "running_stamp": 0})
    );
    assert_eq!(lines.len(), 2, "{lines:#?}");
    for params in [json!({}), json!({"rate": -1}), json!({"rate": "fast"})] {
        assert_eq!(
            h.error("set_clock_rate", params.clone()),
            "invalid_params",
            "{params}"
        );
    }
    assert_eq!(h.clock()["rate"], 1);
}

/// `Lamp [1] -Look->`, with no timed transition: `Look` reads external
/// state, whether `dark` holds, asked again every ten seconds.
fn porch(dark: &Arc<AtomicBool>) -> NetEntry {
    let dark = dark.clone();
    NetEntry::new("porch", move |_: &Params| {
        let mut b = NetBuilder::new();
        let lamp = b.place::<u32>("Lamp");
        b.seed(lamp, [1]);
        let dark = dark.clone();
        b.transition(
            "Look",
            (TakeArc::new(lamp).named("lamp"),),
            (),
            |_: Lent<u32>| {},
        )
        .guard(Guard::function("dark", ("lamp",), move |_: &u32| {
            dark.load(Ordering::SeqCst)
        }))
        .reads_external_state(ExternalState::new().recheck_every(Duration::from_secs(10)));
        Ok(b.build()?)
    })
}

/// The methods of `lines`, an answer as `answer`.
fn methods(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .map(|line| line["method"].as_str().unwrap_or("answer"))
        .collect()
}

/// After each change of the clock, an `advance`, a `set_clock_rate` or a
/// run's own advance, the runner looks at the net as a reading does, in a
/// tree with no timed transition too: the recheck the clock came to is
/// asked then, `clock` tells what is next due after that look, and the
/// `enabled` the look changed follows it, before the answer and before
/// anything the run does next.
#[test]
fn every_change_of_the_clock_looks_at_the_net_in_any_tree() {
    let dark = Arc::new(AtomicBool::new(false));
    let mut h = H::over(vec![porch(&dark)]);
    h.load("porch", Some(simulated(None)));
    dark.store(true, Ordering::SeqCst);
    let lines = h.send("advance", json!({}));
    assert_eq!(
        methods(&lines),
        ["clock", "enabled", "answer"],
        "{lines:#?}"
    );
    assert_eq!(
        lines[0]["params"]["next_due"], "2030-01-01T00:00:20.000Z",
        "the recheck the look set"
    );
    assert_eq!(lines[1]["params"]["transitions"]["Look"]["firable"], true);
    assert_eq!(lines[2]["result"]["now"], "2030-01-01T00:00:10.000Z");

    dark.store(false, Ordering::SeqCst);
    let lines = h.send("set_clock_rate", json!({"rate": 0}));
    assert_eq!(
        methods(&lines),
        ["clock", "enabled", "answer"],
        "{lines:#?}"
    );
    assert_eq!(
        lines[1]["params"]["transitions"]["Look"]["enabling_degree"],
        0
    );

    // A run at rest advances to the recheck and then to `until`, and looks
    // after each advance, before its `clock`.
    let lines = h.send("start", json!({"until": "2030-01-01T00:00:25.000Z"}));
    assert_eq!(
        methods(&lines),
        ["answer", "clock", "clock", "execution_stopped"],
        "{lines:#?}"
    );
    let told: Vec<(&Value, &Value)> = lines[1..3]
        .iter()
        .map(|line| (&line["params"]["now"], &line["params"]["next_due"]))
        .collect();
    assert_eq!(
        told,
        [
            (
                &json!("2030-01-01T00:00:20.000Z"),
                &json!("2030-01-01T00:00:30.000Z")
            ),
            (
                &json!("2030-01-01T00:00:25.000Z"),
                &json!("2030-01-01T00:00:35.000Z")
            ),
        ]
    );
    assert_eq!(lines[3]["params"]["reason"], "until_reached");
}

/// The real clock is moved by nobody.
#[test]
fn the_real_clock_is_not_simulated() {
    let mut h = H::lookout();
    h.load("lookout", None);
    assert_eq!(h.error("advance", json!({"by": 1})), "clock_not_simulated");
    assert_eq!(h.error("advance", json!({})), "clock_not_simulated");
    assert_eq!(
        h.error("set_clock_rate", json!({"rate": 2})),
        "clock_not_simulated"
    );
}

/// Both act on the loaded net's clock, and take no address of a net inside.
#[test]
fn the_clock_is_moved_on_the_loaded_net() {
    let mut h = H::lookout();
    h.load("lookout", Some(simulated(None)));
    let shed = json!([{"place": "Shed"}]);
    assert_eq!(
        h.error("advance", json!({"by": 1, "path": shed.clone()})),
        "invalid_params"
    );
    assert_eq!(
        h.error("set_clock_rate", json!({"rate": 1, "path": shed})),
        "invalid_params"
    );
    assert_eq!(
        h.error("advance", json!({"by": 1, "nested_id": "1"})),
        "invalid_params"
    );
}

// ----- the instants and real times the runner tells --------------------------------

/// Every instant the runner tells is the clock's reading as it tells it:
/// after an `advance`, what the same input then makes happen is told on the
/// clock it reached. Here the advance brings `Look`'s recheck; asked again,
/// it is lit now and fires inline within the run's next turn, and the net's
/// progress is at the instant advanced to.
#[test]
fn what_follows_an_advance_is_told_on_the_clock_it_reached() {
    let lit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = std::sync::Arc::clone(&lit);
    let entry = NetEntry::new("porch", move |_: &Params| {
        let mut b = NetBuilder::new();
        let lamp = b.place::<u32>("Lamp");
        b.seed(lamp, [1]);
        let lit = std::sync::Arc::clone(&seen);
        b.transition(
            "Look",
            (TakeArc::new(lamp).named("lamp"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .guard(Guard::function("lit", ("lamp",), move |_: &u32| {
            lit.load(std::sync::atomic::Ordering::SeqCst)
        }))
        .reads_external_state(ExternalState::new().recheck_every(Duration::from_secs(10)));
        Ok(b.build()?)
    })
    .hosting(Hosting::Continuous);
    let mut h = H::over(vec![entry]);
    h.load("porch", Some(simulated(None)));
    let lines = h.send("start", json!({}));
    assert!(
        lines.iter().any(|line| line["method"] == "idle"),
        "dark, and idle: {lines:#?}"
    );
    lit.store(true, std::sync::atomic::Ordering::SeqCst);
    let lines = h.send("advance", json!({"to": "2030-01-01T00:00:10.000Z"}));
    assert!(
        lines.iter().any(|line| line["method"] == "landed"),
        "landed with the advance: {lines:#?}"
    );
    assert_eq!(
        h.result("get_state", json!({}))["progress"]["last_progress_at"],
        "2030-01-01T00:00:10.000Z"
    );
}

/// `idle_since` is the net's clock's reading.
#[test]
fn idle_since_is_on_the_net_s_clock() {
    let mut h = H::lookout();
    h.load("watcher", Some(simulated(None)));
    let lines = h.send("start", json!({}));
    let idle = lines
        .iter()
        .find(|line| line["method"] == "idle")
        .expect("idle");
    assert_eq!(idle["params"]["idle_since"], START);
}

/// A firing's limit, the wake of the runner for it and its `duration_ms`
/// are counted on the source of real time of the net's clock, and when the
/// net last made progress is on the clock: a net whose factory gives its
/// clock a source moved by hand times its firings by that source.
#[test]
fn real_time_is_read_from_the_net_s_source() {
    let hand = ManualTime::new(start());
    let gate = Gate::new();
    let (held, source) = (gate.clone(), hand.clone());
    let entry = NetEntry::new("workshop", move |_: &Params| {
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(source.clone()));
        let job = b.place::<u32>("Job");
        let done = b.place::<u32>("Done");
        b.seed(job, [1, 2]);
        let gate = held.clone();
        b.transition(
            "Work",
            (TakeArc::new(job).named("job"),),
            (done.named("done").passing_on("job"),),
            move |n: Lent<u32>| {
                gate.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(Duration::from_secs(3_600));
        Ok(b.build()?)
    });
    let mut h = H::over(vec![entry]);
    h.follow = false;
    h.load("workshop", None);
    assert_eq!(
        h.clock()["now"],
        "2030-01-01T00:00:00.000Z",
        "the source's time of day"
    );

    let lines = h.send("fire", json!({"transition": "Work"}));
    assert_eq!(lines[0]["params"]["launched_at"], START);
    assert_eq!(h.owner.wake_in(), Some(Duration::from_secs(3_600)));
    hand.move_on(Duration::from_secs(1_000));
    assert_eq!(h.owner.wake_in(), Some(Duration::from_secs(2_600)));
    gate.let_one();
    h.wakes.take(1);
    let landed = h.raw(Input::Returned);
    assert!(
        landed
            .iter()
            .any(|line| line.contains(r#""method":"landed""#)),
        "{landed:#?}"
    );
    let entry = &h.result("get_log", json!({}))["entries"][0];
    assert_eq!(
        entry["duration_ms"], 1_000_000.0,
        "a thousand seconds on the source"
    );
    assert_eq!(
        h.result("get_state", json!({}))["progress"]["last_progress_at"],
        "2030-01-01T00:16:40.000Z"
    );

    // The second runs out of time on the source, and a tick fails it.
    h.send("fire", json!({"transition": "Work"}));
    hand.move_on(Duration::from_secs(3_600));
    assert_eq!(h.owner.wake_in(), Some(Duration::ZERO));
    let lines: Vec<Value> = h
        .raw(Input::Tick)
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let failed = lines
        .iter()
        .find(|line| line["method"] == "failed")
        .unwrap_or_else(|| panic!("failed: {lines:#?}"));
    assert_eq!(failed["params"]["kind"], "timed_out");
    gate.open();
}
