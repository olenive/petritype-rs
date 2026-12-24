//! A viewer numbers its driving requests, those that change the net or
//! whether it runs, with `viewer` and `request_number`. One numbered at or
//! below the highest the runner has applied from that viewer is refused
//! `overtaken` before anything else it asks is looked at, and changes
//! nothing; a request with neither param is applied as it arrives
//! (PROTOCOL.md §6.7).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use petritype::control::Control;
use petritype::{
    Clock, Event, Guard, Lent, ManualTime, Net, NetBuilder, Observing, Priority, Stepping, TakeArc,
    Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Hosting, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

/// 2^53 - 1, the highest number a request may carry.
const LARGEST: u64 = 9_007_199_254_740_991;

/// `In -Move-> Out` with nothing in `In`, which the wire may put tokens
/// into: a run of it idles.
fn desk(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let (input, out) = (b.place::<u32>("In"), b.place::<u32>("Out"));
    b.port(input);
    b.serializable(input);
    b.transition(
        "Move",
        (TakeArc::new(input).named("x"),),
        (out.named("y"),),
        |x: Lent<u32>| (*x,),
    )
    .inline();
    Ok(b.build()?)
}

/// `Tanks` holds a net whose `Level` takes amounts from the wire, keyed by
/// their sum, which panics below empty.
fn tanks(_: &Params) -> Result<Net, LoadError> {
    let mut inner = NetBuilder::new();
    let level = inner.place::<i64>("Level");
    inner.port(level);
    inner.serializable(level);
    inner.seed(level, [1]);
    let tank = inner.build()?;
    let mut b = NetBuilder::new();
    b.exposed();
    let tanks = b.place_nested::<Net>("Tanks");
    b.stepping(tanks, Stepping::Passive);
    b.key(tanks, "level", move |tank: &Net| {
        let total: i64 = tank
            .tokens(level.id())
            .map(|(id, _)| *tank.token::<i64>(level.id(), id).expect("an amount"))
            .sum();
        assert!(total >= 0, "a tank below empty");
        total
    });
    b.seed(tanks, [tank]);
    without_checks(b)
}

/// `Ship`, inline, three at once, takes the parcels 1, 2 and 3; its guard
/// panics for the parcel `at`.
fn shipping(at: u32) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let (parcels, shipped) = (b.place::<u32>("Parcels"), b.place::<u32>("Shipped"));
    b.seed(parcels, [1, 2, 3]);
    b.transition(
        "Ship",
        (TakeArc::new(parcels).named("parcel"),),
        (shipped.named("shipped"),),
        |parcel: Lent<u32>| (*parcel,),
    )
    .guard(Guard::function("fits", ("parcel",), move |parcel: &u32| {
        assert!(*parcel != at, "the guard fails");
        true
    }))
    .auto_concurrency(3)
    .inline();
    without_checks(b)
}

/// `Move`, inline, which the control `move` fires, in a net whose observer
/// panics as it is told of the landing.
fn watched(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let (from, to) = (b.place::<u32>("In"), b.place::<u32>("Out"));
    b.seed(from, [1]);
    let moved = b
        .transition(
            "Move",
            (TakeArc::new(from).named("x"),),
            (to.named("y"),),
            |x: Lent<u32>| (*x,),
        )
        .inline()
        .id();
    b.control(Control::fire("move", "Move", moved));
    let mut net = without_checks(b)?;
    net.observe_with(
        |event, _, _| assert!(!matches!(event, Event::Landed { .. }), "seen Landed"),
        Observing {
            stop_on_failure: true,
            ..Observing::default()
        },
    );
    Ok(net)
}

/// `Ring`, twice at once, each on a thread of its own, held at `gate`.
fn bells(gate: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let (bells, rung) = (b.place::<u32>("Bells"), b.place::<u32>("Rung"));
    b.seed(bells, [1, 2]);
    let held = gate.clone();
    b.transition(
        "Ring",
        (TakeArc::new(bells).named("x"),),
        (rung.named("y"),),
        move |x: Lent<u32>| {
            held.pass();
            (*x,)
        },
    )
    .auto_concurrency(2);
    Ok(b.build()?)
}

