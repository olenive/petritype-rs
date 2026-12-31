//! A run stops once, for one reason, and a key that failed beside it, in
//! the same call, is told all the same: by the answer that waits for the
//! firing whose end it was, or else by a `key_failed` notification, after
//! the change's own lines and before the `execution_stopped` (PROTOCOL.md
//! §7.2, §13.1). So is a key that fails in a call refused something of its
//! own: a runner's catch-up refused a thread, and a request answered with an
//! error.
//!
//! `Yards` holds a bay, keyed by the crates in it; the key function notes
//! what it was asked, and panics while the test says so. The bay's `Load`
//! moves its one crate out, and may fail its first tries, the next due
//! [`WAIT`] later, on a clock the test moves by hand. No test waits by time.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{
    Clock, Event, Inside, Lent, ManualTime, Net, NetBuilder, Observing, TakeArc, Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

/// How long `Load` waits between its tries.
const WAIT: Duration = Duration::from_secs(60);

/// `Load`'s real-time limit, where it runs on a thread.
const LIMIT: Duration = Duration::from_secs(300);

/// The crane broke.
#[derive(Debug)]
struct Broke;

impl std::fmt::Display for Broke {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the crane broke")
    }
}

impl std::error::Error for Broke {}

/// How the net of a test is declared.
#[derive(Clone, Copy)]
struct Yard {
    /// How often `Load` tries, and how many of its first tries fail.
    tries: u32,
    failing: u32,
    /// Whether it runs on a thread, waiting at the gate from its second try
    /// on, rather than inline.
    on_a_thread: bool,
    /// Whether an observer that ends the call it fails in fails as a landing
    /// is told.
    observed: bool,
    /// Whether the net around has `Note`, inline, which takes the one token
    /// of `Notes`.
    notes: bool,
    /// Whether the net around has `Work`, on a thread the system may refuse,
    /// which fails the first of its two tries, the next due a second after
    /// `Load`'s.
    works: bool,
}

const YARD: Yard = Yard {
    tries: 1,
    failing: 0,
    on_a_thread: false,
    observed: false,
    notes: false,
    works: false,
};

/// Whether the system refuses `Work` a thread, in the test numbered `AT`.
static REFUSING: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];

fn starter<const AT: usize>(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    if REFUSING[AT].load(Ordering::SeqCst) {
        return Err(std::io::Error::other("no threads here"));
    }
    std::thread::spawn(work);
    Ok(())
}

/// What the key function was asked, in order, and whether it panics.
#[derive(Clone, Default)]
struct Key {
    asked: Arc<Mutex<Vec<String>>>,
    fails: Arc<AtomicBool>,
}

impl Key {
    /// What it was asked since the last look.
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// From here on it panics.
    fn breaks(&self) {
        self.asked();
        self.fails.store(true, Ordering::SeqCst);
    }
}

/// A function that fails its first `failing` calls.
fn failing_first(failing: u32) -> impl Fn() -> Result<u32, Broke> + Send + Sync {
    let calls = Mutex::new(0);
    move || {
        let mut calls = calls.lock().unwrap_or_else(PoisonError::into_inner);
        *calls += 1;
        if *calls <= failing {
            return Err(Broke);
        }
        Ok(*calls)
    }
}

