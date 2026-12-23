//! A parameter set works out again, from the same start, the due instant of
//! a timed transition and of a try whose wait names it (`rules/time.md` 12,
//! 24), and leaves a firing's deadline as its first launch gave it
//! (`rules/time.md` 17): alike by `Net::set_param`, by `Command::SetParam`,
//! by a control's press that sets one and by the wire's `set_param`. On a
//! clock that moves the runner wakes for a try that this makes due, or due
//! sooner (PROTOCOL.md §6.3). No test sleeps or polls: the clock stands
//! still or reads a source moved by hand.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::control::{Control, Value as Pressed};
use petritype::{
    Clock, Command, FailureKind, Lent, Loan, ManualTime, Net, NetBuilder, TakeArc, Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, refusing_executor, settle};

/// The executor takes every task.
static REFUSING: AtomicBool = AtomicBool::new(false);

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    UNIX_EPOCH + secs(1_797_066_000)
}

/// `Charge`, inline, whose first `failing` calls decline, of four tries,
/// `pause` seconds between them, below 0 a failure, and with a deadline
/// `limit` seconds after its launch; `Bake`, inline, due `limit` seconds
/// after it is enabled; and the controls `pause` and `limit`, which set the
/// parameters.
fn till(b: &mut NetBuilder, failing: u32) {
    b.exposed();
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let dough = b.place::<u32>("Dough");
    b.seed(dough, [1]);
    b.serializable_param("pause", 60.0_f64);
    b.serializable_param("limit", 600.0_f64);
    let after = |start: SystemTime, seconds: f64| {
        assert!(seconds >= 0.0, "no wait below nothing");
        start.checked_add(Duration::from_secs_f64(seconds))
    };
    let limit = move || {
        Timing::function(
            "limited",
            ("limit",),
            move |start: SystemTime, limit: &f64| after(start, *limit),
        )
    };
    let calls = std::sync::atomic::AtomicU32::new(0);
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (),
        move |_: Lent<u32>| {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < failing {
                Err(std::io::Error::other("declined"))
            } else {
                Ok(())
            }
        },
    )
    .inline()
    .tries(4)
    .wait_between_tries(Timing::wait_function(
        "pausing",
        ("pause",),
        move |start: SystemTime, _: u32, pause: &f64| after(start, *pause),
    ))
    .net_time_deadline(limit());
    b.transition(
        "Bake",
        (TakeArc::new(dough).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .timing(limit());
    for name in ["pause", "limit"] {
        let slider = Control::slider(name, name, -100.0, 1000.0, 1.0, 0.0, move |value, _| {
            let Pressed::Number(value) = value else {
                return Err("a number".to_owned());
            };
            Ok(Some(Command::set_param(name, value)))
        });
        b.control(slider.unwrap());
    }
}

/// How a parameter is set.
const BY: [&str; 3] = ["a call", "a command", "a press"];

fn set(net: &mut Net, by: &str, name: &str, value: f64) {
    match by {
        "a call" => net.set_param(name, value).unwrap(),
        "a command" => drop(net.apply(Command::set_param(name, value)).unwrap()),
        _ => drop(net.press(name, Pressed::Number(value)).unwrap()),
    }
}

fn shop() -> Net {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    till(&mut b, u32::MAX);
    b.build().unwrap()
}

/// Set 10 seconds after the try failed, to a wait that has passed by then,
/// or a longer one: the try is due by it from the same start, launched by no
/// setting, and by the next call where it is due.
#[test]
fn a_wait_between_tries_is_worked_out_again_from_the_same_start_whatever_sets_it() {
    for by in BY {
        for seconds in [1_u32, 90] {
            let mut net = shop();
            let charge = net.transition_named("Charge").unwrap();
            net.fire(charge).unwrap();
            let next = |net: &Net| net.firings_between_tries()[0].next_try_at;
            assert_eq!(next(&net), nine() + secs(60));
            net.advance_by(secs(10)).unwrap();
            set(&mut net, by, "pause", f64::from(seconds));
            assert_eq!(next(&net), nine() + secs(seconds.into()), "{by}");
            let made = |net: &Net| net.firings_between_tries()[0].try_number;
            assert_eq!(made(&net), 1, "{by}: a setting launches nothing");
            net.catch_up().unwrap();
            assert_eq!(made(&net), 1 + u32::from(seconds == 1), "{by}");
        }
    }
}

/// A wait that fails as it is worked out again fails its firing at the next
/// call that lands; a setting fails nothing.
#[test]
fn a_wait_that_fails_as_it_is_worked_out_again_fails_its_firing_whatever_sets_it() {
    for by in BY {
        let mut net = shop();
        let charge = net.transition_named("Charge").unwrap();
        let firing = net.fire(charge).unwrap().expect("named");
        set(&mut net, by, "pause", -1.0);
        assert!(firing.is_between_tries(), "{by}");
        assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
        let failed = firing.outcome().unwrap().failure().unwrap();
        assert_eq!(failed.kind, FailureKind::NetFunction, "{by}");
    }
}

#[test]
fn a_timing_is_worked_out_again_and_a_deadline_is_not_whatever_sets_the_parameter() {
    for by in BY {
        let mut net = shop();
        let charge = net.transition_named("Charge").unwrap();
        net.fire(charge).unwrap();
        net.advance_by(secs(10)).unwrap();
        set(&mut net, by, "limit", 20.0);
        let between = &net.firings_between_tries()[0];
        assert_eq!(between.deadline_at, Some(nine() + secs(600)), "{by}");
        assert_eq!(net.next_due(), Some(nine() + secs(20)), "{by}: Bake");
    }
}

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    next: u64,
}

