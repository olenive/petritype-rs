//! A running net on a clock that moves is woken at the next instant
//! something comes due and at its `until` (PROTOCOL.md §6.3), whatever it
//! waited for before: a firing in flight as `start` arrives, a landing
//! before that instant, a `stop` and another `start`, a change that brings
//! something due sooner, or an instant the clock came to as an input was
//! still being served. No test sleeps or polls: the clock reads a source
//! moved by hand, and transition functions wait at gates.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{Clock, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Hosting, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    UNIX_EPOCH + secs(1_797_066_000)
}

/// `seconds` past nine, below a minute, as the wire writes it.
fn at(seconds: u64) -> String {
    format!("2026-12-12T09:00:{seconds:02}.000Z")
}

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    gate: Gate,
    next: u64,
}

impl H {
    /// The net `make` builds beside `Mix`, on a thread, whose function
    /// waits at the gate, loaded on a clock that runs from nine at the
    /// speed of a source moved by hand, which `make` is handed.
    fn load(
        threads: u32,
        make: impl Fn(&mut NetBuilder, &ManualTime) + Send + Sync + 'static,
    ) -> H {
        H::hosted(Hosting::Manual, threads, make)
    }

    /// [`load`](H::load), hosted so.
    fn hosted(
        hosting: Hosting,
        threads: u32,
        make: impl Fn(&mut NetBuilder, &ManualTime) + Send + Sync + 'static,
    ) -> H {
        let (hand, gate) = (ManualTime::new(nine()), Gate::new());
        let (source, held) = (hand.clone(), gate.clone());
        let entry = NetEntry::new("net", move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::real().source(source.clone()));
            let jobs = b.place::<u32>("Jobs");
            b.seed(jobs, [1]);
            let held = held.clone();
            b.transition("Mix", (TakeArc::new(jobs).named("job"),), (), {
                move |_: Lent<u32>| held.pass()
            })
            .real_time_limit(secs(600));
            make(&mut b, &source);
            Ok(b.build()?)
        })
        .hosting(hosting);
        let mut owner = Owner::new(vec![entry], Default::default(), secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            hand,
            gate,
            next: 0,
        };
        let clock = json!({"kind": "simulated", "start": at(0), "rate": 1});
        let lines = h.send(
            "load",
            json!({"net": "net", "threads": threads, "clock": clock}),
        );
        assert!(lines.last().unwrap().get("result").is_some(), "{lines:#?}");
        h
    }

    /// What `input` makes the owner tell, and each tick it wants after it.
    fn input(&mut self, input: Input) -> Vec<Value> {
        gate::settle(&mut self.owner, &self.wakes, input, false)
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

    /// `Mix`, launched by a request, waits at the gate.
    fn mixing(&mut self) {
        self.send("fire", json!({"transition": "Mix"}));
        self.gate.arrivals(1);
    }

    /// `Mix`'s function let go, and its return heard.
    fn landed(&mut self) -> Vec<Value> {
        self.gate.open();
        self.wakes.take(1);
        self.input(Input::Returned)
    }

    /// `seconds` go by on the source, the owner ticked as the runner's loop
    /// ticks it: each time the wait it asked for is up.
    fn pass(&mut self, seconds: u64) -> Vec<Value> {
        let mut left = secs(seconds);
        let mut lines = Vec::new();
        while let Some(wait) = self.owner.wake_in().filter(|wait| *wait <= left) {
            self.hand.move_on(wait);
            left -= wait;
            lines.extend(self.input(Input::Tick));
        }
        self.hand.move_on(left);
        lines
    }
}

/// The transitions `lines` tell launched, each by a run's turn, a request
/// or a try.
fn launched(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .filter(|line| line["method"] == "launched" || line["method"] == "try_launched")
        .map(|line| line["params"]["transition"].as_str().unwrap())
        .collect()
}

fn has_stopped(lines: &[Value]) -> bool {
    lines
        .iter()
        .any(|line| line["method"] == "execution_stopped")
}

fn stops_until_reached(lines: &[Value]) {
    let last = lines.last().expect("a stop");
    assert_eq!(last["method"], "execution_stopped", "{lines:#?}");
    assert_eq!(last["params"]["reason"], "until_reached", "{lines:#?}");
}