fn yard<const AT: usize>(
    declared: Yard,
    key: &Key,
    gate: &Gate,
    hand: &ManualTime,
) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    let crates = b.place::<u32>("Crates");
    let loaded = b.place::<u32>("Loaded");
    b.seed(crates, [1]);
    let (call, held) = (failing_first(declared.failing), gate.clone());
    let tried = AtomicBool::new(false);
    let mut load = b.transition(
        "Load",
        (TakeArc::new(crates).named("crate"),),
        (loaded.named("out"),),
        move |crate_: Lent<u32>| -> Result<(u32,), Broke> {
            if declared.on_a_thread && tried.swap(true, Ordering::SeqCst) {
                held.pass();
            }
            call().map(|_| (*crate_,))
        },
    );
    load.tries(declared.tries);
    if declared.tries > 1 {
        load.wait_between_tries(Timing::after(WAIT));
    }
    if declared.on_a_thread {
        load.real_time_limit(LIMIT);
    } else {
        load.inline();
    }
    let bay = b.build()?;

    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    let yards = b.place_nested::<Net>("Yards");
    let asked = key.clone();
    b.key(yards, "crates", move |bay: &Net| {
        let held = bay.count(crates.id());
        asked
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("Yards({held})"));
        assert!(!asked.fails.load(Ordering::SeqCst), "the Yards key broke");
        i64::try_from(held).expect("a count")
    });
    b.seed(yards, [bay]);
    if declared.notes {
        let notes = b.place::<u32>("Notes");
        b.seed(notes, [1]);
        b.transition(
            "Note",
            (TakeArc::new(notes).named("note"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline();
    }
    if declared.works {
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let call = failing_first(1);
        b.transition(
            "Work",
            (TakeArc::new(jobs).named("job"),),
            (),
            move |_: Lent<u32>| call().map(|_| ()),
        )
        .tries(2)
        .wait_between_tries(Timing::after(WAIT + Duration::from_secs(1)));
    }
    let mut net = b.build()?;
    net.had_its_turn();
    net.check_kept_answers(false);
    net.set_thread_starter(starter::<AT>);
    if declared.observed {
        net.observe_with(
            |event, _, _| assert!(!lands(event), "the observer broke"),
            Observing {
                inside: Inside::Yes,
                stop_on_failure: true,
            },
        );
    }
    Ok(net)
}

/// Whether `event`, here or in a net inside, is a landing.
fn lands(event: &Event) -> bool {
    match event {
        Event::Nested { event, .. } | Event::Subnet { event, .. } => lands(event),
        event => matches!(event, Event::Landed { .. }),
    }
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    hand: ManualTime,
    key: Key,
    next: u64,
}

impl H {
    fn loaded(declared: Yard) -> H {
        H::loaded_as::<0>(declared)
    }

    /// [`yard`] as `declared`, loaded, for the test numbered `AT` of those
    /// that refuse a thread, 0 for the rest.
    fn loaded_as<const AT: usize>(declared: Yard) -> H {
        let (key, gate) = (Key::default(), Gate::new());
        let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
        let (asked, held, source) = (key.clone(), gate.clone(), hand.clone());
        let entry = NetEntry::new("yard", move |_: &Params| {
            yard::<AT>(declared, &asked, &held, &source)
        });
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            hand,
            key,
            next: 0,
        };
        h.result("load", json!({"net": "yard", "threads": 4}));
        h.key.asked();
        h
    }

    /// The lines one input makes, and those of each tick the run then asks
    /// for.
    fn input(&mut self, input: Input) -> Vec<Value> {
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
        self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }

    /// The `key_failed` notification of the bay's key, at the stamp of the
    /// last line of `told` before it, the net `running`, for the first time,
    /// or not yet.
    fn key_failed(&mut self, running: bool) -> Value {
        json!({"method": "key_failed", "params": {
            "data": data(),
            "error_type": "KeyRefused",
            "message": WORDS,
            "marking_stamp": self.stamp(),
            "running": running,
            "running_stamp": u64::from(running),
        }})
    }

    fn stamp(&mut self) -> u64 {
        self.result("get_state", json!({}))["marking_stamp"]
            .as_u64()
            .expect("a stamp")
    }

    /// The `execution_stopped` of a run that failed.
    fn stopped(&mut self, reason: &str, error_type: &str, message: &str) -> Value {
        let mut params = json!({
            "reason": reason,
            "error_type": error_type,
            "message": message,
            "marking_stamp": self.stamp(),
            "running": false, "running_stamp": 2,
        });
        if reason == "key_failed" {
            params["data"] = data();
        }
        json!({"method": "execution_stopped", "params": params})
    }

    /// The answer `key_failed` to the request `id`.
    fn answered(&mut self, id: &str) -> Value {
        json!({"id": id, "error": {
            "message": format!("KeyRefused: {WORDS}"),
            "code": "key_failed",
            "data": data(),
        }})
    }

    /// `Load`, inline, between its tries, its first failed, and the clock at
    /// its next try.
    fn at_the_next_try_of_an_inline_one(&mut self) {
        self.send("fire", json!({}));
        self.hand.move_on(WAIT);
    }

    /// `Load`, on a thread, between its tries, its first failed, asked for by
    /// a `fire` that waits for it where `wait`, and the clock at its next try.
    fn at_the_next_try(&mut self, wait: bool) {
        self.send("fire", json!({"wait": wait}));
        self.wakes.take(1);
        self.input(Input::Returned);
        self.hand.move_on(WAIT);
    }
}

/// The words of the bay's key.
const WORDS: &str = "the key \"crates\" of token 0 in place \"Yards\" cannot be read: its key \
                     function panicked: the Yards key broke; the token's net changed, and it \
                     rests without keys";

/// The bay's key, as a stop, an answer and a notification name it.
fn data() -> Value {
    json!({"key": "crates", "place": "Yards", "token": "0"})
}

/// Each line in a word: a notification's method, a nested one's own after
/// `nested`, an answer's id.
fn order(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| match line.get("method").and_then(Value::as_str) {
            Some("nested") => format!(
                "nested {}",
                line["params"]["event"]["method"].as_str().expect("one")
            ),
            Some(method) => method.to_owned(),
            None => format!("answer {}", line["id"].as_str().expect("an id")),
        })
        .collect()
}

