//! A `fire` that waits for its firing's end, on a clock that stands still,
//! answers with the firing between tries, unless its try is due and waits
//! for a thread a firing in flight may give back (`rules/firing.md` 27,
//! PROTOCOL.md §6.3 Tries): then the answer waits until that try launches,
//! and carries the try's end. The clock stands still, and a transition
//! function waits at a gate the test opens.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::{Lent, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params, StatusCell};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

/// The card was declined.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// A function on a thread that, the first time, waits at `gate` where given
/// and is declined; then hands its order on.
fn declined_first(gate: Option<Gate>) -> impl Fn(Lent<u32>) -> Result<(u32,), Declined> {
    let calls = Arc::new(Mutex::new(0));
    move |order: Lent<u32>| {
        let first = {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            *calls == 1
        };
        if first {
            if let Some(gate) = &gate {
                gate.pass();
            }
            return Err(Declined);
        }
        Ok((*order,))
    }
}

/// `Early` tries again 10 seconds after its first try fails; `Late`, held
/// at `gate` on its first try, `late_wait` seconds after.
fn pair(gate: &Gate, late_wait: u64) -> Result<petritype::Net, LoadError> {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bee = b.place::<u32>("B");
    let done = b.place::<u32>("Done");
    b.seed(a, [1]);
    b.seed(bee, [2]);
    b.transition(
        "Early",
        (TakeArc::new(a).named("order"),),
        (done.named("y"),),
        declined_first(None),
    )
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(10)));
    b.transition(
        "Late",
        (TakeArc::new(bee).named("order"),),
        (done.named("y"),),
        declined_first(Some(gate.clone())),
    )
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(late_wait)));
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    fn new(gate: &Gate, late_wait: u64) -> H {
        let gate = gate.clone();
        let nets = vec![NetEntry::new("pair", move |_: &Params| {
            pair(&gate, late_wait)
        })];
        let mut owner = Owner::new(nets, StatusCell::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        H {
            owner,
            wakes,
            next: 0,
        }
    }

    /// What `input` makes the owner do, and, where `follow`, what follows
    /// while a firing is in flight.
    fn raw(&mut self, input: Input, follow: bool) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, follow)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value, follow: bool) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        self.raw(request, follow)
    }
}

/// Each line as what it tells of which firing, or the answer, `enabled`
/// and `clock` left out.
fn told(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| match line["method"].as_str() {
            Some(method) => format!("{method} {}", line["params"]["firing"])
                .trim_end_matches(" null")
                .to_owned(),
            None => format!("answer {}", line["id"].as_str().unwrap()),
        })
        .filter(|told| !told.starts_with("enabled") && !told.starts_with("clock"))
        .collect()
}

/// The firings an answer carries.
fn answered(lines: &[Value]) -> Value {
    lines
        .iter()
        .find(|line| line.get("result").is_some())
        .unwrap_or_else(|| panic!("an answer: {lines:#?}"))["result"]["firings"]
        .clone()
}

/// Loaded with one thread on a clock that stands still, `Early` (firing 1)
/// is between tries; `Late` (firing 2), fired with `wait`, holds the thread
/// while the clock is moved to `Early`'s try.
fn after_late_holds_the_thread(late_wait: u64) -> (H, Gate) {
    let gate = Gate::new();
    let mut h = H::new(&gate, late_wait);
    let loaded = h.send(
        "load",
        json!({"net": "pair", "threads": 1, "clock": {"kind": "simulated", "start": "2030-01-01T00:00:00.000Z"}}),
        false,
    );
    assert!(
        loaded.last().unwrap().get("result").is_some(),
        "{loaded:#?}"
    );
    let lines = h.send("fire", json!({"transition": "Early"}), true);
    assert_eq!(
        told(&lines),
        ["launched 1", "answer 2", "try_failed 1"],
        "answered at its launch"
    );
    let lines = h.send("fire", json!({"transition": "Late", "wait": true}), false);
    assert_eq!(told(&lines), ["launched 2"], "it waits");
    let lines = h.send("advance", json!({"by": 10}), false);
    assert!(lines.last().unwrap().get("result").is_some(), "{lines:#?}");
    gate.open();
    (h, gate)
}

/// `Late`'s first try fails, its next due at once, with `Early`'s: the
/// lower id takes the thread, and `Late`'s try waits for it. The answer
/// waits for `Late`'s try, launched once `Early` has landed, and carries
/// its landing.
#[test]
fn a_wait_on_a_still_clock_waits_for_a_try_due_that_waits_for_a_thread() {
    let (mut h, _gate) = after_late_holds_the_thread(0);
    h.wakes.take(1);
    let lines = h.raw(Input::Returned, true);
    assert_eq!(
        told(&lines),
        [
            "try_failed 2",
            "try_launched 1",
            "landed 1",
            "try_launched 2",
            "landed 2",
            "answer 3"
        ]
    );
    let firings = answered(&lines);
    assert_eq!(
        (
            &firings[0]["firing"],
            &firings[0]["transition"],
            &firings[0]["status"]
        ),
        (&json!(2), &json!("Late"), &json!("landed")),
        "{firings}"
    );
    assert_eq!(firings[0]["produced"][0]["place"], "Done", "{firings}");
}

/// As above, but `Late`'s next try is due five seconds after its first
/// fails: not due, it is answered between tries as its first try fails,
/// though the thread is taken.
#[test]
fn a_wait_on_a_still_clock_answers_with_a_try_not_yet_due_between_tries() {
    let (mut h, _gate) = after_late_holds_the_thread(5);
    h.wakes.take(1);
    let lines = h.raw(Input::Returned, true);
    assert_eq!(
        told(&lines),
        ["try_failed 2", "try_launched 1", "answer 3", "landed 1"]
    );
    assert_eq!(
        answered(&lines),
        json!([{"firing": 2, "transition": "Late"}]),
        "between tries: no status"
    );
}

/// As the first, but `Late` is switched off before its first try fails:
/// its try, due, waits for its switch, not for a thread, and the wait is
/// answered with it between tries as that try fails.
#[test]
fn a_wait_on_a_still_clock_answers_with_a_try_that_waits_for_its_switch_between_tries() {
    let (mut h, _gate) = {
        let gate = Gate::new();
        let mut h = H::new(&gate, 0);
        h.send(
            "load",
            json!({"net": "pair", "threads": 1, "clock": {"kind": "simulated", "start": "2030-01-01T00:00:00.000Z"}}),
            false,
        );
        h.send("fire", json!({"transition": "Early"}), true);
        h.send("fire", json!({"transition": "Late", "wait": true}), false);
        h.send("advance", json!({"by": 10}), false);
        let switched = h.send("switch_off", json!({"transition": "Late"}), false);
        assert!(
            switched.last().unwrap().get("result").is_some(),
            "{switched:#?}"
        );
        gate.open();
        (h, gate)
    };
    h.wakes.take(1);
    let lines = h.raw(Input::Returned, true);
    assert_eq!(
        told(&lines),
        ["try_failed 2", "try_launched 1", "answer 3", "landed 1"]
    );
    assert_eq!(
        answered(&lines),
        json!([{"firing": 2, "transition": "Late"}]),
        "between tries: no status"
    );
}