impl H {
    fn load(moving: bool, failing: u32) -> H {
        H::load_with(moving, move |b| till(b, failing))
    }

    /// The net `make` builds, loaded, its `Charge` fired once.
    fn load_with(moving: bool, make: impl Fn(&mut NetBuilder) + Send + Sync + 'static) -> H {
        let hand = ManualTime::new(nine());
        let source = hand.clone();
        let entry = NetEntry::new("till", move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.clock(Clock::real().source(source.clone()));
            make(&mut b);
            Ok(b.build()?)
        });
        let mut owner = Owner::new(vec![entry], Default::default(), secs(30));
        owner.set_spawner(refusing_executor(&REFUSING));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            hand,
            next: 0,
        };
        let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z",
                           "rate": u32::from(moving)});
        h.send("load", json!({"net": "till", "threads": 4, "clock": clock}));
        h.send("fire", json!({"transition": "Charge"}));
        h
    }

    fn input(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    /// The lines of a request that succeeds.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let lines = self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }));
        let answered = lines.iter().any(|line| line.get("result").is_some());
        assert!(answered, "{method}: {lines:#?}");
        lines
    }

    /// `pause` set by the request `by`, which launches nothing.
    fn pause(&mut self, by: &str, seconds: f64) {
        let lines = match by {
            "set_param" => self.send(by, json!({"param": "pause", "value": seconds})),
            _ => self.send(by, json!({"control": "pause", "value": seconds})),
        };
        assert!(!told(&lines).contains(&"try_launched"), "{lines:#?}");
    }
}

/// The methods of `lines`, but `enabled`.
fn told(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .filter_map(|line| line["method"].as_str())
        .filter(|method| *method != "enabled")
        .collect()
}

const REQUESTS: [&str; 2] = ["set_param", "press"];

#[test]
fn the_wire_works_the_wait_of_a_firing_between_tries_out_again() {
    for by in REQUESTS {
        let mut h = H::load(false, 1);
        let next = |h: &mut H| {
            let state = h.send("get_state", json!({}));
            state[0]["result"]["clock"]["next_due"].clone()
        };
        assert_eq!(next(&mut h), "2026-12-12T09:01:00.000Z");
        h.pause(by, 1.0);
        assert_eq!(next(&mut h), "2026-12-12T09:00:01.000Z", "{by}");
    }
}

/// 6 seconds after the try failed, `pause` is set so that the try is due in
/// the past, or in 2 seconds: the runner wakes then, whether or not a wake
/// of its own has looked meanwhile, since the instant the try is due at now.
#[test]
fn the_runner_wakes_for_a_try_whose_wait_a_request_shortened() {
    for by in REQUESTS {
        for woken in [false, true] {
            for (seconds, wakes_in) in [(1.0, 0), (8.0, 2)] {
                let case = format!("{by}, {seconds} seconds, woken before {woken}");
                let mut h = H::load(true, 1);
                h.hand.move_on(secs(6));
                if woken {
                    assert_eq!(told(&h.input(Input::Tick)), [""; 0], "{case}");
                }
                assert_eq!(h.owner.wake_in(), Some(secs(54)), "{case}");
                h.pause(by, seconds);
                assert_eq!(h.owner.wake_in(), Some(secs(wakes_in)), "{case}");
                h.hand.move_on(secs(wakes_in));
                let lines = h.input(Input::Tick);
                assert_eq!(told(&lines), ["try_launched", "landed"], "{case}");
                assert_eq!(h.owner.wake_in(), None, "{case}: and not again");
            }
        }
    }
}