/// The transition `name`, inline, due `seconds` after its place, `name in`,
/// holds a token, `seeded` one.
fn timed(b: &mut NetBuilder, name: &str, seconds: u64, seeded: bool) {
    let from = b.place::<u32>(format!("{name} in"));
    b.serializable(from);
    if seeded {
        b.seed(from, [1]);
    }
    b.transition(
        name,
        (TakeArc::new(from).named("token"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .timing(Timing::after(secs(seconds)));
}

/// `Charge`, inline, whose first try is declined and whose second, due 5
/// seconds later, lands.
fn charging(b: &mut NetBuilder) {
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let tried = std::sync::atomic::AtomicBool::new(false);
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (),
        move |_: Lent<u32>| {
            if tried.swap(true, std::sync::atomic::Ordering::SeqCst) {
                Ok(())
            } else {
                Err(std::io::Error::other("declined"))
            }
        },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(secs(5)));
}

#[test]
fn a_net_started_with_a_firing_in_flight_stops_at_its_until() {
    let mut h = H::load(4, |_, _| {});
    h.mixing();
    assert!(!has_stopped(&h.send("start", json!({"until": at(10)}))));
    assert!(!has_stopped(&h.pass(9)));
    stops_until_reached(&h.pass(1));
    let after = h.landed();
    assert_eq!(after[0]["method"], "landed", "{after:#?}");
    assert_eq!(h.owner.wake_in(), None);
}

#[test]
fn a_net_started_with_a_firing_in_flight_fires_what_comes_due_meanwhile() {
    let mut h = H::load(4, |b, _| timed(b, "Bake", 5, true));
    h.mixing();
    h.send("start", json!({"until": at(10)}));
    assert_eq!(launched(&h.pass(5)), ["Bake"]);
    stops_until_reached(&h.pass(5));
    h.landed();
}

/// `Bake`, due at 5, waits for the one thread, which `Mix` has: the wait
/// after its instant is for `until`, not one for its instant again, which
/// would end at once.
#[test]
fn a_net_wakes_once_for_what_is_due_and_held_up() {
    let mut h = H::load(1, |b, _| {
        let dough = b.place::<u32>("Dough");
        b.seed(dough, [1]);
        b.transition(
            "Bake",
            (TakeArc::new(dough).named("dough"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(5)));
    });
    h.mixing();
    h.send("start", json!({"until": at(10)}));
    assert_eq!(h.owner.wake_in(), Some(secs(5)));
    assert_eq!(h.pass(5), Vec::<Value>::new(), "due, and no thread for it");
    assert_eq!(
        h.owner.wake_in(),
        Some(secs(5)),
        "until, and not Bake again"
    );
    stops_until_reached(&h.pass(5));
    h.landed();
}

/// `Mix`, the run's own firing, lands before the instant, then the net is
/// stopped and started again until the same one.
#[test]
fn a_net_whose_firing_lands_before_its_until_stops_there_still() {
    let mut h = H::load(4, |_, _| {});
    let lines = h.send("start", json!({"until": at(10)}));
    assert_eq!(launched(&lines), ["Mix"]);
    h.gate.arrivals(1);
    h.pass(4);
    assert!(!has_stopped(&h.landed()));
    h.send("stop", json!({}));
    assert_eq!(h.owner.wake_in(), None, "stopped, no timer");
    h.send("start", json!({"until": at(10)}));
    assert!(!has_stopped(&h.pass(5)));
    stops_until_reached(&h.pass(1));
    assert_eq!(h.owner.wake_in(), None);
}

/// `Bake`, due at 9, is waited for; an `inject` enables `Ring`, due at 3.
#[test]
fn a_running_net_wakes_for_what_a_request_brings_due_sooner() {
    let mut h = H::load(4, |b, _| {
        timed(b, "Bake", 9, true);
        timed(b, "Ring", 3, false);
    });
    h.gate.open();
    h.send("start", json!({"until": at(10)}));
    h.landed();
    h.send("inject", json!({"place": "Ring in", "token": 7}));
    assert_eq!(launched(&h.pass(3)), ["Ring"]);
    let lines = h.pass(7);
    assert_eq!(launched(&lines), ["Bake"]);
    stops_until_reached(&lines);
}

/// `Charge`, launched beside `Mix` in flight, fails its first try; its next
/// is due in 5 seconds, and launches then though the net does not run.
#[test]
fn a_net_not_running_wakes_for_a_try_though_a_firing_was_in_flight_first() {
    let mut h = H::load(4, |b, _| charging(b));
    h.mixing();
    h.send("fire", json!({"transition": "Charge"}));
    assert_eq!(launched(&h.pass(5)), ["Charge"]);
    h.landed();
}

/// The clock comes to the instant after the input that `start` was has
/// looked, and before the wait is worked out: the net stops at once, where
/// it was woken by nothing and ran on for ever.
#[test]
fn an_until_the_clock_comes_to_before_the_wait_is_worked_out_is_waited_for() {
    let mut h = H::load(4, |_, _| {});
    h.mixing();
    h.send("start", json!({"until": at(10)}));
    h.hand.move_on(secs(10));
    assert_eq!(h.owner.wake_in(), Some(Duration::ZERO));
    stops_until_reached(&h.input(Input::Tick));
    assert!(
        h.owner.wake_in() > Some(secs(1)),
        "Mix's real-time limit alone"
    );
    h.landed();
}

/// So a timed transition that comes due then is fired, the net running.
#[test]
fn what_comes_due_before_the_wait_is_worked_out_is_waited_for() {
    let mut h = H::load(4, |b, _| timed(b, "Bake", 5, true));
    h.gate.open();
    h.send("start", json!({}));
    h.landed();
    h.hand.move_on(secs(5));
    assert_eq!(h.owner.wake_in(), Some(Duration::ZERO));
    assert_eq!(launched(&h.input(Input::Tick)), ["Bake"]);
}

/// `Slow`, inline, takes 6 seconds, in which `Charge`'s next try comes due,
/// the request having looked for tries before it: the try launches at
/// once, where it waited for a later request.
#[test]
fn a_try_that_comes_due_while_a_request_is_served_is_waited_for() {
    let mut h = H::load(4, |b, hand| {
        charging(b);
        let slow = b.place::<u32>("Slow in");
        b.seed(slow, [1]);
        let hand = hand.clone();
        b.transition(
            "Slow",
            (TakeArc::new(slow).named("one"),),
            (),
            move |_: Lent<u32>| hand.move_on(secs(6)),
        )
        .inline();
    });
    h.send("fire", json!({"transition": "Charge"}));
    let lines = h.send("fire", json!({"transition": "Slow"}));
    assert_eq!(launched(&lines), ["Slow"]);
    assert_eq!(h.owner.wake_in(), Some(Duration::ZERO));
    assert_eq!(launched(&h.input(Input::Tick)), ["Charge"]);
    assert_eq!(h.owner.wake_in(), None);
}

/// A try due that waits for the thread `Mix` has wakes the owner once and
/// no more, however many inputs come before `Mix` lands.
#[test]
fn a_try_due_that_waits_for_a_thread_is_woken_for_once() {
    let mut h = H::load(1, |b, _| {
        let orders = b.place::<u32>("Orders");
        b.seed(orders, [7]);
        b.transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (),
            |_: Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
        )
        .tries(3)
        .wait_between_tries(Timing::after(secs(5)));
    });
    h.send("fire", json!({"transition": "Charge"}));
    h.wakes.take(1);
    h.input(Input::Returned);
    h.mixing();
    assert_eq!(h.pass(5), Vec::<Value>::new(), "due, and no thread for it");
    for _ in 0..2 {
        assert!(h.owner.wake_in() > Some(secs(1)), "Mix's limit alone");
        h.send("get_state", json!({}));
    }
    assert_eq!(launched(&h.landed()), ["Charge"]);
    h.wakes.take(1);
}

/// `Look`, inline, whose guard reads `clear`, outside the net, and is asked
/// again every 5 seconds, each asking noted in `asked`; in the subnet
/// `Tower` where `inside`.
fn looking(b: &mut NetBuilder, inside: bool, clear: &Arc<AtomicBool>, asked: &Arc<AtomicUsize>) {
    fn look(b: &mut NetBuilder, clear: &Arc<AtomicBool>, asked: &Arc<AtomicUsize>) {
        let sky = b.place::<u32>("Sky");
        b.seed(sky, [1]);
        let (clear, asked) = (Arc::clone(clear), Arc::clone(asked));
        b.transition(
            "Look",
            (TakeArc::new(sky).named("sky"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .guard(Guard::function("clear", ("sky",), move |_: &u32| {
            asked.fetch_add(1, Ordering::SeqCst);
            clear.load(Ordering::SeqCst)
        }))
        .reads_external_state(ExternalState::new().recheck_every(secs(5)));
    }
    if inside {
        let mut tower = NetBuilder::new();
        look(&mut tower, clear, asked);
        b.subnet_place("Tower", tower.build().unwrap());
    } else {
        look(b, clear, asked);
    }
}

/// The time comes to a recheck once the owner has looked and before its
/// wait is worked out: it looks again at once and acts on the answer, a yes
/// then, where that was asked for the wait alone and acted on only at the
/// next recheck. In a `"24/7"` net, which idles meanwhile: in the net loaded, with a request's firing in flight or
/// none, and in a net inside.
#[test]
fn a_recheck_that_comes_due_before_the_wait_is_worked_out_is_acted_on_at_once() {
    for (inside, mixing) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("inside {inside}, a firing in flight {mixing}");
        let (clear, asked) = (Arc::new(AtomicBool::new(false)), Arc::default());
        let (reads, counts) = (Arc::clone(&clear), Arc::clone(&asked));
        let mut h = H::hosted(Hosting::Continuous, 2, move |b, _| {
            looking(b, inside, &reads, &counts)
        });
        if mixing {
            h.mixing();
        } else {
            h.send("switch_off", json!({"transition": "Mix"}));
        }
        let lines = h.send("start", json!({}));
        assert!(!launched(&lines).contains(&"Look"), "{case}: {lines:#?}");
        h.hand.move_on(secs(5));
        clear.store(true, Ordering::SeqCst);
        assert_eq!(h.owner.wake_in(), Some(Duration::ZERO), "{case}");
        let lines = h.input(Input::Tick);
        let told = serde_json::to_string(&lines).unwrap();
        assert!(
            told.contains("\"Look\"") && told.contains("landed"),
            "{case}: {lines:#?}"
        );
        if mixing {
            h.landed();
        }
    }
}

/// Answered no again, it waits for the next recheck, and does not spin; nor
/// while the run's own firing is in flight, when no turn could ask it.
#[test]
fn a_recheck_acted_on_is_waited_for_afresh() {
    for turn_in_flight in [false, true] {
        let case = format!("the run's firing in flight {turn_in_flight}");
        let clear = Arc::new(AtomicBool::new(false));
        let mut h = H::hosted(Hosting::Continuous, 2, move |b, _| {
            looking(b, false, &clear, &Arc::default())
        });
        h.send("switch_off", json!({"transition": "Mix"}));
        h.send("start", json!({}));
        if turn_in_flight {
            // The run looked with nothing in flight before it.
            h.send("switch_on", json!({"transition": "Mix"}));
            h.gate.arrivals(1);
        }
        for _ in 0..2 {
            h.hand.move_on(secs(5));
            h.input(Input::Tick);
            let wait = h.owner.wake_in().expect("a recheck to come");
            assert!(wait > Duration::ZERO && wait <= secs(5), "{case}: {wait:?}");
        }
        if turn_in_flight {
            h.landed();
        }
    }
}

/// The wait is what the clock takes to read the instant, a part of a
/// nanosecond counted: woken once, the net fires what is due.
#[test]
fn a_net_on_a_clock_of_a_fractional_rate_wakes_once_for_what_is_due() {
    let mut h = H::load(4, |b, _| timed(b, "Bake", 1, true));
    h.send("set_clock_rate", json!({"rate": 0.333_333_333_333}));
    h.mixing();
    h.send("start", json!({}));
    let wait = h.owner.wake_in().expect("the clock moves");
    assert_eq!(wait, secs(3) + Duration::from_nanos(1));
    h.hand.move_on(wait);
    assert_eq!(launched(&h.input(Input::Tick)), ["Bake"]);
}