/// `Load` fails, which puts the crate back in the bay, whose key fails: the
/// failed firing stops the run, and the key is told first, once. So as the
/// run's turn fires it, inline.
#[test]
fn with_a_failed_firing_of_the_turn_that_stops_the_run() {
    let mut h = H::loaded(Yard { failing: 1, ..YARD });
    h.key.breaks();
    let lines = h.send("start", json!({}));
    assert_eq!(h.key.asked(), ["Yards(1)"], "as the call ends");
    assert_eq!(
        order(&lines),
        [
            "answer 2",
            "nested launched",
            "nested failed",
            "key_failed",
            "execution_stopped"
        ]
    );
    let told = [
        h.key_failed(true),
        h.stopped("transition_failed", "error", "the crane broke"),
    ];
    assert_eq!(lines[lines.len() - 2..], told);
}

/// So too at a wake: `Load`'s last try, which the run launched, returns.
#[test]
fn with_a_failed_firing_that_stops_the_run_at_a_wake() {
    let mut h = H::loaded(Yard {
        tries: 2,
        failing: 2,
        on_a_thread: true,
        ..YARD
    });
    h.at_the_next_try(false);
    h.send("start", json!({}));
    h.gate.arrivals(1);
    h.key.breaks();
    h.gate.open();
    h.wakes.take(1);
    let lines = h.input(Input::Returned);
    assert_eq!(h.key.asked(), ["Yards(1)"]);
    let told = [
        h.key_failed(true),
        h.stopped("transition_failed", "error", "the crane broke"),
    ];
    assert_eq!(lines[lines.len() - 2..], told, "{lines:#?}");
    assert!(order(&lines[..lines.len() - 2]).contains(&"nested failed".to_owned()));
    assert_eq!(
        order(&lines)
            .iter()
            .filter(|each| *each == "key_failed")
            .count(),
        1
    );
}

/// The host's `fire` waits for the firing: its answer is `key_failed`, the
/// one telling of the key, and then the failed firing stops the run.
#[test]
fn with_a_failed_firing_an_answer_waits_for_the_answer_tells_the_key() {
    let mut h = H::loaded(Yard {
        tries: 2,
        failing: 2,
        on_a_thread: true,
        ..YARD
    });
    h.at_the_next_try(true);
    h.send("start", json!({}));
    h.gate.arrivals(1);
    h.key.breaks();
    h.gate.open();
    h.wakes.take(1);
    let lines = h.input(Input::Returned);
    let told = [
        h.answered("2"),
        h.stopped("transition_failed", "error", "the crane broke"),
    ];
    assert_eq!(lines[lines.len() - 2..], told, "{lines:#?}");
    assert!(!order(&lines).contains(&"key_failed".to_owned()));
}