/// So does one whose wait fails as it is set: the firing fails at a wake at
/// once.
#[test]
fn the_runner_wakes_for_a_firing_whose_wait_failed_as_a_request_set_it() {
    for by in REQUESTS {
        for woken in [false, true] {
            let case = format!("{by}, woken before {woken}");
            let mut h = H::load(true, 1);
            h.hand.move_on(secs(6));
            if woken {
                h.input(Input::Tick);
            }
            h.pause(by, -1.0);
            assert_eq!(h.owner.wake_in(), Some(Duration::ZERO), "{case}");
            let lines = h.input(Input::Tick);
            assert_eq!(told(&lines), ["failed"], "{case}");
            assert_eq!(lines[0]["params"]["kind"], "net_function", "{case}");
            assert_eq!(h.owner.wake_in(), None, "{case}");
        }
    }
}

/// So does one whose transition is switched off, which holds back a try and
/// no failure, before the wait failed or after; a running net stops on it.
/// `Pour`, async, the run's own firing, holds the turn that would land the
/// failure too.
#[test]
fn the_runner_wakes_for_a_wait_that_failed_with_its_transition_switched_off() {
    for (by, off_first) in [("set_param", true), ("press", true), ("set_param", false)] {
        for running in [false, true] {
            let case = format!("{by}, off first {off_first}, running {running}");
            let gate = Gate::new();
            let held = gate.clone();
            let mut h = H::load_with(true, move |b| {
                till(b, 1);
                let cups = b.place::<u32>("Cups");
                b.seed(cups, [1]);
                let held = held.clone();
                b.transition_async(
                    "Pour",
                    (TakeArc::new(cups).named("cup"),),
                    (),
                    move |_: Loan<u32>| {
                        let held = held.clone();
                        async move { held.pass() }
                    },
                );
            });
            if running {
                h.send("start", json!({}));
                gate.arrivals(1);
            }
            let off = json!({"transition": "Charge"});
            if off_first {
                h.send("switch_off", off.clone());
            }
            h.hand.move_on(secs(6));
            h.input(Input::Tick);
            h.pause(by, -1.0);
            if !off_first {
                h.send("switch_off", off);
            }
            assert_eq!(h.owner.wake_in(), Some(Duration::ZERO), "{case}");
            let lines = h.input(Input::Tick);
            let expected: &[&str] = if running {
                &["failed", "execution_stopped"]
            } else {
                &["failed"]
            };
            assert_eq!(told(&lines), expected, "{case}");
            assert_eq!(lines[0]["params"]["kind"], "net_function", "{case}");
            assert_ne!(h.owner.wake_in(), Some(Duration::ZERO), "{case}: once");
            gate.open();
        }
    }
}

/// On a clock that stands still no wake comes for it: the next request that
/// lands fails it, its transition switched on or off.
#[test]
fn on_a_clock_that_stands_still_a_wait_that_failed_waits_for_the_next_request() {
    for off in [false, true] {
        let mut h = H::load(false, 1);
        if off {
            h.send("switch_off", json!({"transition": "Charge"}));
        }
        h.pause("set_param", -1.0);
        assert_eq!(h.owner.wake_in(), None, "switched off {off}");
        let lines = h.send("step", json!({}));
        assert_eq!(told(&lines)[0], "failed", "{lines:#?}");
        assert_eq!(lines[0]["params"]["kind"], "net_function");
    }
}

/// A `reset` that comes first cancels what is under way, and tells the
/// failure by the wait, which came before it.
#[test]
fn a_reset_after_a_wait_that_failed_tells_that_failure_first() {
    let mut h = H::load(false, 1);
    h.pause("set_param", -1.0);
    let lines = h.send("reset", json!({}));
    assert_eq!(told(&lines)[0], "failed", "{lines:#?}");
    let failed = &lines[0]["params"];
    assert_eq!(failed["kind"], "net_function");
    let error = failed["error"].as_str().unwrap();
    assert!(error.contains("no wait below nothing"), "{error}");
    assert!(!error.contains("cancelled"), "{error}");
}