/// Whether the system refuses the threads [`retried`] asks for. One test
/// alone has it refuse any.
static REFUSING: AtomicBool = AtomicBool::new(false);

/// Starts a thread for a transition function, unless [`REFUSING`] says the
/// system refuses one.
fn refusing_starter(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    if REFUSING.load(Ordering::SeqCst) {
        return Err(std::io::Error::other("no threads here"));
    }
    std::thread::spawn(work);
    Ok(())
}

/// `Work`, inline or on a thread that [`refusing_starter`] starts, fails
/// its first try, the next due a second after; `Rest` has nothing to take;
/// and `Odd`, once switched on, fails every choice, its priority no number.
/// Real time read on `hand`.
fn retried(hand: &ManualTime, inline: bool) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let (jobs, nothing) = (b.place::<u32>("Jobs"), b.place::<u32>("Nothing"));
    let more = b.place::<u32>("More");
    b.seed(jobs, [1]);
    b.seed(more, [1]);
    let failed = AtomicBool::new(false);
    let mut work = b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (),
        move |_: Lent<u32>| assert!(failed.swap(true, Ordering::SeqCst), "not yet"),
    );
    work.tries(2)
        .wait_between_tries(Timing::after(Duration::from_secs(1)));
    if inline {
        work.inline();
    }
    b.transition(
        "Rest",
        (TakeArc::new(nothing).named("x"),),
        (),
        |_: Lent<u32>| {},
    );
    let odd = b
        .transition(
            "Odd",
            (TakeArc::new(more).named("x"),),
            (),
            |_: Lent<u32>| {},
        )
        .priority(Priority::function("odd", ("x",), |_: &u32| f64::NAN))
        .id();
    let mut net = b.build()?;
    net.switch_off(odd).expect("a transition of its own");
    net.set_thread_starter(refusing_starter);
    Ok(net)
}

/// The net `b` builds, not checking what it keeps: the check asks the
/// functions too.
fn without_checks(b: NetBuilder) -> Result<Net, LoadError> {
    let mut net = b.build()?;
    net.check_kept_answers(false);
    Ok(net)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    hand: ManualTime,
    next: u64,
}

impl H {
    /// An owner of every net here, none loaded.
    fn new() -> H {
        let gate = Gate::new();
        let held = gate.clone();
        let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
        let (inline, threaded) = (hand.clone(), hand.clone());
        let nets = vec![
            NetEntry::new("desk", desk).hosting(Hosting::Continuous),
            NetEntry::new("tanks", tanks),
            NetEntry::new("shipping 1", |_: &Params| shipping(1)),
            NetEntry::new("shipping 2", |_: &Params| shipping(2)),
            NetEntry::new("shipping 3", |_: &Params| shipping(3)),
            NetEntry::new("watched", watched),
            NetEntry::new("bells", move |_: &Params| bells(&held)),
            NetEntry::new("retried", move |_: &Params| retried(&inline, true)),
            NetEntry::new("retried on a thread", move |_: &Params| {
                retried(&threaded, false)
            }),
            NetEntry::new("broken", |_: &Params| -> Result<Net, LoadError> {
                Err(LoadError::Other("it does not build".into()))
            }),
        ];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        H {
            owner,
            wakes,
            gate,
            hand,
            next: 0,
        }
    }

    fn loaded(net: &str) -> H {
        let mut h = H::new();
        let lines = h.send("load", json!({"net": net}));
        assert_eq!(tags(&lines), ["load_progress", "reloaded", "result"]);
        h
    }