/// Where the firing lands, the key alone stops the run, after the answer
/// that waits for the firing, which tells the key too; in a net not
/// running, the answer is the one telling, and without one the notification
/// is.
#[test]
fn where_the_firing_lands_the_answer_that_waits_for_it_tells_the_key() {
    for (runs, waits) in [(true, true), (false, true), (false, false)] {
        let case = format!("running {runs}, waited for {waits}");
        let mut h = H::loaded(Yard {
            tries: 2,
            failing: 1,
            on_a_thread: true,
            ..YARD
        });
        h.at_the_next_try(waits);
        if runs {
            h.send("start", json!({}));
        } else {
            h.input(Input::Tick);
        }
        h.gate.arrivals(1);
        h.key.breaks();
        h.gate.open();
        h.wakes.take(1);
        let lines = h.input(Input::Returned);
        assert_eq!(h.key.asked(), ["Yards(0)"], "{case}");
        let mut told = Vec::new();
        if waits {
            told.push(h.answered("2"));
        } else {
            told.push(h.key_failed(false));
        }
        if runs {
            told.push(h.stopped("key_failed", "KeyRefused", WORDS));
        }
        assert_eq!(
            lines[lines.len() - told.len()..],
            told,
            "{case}: {lines:#?}"
        );
        let before = order(&lines[..lines.len() - told.len()]);
        assert!(before.contains(&"nested landed".to_owned()), "{case}");
        assert!(!before.contains(&"key_failed".to_owned()), "{case}");
    }
}

/// An answer that waits for another firing, in a net the bay's token does
/// not carry, is answered as it is: the key is told by the notification,
/// after the change's own lines and before that answer.
#[test]
fn an_answer_that_waits_for_another_firing_does_not_tell_the_key() {
    let mut h = H::loaded(Yard {
        tries: 2,
        failing: 1,
        on_a_thread: true,
        works: true,
        ..YARD
    });
    h.send("fire", json!({"transition": "Work", "wait": true}));
    h.wakes.take(1);
    h.input(Input::Returned);
    h.result("fire", json!({}));
    h.wakes.take(1);
    h.input(Input::Returned);
    h.hand.move_on(WAIT + Duration::from_secs(1));
    h.input(Input::Tick);
    h.gate.arrivals(1);
    h.key.breaks();
    h.gate.open();
    h.wakes.take(2);
    let lines = h.input(Input::Returned);
    let told = h.key_failed(false);
    assert_eq!(lines[lines.len() - 2], told, "{lines:#?}");
    let answer = &lines[lines.len() - 1];
    assert_eq!(
        (&answer["id"], &answer["result"]["firings"][0]["status"]),
        (&json!("2"), &json!("landed")),
        "{answer}"
    );
}

/// The turn's choice fires the bay's `Load`, whose landing an observer
/// meets with a failure: the choice fails, and the key the landing failed is
/// told before the stop.
#[test]
fn with_a_choice_that_fails() {
    let mut h = H::loaded(Yard {
        observed: true,
        ..YARD
    });
    h.key.breaks();
    let lines = h.send("start", json!({}));
    assert_eq!(h.key.asked(), ["Yards(0)"]);
    let told = h.key_failed(true);
    assert_eq!(lines[lines.len() - 2], told, "{lines:#?}");
    let stopped = &lines[lines.len() - 1]["params"];
    assert_eq!(stopped["reason"], "transition_failed");
    assert_eq!(stopped["error_type"], "panic");
    let message = stopped["message"].as_str().expect("words");
    assert!(message.ends_with("the observer broke"), "{message}");
    assert!(order(&lines[..lines.len() - 2]).contains(&"nested landed".to_owned()));
}

/// `Load`'s last try runs out of its time as the run's first turn begins:
/// the turn's call fails it, which fails the key, and then launches nothing,
/// `Load`'s function abandoned and still running. The key is told before the
/// stop, by the answer that waits for the firing where one does.
#[test]
fn with_a_turn_that_fails_once_its_own_landing_failed_the_key() {
    for waits in [false, true] {
        let mut h = H::loaded(Yard {
            tries: 2,
            failing: 1,
            on_a_thread: true,
            ..YARD
        });
        h.at_the_next_try(waits);
        h.input(Input::Tick);
        h.gate.arrivals(1);
        h.key.breaks();
        h.hand.move_on(LIMIT);
        let lines = h.send("start", json!({}));
        assert_eq!(h.key.asked(), ["Yards(1)"], "waited for {waits}");
        let told = if waits {
            h.answered("2")
        } else {
            h.key_failed(true)
        };
        assert_eq!(lines[lines.len() - 2], told, "{lines:#?}");
        let stopped = &lines[lines.len() - 1];
        assert_eq!(stopped["method"], "execution_stopped");
        assert_eq!(stopped["params"]["reason"], "transition_failed");
        assert_eq!(
            order(&lines).contains(&"key_failed".to_owned()),
            !waits,
            "told once: {lines:#?}"
        );
        h.gate.open();
        h.wakes.take(1);
    }
}

/// `Work` between its tries, its first failed, then `Load` between its own,
/// inline, and the clock at both next tries, no thread to be had: the call
/// that launches what is due lands `Load`'s, which fails the key, and is
/// refused a thread for `Work`'s.
fn with_a_try_that_gets_no_thread<const AT: usize>() -> H {
    REFUSING[AT].store(false, Ordering::SeqCst);
    let mut h = H::loaded_as::<AT>(Yard {
        tries: 2,
        failing: 1,
        works: true,
        ..YARD
    });
    h.result("fire", json!({"transition": "Work"}));
    h.wakes.take(1);
    h.input(Input::Returned);
    h.result("fire", json!({}));
    REFUSING[AT].store(true, Ordering::SeqCst);
    h.hand.move_on(WAIT + Duration::from_secs(1));
    h.key.breaks();
    h
}

/// A runner's catch-up that fails a key and is refused a thread tells the
/// key, then the try; in a net that runs, the key stops it, launching
/// nothing more, and the wake it then asks for at once tells the try.
#[test]
fn in_a_catch_up_refused_a_thread() {
    for runs in [false, true] {
        let mut h = with_a_try_that_gets_no_thread::<1>();
        let mut lines = if runs {
            h.send("start", json!({}))
        } else {
            h.input(Input::Tick)
        };
        assert_eq!(h.key.asked(), ["Yards(0)"], "running {runs}: {lines:#?}");
        if runs {
            let stop = h.stopped("key_failed", "KeyRefused", WORDS);
            assert_eq!(lines.last(), Some(&stop), "{lines:#?}");
            assert_eq!(h.owner.wake_in(), Some(Duration::ZERO), "a wake at once");
            lines.extend(h.input(Input::Tick));
        }
        // The try is told by a notification, since no answer does, and the
        // stop, the key's, came before it.
        let no_thread = lines
            .iter()
            .position(|line| line["method"] == "thread_unavailable")
            .expect("the try is told");
        assert_eq!(lines[no_thread]["params"]["running"], false, "{lines:#?}");
        let told = if runs {
            h.stopped("key_failed", "KeyRefused", WORDS)
        } else {
            h.key_failed(false)
        };
        assert_eq!(lines[no_thread - 1], told, "running {runs}: {lines:#?}");
        assert!(
            order(&lines).contains(&"nested landed".to_owned()),
            "{lines:#?}"
        );
    }
}

/// A request whose call fails a key and is then refused is answered with its
/// own error, the key told before the answer.
#[test]
fn in_a_request_answered_with_an_error_of_its_own() {
    let mut h = H::loaded(Yard {
        tries: 2,
        failing: 1,
        notes: true,
        ..YARD
    });
    h.at_the_next_try_of_an_inline_one();
    h.result("switch_off", json!({"transition": "Note"}));
    h.key.breaks();
    let lines = h.send("fire", json!({"transition": "Note"}));
    assert_eq!(h.key.asked(), ["Yards(0)"]);
    let told = h.key_failed(false);
    assert_eq!(lines[lines.len() - 2], told, "{lines:#?}");
    assert_eq!(lines[lines.len() - 1]["error"]["code"], "not_enabled");
    assert!(order(&lines[..lines.len() - 2]).contains(&"nested landed".to_owned()));
    let lines = h.send("fire", json!({"transition": "Note"}));
    assert_eq!(lines.len(), 1, "told once: {lines:#?}");
}

/// A run whose turn lands a try that fails a key stops there, launching
/// nothing more.
#[test]
fn a_run_a_key_stops_as_its_turn_launches_a_try_due_fires_nothing_more() {
    let mut h = H::loaded(Yard {
        tries: 2,
        failing: 1,
        notes: true,
        ..YARD
    });
    h.at_the_next_try_of_an_inline_one();
    h.key.breaks();
    let lines = h.send("start", json!({}));
    let told = h.stopped("key_failed", "KeyRefused", WORDS);
    assert_eq!(lines[lines.len() - 1], told, "{lines:#?}");
    assert!(
        !order(&lines).contains(&"launched".to_owned()),
        "Note does not fire: {lines:#?}"
    );
}