    fn feed(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.feed(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    /// The highest number applied from `viewer`, 0 for none, as the refusal
    /// of a request numbered below any other tells it. Such a request is
    /// never applied: it asks for a transition no net has.
    fn highest(&mut self, viewer: &str) -> u64 {
        let lines = self.send(
            "fire",
            numbered(viewer, 1, json!({"transition": "Nowhere"})),
        );
        let (code, data) = refusal(&lines);
        match code.as_str() {
            "unknown_transition" => 0,
            _ => data["last_applied"].as_u64().expect("the highest applied"),
        }
    }
}

/// `params` with a number.
fn numbered(viewer: &str, number: u64, mut params: Value) -> Value {
    params["viewer"] = viewer.into();
    params["request_number"] = number.into();
    params
}

/// The code of a request answered with an error alone, nothing told before
/// it, and its `data`, `null` for none.
fn refusal(lines: &[Value]) -> (String, Value) {
    let [line] = lines else {
        panic!("one line: {lines:#?}");
    };
    let code = line["error"]["code"].as_str();
    let code = code.unwrap_or_else(|| panic!("a refusal: {line}"));
    (code.to_owned(), line["error"]["data"].clone())
}

/// A refusal by the code `code`, with no `data`.
fn refused(code: &str) -> (String, Value) {
    (code.to_owned(), Value::Null)
}

fn overtaken(last_applied: u64, running: bool, running_stamp: u64) -> (String, Value) {
    (
        "overtaken".to_owned(),
        json!({"last_applied": last_applied, "running": running, "running_stamp": running_stamp}),
    )
}

/// Each line's `method`, `result` for an answer and its code for a refusal.
fn tags(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .map(|line| {
            line["method"]
                .as_str()
                .or(line["error"]["code"].as_str())
                .unwrap_or("result")
        })
        .collect()
}

/// `running` and `running_stamp` as each of `lines` tells them.
fn runs(lines: &[Value]) -> Vec<(bool, u64)> {
    lines
        .iter()
        .map(|line| {
            let body = line.get("params").unwrap_or(&line["result"]);
            body["running"]
                .as_bool()
                .zip(body["running_stamp"].as_u64())
                .unwrap_or_else(|| panic!("not both told: {line}"))
        })
        .collect()
}

/// The requests the recording `07_shop` ends with, after a `start` and a
/// `stop` with no number.
#[test]
fn a_viewer_s_requests_are_applied_in_its_order_and_an_overtaken_one_is_refused() {
    let mut h = H::loaded("desk");
    h.send("start", json!({}));
    h.send("stop", json!({}));

    let lines = h.send("start", numbered("anna", 2, json!({})));
    assert_eq!(tags(&lines), ["result", "idle"]);
    assert_eq!(runs(&lines), [(true, 3); 2]);
    let lines = h.send("stop", numbered("anna", 1, json!({})));
    assert_eq!(refusal(&lines), overtaken(2, true, 3));
    let lines = h.send("start", numbered("anna", 2, json!({})));
    assert_eq!(refusal(&lines), overtaken(2, true, 3), "a number repeated");
    let lines = h.send("stop", numbered("ben", 1, json!({})));
    assert_eq!(runs(&lines), [(false, 4)], "another viewer's lower number");
    let lines = h.send("stop", numbered("anna", 5, json!({})));
    assert_eq!(runs(&lines), [(false, 4)], "numbers may be left out");
    let nowhere = numbered("anna", 7, json!({"transition": "Nowhere"}));
    assert_eq!(
        refusal(&h.send("fire", nowhere)),
        refused("unknown_transition")
    );
    let token = numbered("anna", 6, json!({"place": "In", "token": 5}));
    assert_eq!(
        tags(&h.send("inject", token)),
        ["added", "enabled", "result"],
        "the number refused was not taken"
    );
    let lines = h.send("stop", json!({"viewer": "anna"}));
    assert_eq!(refusal(&lines), refused("invalid_params"));
    let lines = h.send("start", json!({"viewer": "anna", "request_number": "8"}));
    assert_eq!(refusal(&lines), refused("invalid_params"));
    let lines = h.send("get_log", numbered("anna", 1, json!({"after": 2})));
    assert_eq!(
        lines[0]["result"],
        json!({"entries": [], "running": false, "running_stamp": 4}),
        "a read ignores both"
    );
    let lines = h.send("reset", numbered("anna", 9, json!({})));
    assert_eq!(tags(&lines), ["reloaded", "result"]);
    let lines = h.send("start", numbered("anna", 8, json!({})));
    assert_eq!(
        refusal(&lines),
        overtaken(9, false, 4),
        "kept through the reset"
    );
    let lines = h.send("start", json!({}));
    assert_eq!(runs(&lines), [(true, 5); 2], "neither param");
    assert_eq!(runs(&h.send("stop", json!({}))), [(false, 6)]);
}

#[test]
fn an_overtaken_request_is_told_which_was_applied() {
    let mut h = H::loaded("desk");
    h.send("stop", numbered("k3v9", 6, json!({})));
    assert_eq!(
        h.send("start", numbered("k3v9", 5, json!({}))),
        [json!({"id": "3", "error": {
            "message": "request 5 of viewer \"k3v9\" is overtaken: its request 6 is applied already",
            "code": "overtaken",
            "data": {"last_applied": 6, "running": false, "running_stamp": 0},
        }})]
    );
}

#[test]
fn one_without_the_other_or_of_another_kind_is_refused() {
    let written: Value = serde_json::from_str("[5e0, 9007199254740992]").unwrap();
    let mut cases = vec![
        json!({"viewer": "anna"}),
        json!({"request_number": 1}),
        // A `null` is an absent field (PROTOCOL.md §2).
        json!({"viewer": "anna", "request_number": null}),
        json!({"viewer": null, "request_number": 1}),
    ];
    for viewer in [json!(""), json!("a".repeat(101)), json!(7), json!(["anna"])] {
        cases.push(json!({"viewer": viewer, "request_number": 1}));
    }
    for number in [
        json!(0),
        json!(-1),
        json!(LARGEST + 1),
        json!(5.0),
        written[0].clone(),
        written[1].clone(),
        json!(true),
        json!("5"),
        json!([5]),
    ] {
        cases.push(json!({"viewer": "anna", "request_number": number}));
    }
    for both in cases {
        let mut h = H::loaded("desk");
        let lines = h.send("start", both.clone());
        assert_eq!(refusal(&lines), refused("invalid_params"), "{both}");
        let mut nowhere = both.clone();
        nowhere["transition"] = "Nowhere".into();
        let lines = h.send("fire", nowhere);
        assert_eq!(refusal(&lines), refused("invalid_params"), "judged first");
        assert_eq!(runs(&h.send("stop", json!({}))), [(false, 0)], "{both}");
        assert_eq!(h.highest("anna"), 0, "{both}");
    }
}

/// `viewer` is counted in characters, neither in bytes nor in halves of
/// one.
#[test]
fn the_least_and_the_most_of_each_are_taken() {
    for (viewer, number) in [
        ("a".to_owned(), 1),
        ("a".repeat(100), LARGEST),
        ("\u{2603}".repeat(100), 2),
        ("\u{1F600}".repeat(100), 2),
    ] {
        let mut h = H::loaded("desk");
        let lines = h.send("stop", numbered(&viewer, number, json!({})));
        assert_eq!(tags(&lines), ["result"], "{viewer}");
        assert_eq!(h.highest(&viewer), number);
    }
}

#[test]
fn null_for_both_is_neither() {
    let mut h = H::loaded("desk");
    let lines = h.send("start", json!({"viewer": null, "request_number": null}));
    assert_eq!(tags(&lines), ["result", "idle"]);
}

/// Before a missing param, a net no runner carries and a net not loaded;
/// after the method's name and that its params are an object.
#[test]
fn a_number_is_judged_before_anything_else_the_request_asks() {
    let mut h = H::new();
    let lines = h.send("start", json!({"viewer": "anna"}));
    assert_eq!(refusal(&lines), refused("invalid_params"));
    let lines = h.send("start", numbered("anna", 1, json!({})));
    assert_eq!(refusal(&lines), refused("not_loaded"));
    h.send("load", numbered("anna", 1, json!({"net": "desk"})));
    for (method, params, own) in [
        ("inject", json!({}), "invalid_params"),
        ("load", json!({"net": "nowhere"}), "unknown_net"),
        ("start", json!({"path": []}), "invalid_params"),
        ("launch", json!({}), "invalid_params"),
    ] {
        let lines = h.send(method, numbered("anna", 1, params.clone()));
        assert_eq!(refusal(&lines), overtaken(1, false, 0), "{method}");
        let lines = h.send(method, numbered("anna", 2, params));
        assert_eq!(refusal(&lines), refused(own), "{method}");
    }
    let lines = h.send("nothing", numbered("anna", 1, json!({})));
    assert_eq!(refusal(&lines), refused("unknown_method"));
    let lines = h.send("start", json!(["anna", 1]));
    assert_eq!(refusal(&lines), refused("invalid_params"));
}

#[test]
fn the_numbers_are_kept_through_a_load_and_a_load_takes_one() {
    let mut h = H::new();
    h.send("load", numbered("anna", 3, json!({"net": "desk"})));
    let lines = h.send("load", numbered("anna", 2, json!({"net": "tanks"})));
    assert_eq!(refusal(&lines), overtaken(3, false, 0));
    let lines = h.send("load", numbered("anna", 4, json!({"net": "broken"})));
    assert_eq!(tags(&lines), ["load_progress", "load_failed"]);
    assert_eq!(h.highest("anna"), 3, "nothing was loaded");
    h.send("load", json!({"net": "tanks"}));
    assert_eq!(h.highest("anna"), 3);
}

#[test]
fn a_request_with_neither_param_takes_no_number_and_is_never_overtaken() {
    let mut h = H::loaded("desk");
    h.send("start", numbered("anna", 8, json!({})));
    assert_eq!(tags(&h.send("stop", json!({}))), ["result"]);
    assert_eq!(h.highest("anna"), 8);
}

#[test]
fn a_change_that_stands_though_a_key_failed_takes_its_number() {
    let mut h = H::loaded("tanks");
    let state = h.send("get_state", json!({}));
    let tank = &state[0]["result"]["marking"]["places"]["Tanks"]["tokens"][0];
    let into = json!({"place": "Level", "token": -10,
                      "nested_id": tank["nets"][0]["nested_id"]});
    let lines = h.send("inject", numbered("anna", 4, into));
    let (answer, told) = lines.split_last().unwrap();
    assert!(tags(told).contains(&"nested"), "{told:#?}");
    assert_eq!(answer["error"]["code"], "key_failed");
    assert_eq!(
        answer["error"]["data"],
        json!({"key": "level", "place": "Tanks", "token": tank["id"]})
    );
    assert_eq!(h.highest("anna"), 4);
}

#[test]
fn a_function_that_failed_after_a_launch_takes_the_number_and_before_any_none() {
    for (net, launched, applied) in [
        ("shipping 1", 0, 0),
        ("shipping 2", 1, 4),
        ("shipping 3", 2, 4),
    ] {
        let mut h = H::loaded(net);
        let lines = h.send("step", numbered("anna", 4, json!({})));
        let told = tags(&lines);
        let count = told.iter().filter(|tag| **tag == "launched").count();
        assert_eq!(count, launched, "{told:?}");
        assert_eq!(told.last(), Some(&"net_function_failed"));
        assert_eq!(h.highest("anna"), applied, "{net}");
    }
}

#[test]
fn a_press_that_failed_after_its_launch_takes_the_number() {
    let mut h = H::loaded("watched");
    let lines = h.send("press", numbered("anna", 4, json!({"control": "move"})));
    let told = tags(&lines);
    assert!(told.contains(&"launched"), "{told:?}");
    assert_eq!(told.last(), Some(&"net_function_failed"));
    assert_eq!(h.highest("anna"), 4);
}

/// Before its answer is written, so that one sent before it that arrives
/// now is refused.
#[test]
fn a_request_that_waits_is_applied_as_it_launches() {
    let mut h = H::loaded("bells");
    let lines = h.send("fire", numbered("anna", 4, json!({"wait": true})));
    assert_eq!(tags(&lines), ["launched", "enabled"], "its answer waits");
    let lines = h.send("fire", numbered("anna", 3, json!({})));
    assert_eq!(refusal(&lines), overtaken(4, false, 0));
    h.gate.open();
    h.wakes.take(1);
    let lines = h.feed(Input::Returned);
    assert_eq!(tags(&lines).last(), Some(&"result"));
    assert_eq!(h.highest("anna"), 4);
}

/// The first try, launched, was the request's: that its next gets no thread
/// takes nothing back.
#[test]
fn a_request_keeps_its_number_though_its_answer_is_an_error_later() {
    let mut h = H::loaded("retried on a thread");
    let fire = json!({"transition": "Work", "wait": true});
    let lines = h.send("fire", numbered("anna", 4, fire));
    assert_eq!(tags(&lines), ["launched", "enabled"], "its answer waits");
    h.wakes.take(1);
    assert!(tags(&h.feed(Input::Returned)).contains(&"try_failed"));
    REFUSING.store(true, Ordering::SeqCst);
    h.hand.move_on(Duration::from_secs(1));
    let lines = h.feed(Input::Tick);
    assert_eq!(tags(&lines).last(), Some(&"thread_unavailable"));
    assert_eq!(h.highest("anna"), 4);
}

/// The try due that the call launched first was an earlier request's.
#[test]
fn a_refusal_takes_no_number_though_its_call_launched_a_try_due_first() {
    let mut h = H::loaded("retried");
    h.send("fire", json!({"transition": "Work"}));
    h.hand.move_on(Duration::from_secs(1));
    let lines = h.send("fire", numbered("anna", 4, json!({"transition": "Rest"})));
    let told = tags(&lines);
    assert!(told.contains(&"try_launched"), "{told:?}");
    assert_eq!(told.last(), Some(&"not_enabled"));
    assert_eq!(h.highest("anna"), 0);
}

/// A choice the library refuses with an error, where a guard's panic went
/// out of the call: the due try it launched first is a launch of the
/// request's.
#[test]
fn a_choice_that_failed_takes_the_number_only_after_a_launch() {
    for (due, when, applied) in [(false, "before any launch", 0), (true, "after 1 launch", 4)] {
        let mut h = H::loaded("retried");
        h.send("fire", json!({"transition": "Work"}));
        h.send("switch_on", json!({"transition": "Odd"}));
        if due {
            h.hand.move_on(Duration::from_secs(1));
        }
        let lines = h.send("step", numbered("anna", 4, json!({})));
        let error = &lines.last().expect("an answer")["error"];
        assert_eq!(error["code"], "net_function_failed", "{lines:#?}");
        let words = error["message"].as_str().expect("words");
        assert!(words.contains(when), "{words}");
        assert_eq!(h.highest("anna"), applied, "{when}");
    }
}

/// Refused, it is a call still, as a read is: what has returned lands, and
/// a running net takes its next turn.
#[test]
fn an_overtaken_request_lands_what_has_returned_and_the_run_goes_on() {
    let mut h = H::loaded("bells");
    let lines = h.send("start", numbered("anna", 4, json!({})));
    assert!(tags(&lines).contains(&"launched"));
    h.gate.let_one();
    h.wakes.take(1);
    let lines = h.send("stop", numbered("anna", 3, json!({})));
    let told: Vec<&str> = tags(&lines)
        .into_iter()
        .filter(|tag| *tag != "enabled")
        .collect();
    assert_eq!(told, ["landed", "overtaken", "launched"]);
    h.gate.open();
    h.wakes.take(1);
}

/// `anna` stands while 999 others come after the last request of hers
/// applied, however many requests they send, and is forgotten at the
/// thousandth.
#[test]
fn a_viewer_is_kept_until_a_thousand_others_have_had_a_request_applied_since() {
    let mut h = H::loaded("desk");
    let stop = |h: &mut H, viewer: &str, number: u64| {
        let lines = h.send("stop", numbered(viewer, number, json!({})));
        assert_eq!(tags(&lines), ["result"], "{viewer} {number}");
    };
    stop(&mut h, "anna", 5);
    for other in 0..500 {
        stop(&mut h, &format!("early {other}"), 1);
    }
    stop(&mut h, "anna", 6);
    for other in 0..999 {
        stop(&mut h, &format!("late {other}"), 1);
        stop(&mut h, "late 0", other + 2);
    }
    assert_eq!(
        h.highest("anna"),
        6,
        "refused and refused again, she has had none applied since"
    );
    assert_eq!(h.highest("early 499"), 0, "the runner forgets");
    stop(&mut h, "the thousandth", 1);
    assert_eq!(h.highest("anna"), 0);
    assert_eq!((h.highest("late 1"), h.highest("the thousandth")), (1, 1));
}
