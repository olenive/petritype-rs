//! A call looks for tries due once (`rules/firing.md` 27): one that comes
//! due, or free to launch, while the call works is left to the next call
//! that lands, which the runner makes itself, at once, on a clock that moves
//! (PROTOCOL.md §6.3), so that no try waits for a request. But an inline
//! firing's next try due at the instant its last failed runs in the call
//! that ran that one. No test sleeps or polls: the clock reads a source
//! moved by hand.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::control::Control;
use petritype::{
    Clock, Lent, ManualTime, Net, NetBuilder, ReadArc, Stepping, TakeArc, Timing,
    TransitionBuilder, TransitionId,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    UNIX_EPOCH + secs(1_797_066_000)
}

/// `name`, inline, which takes the one token of its own place, `act` its
/// function, handed the number of its call and saying whether it succeeds.
fn doing<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    act: impl Fn(u32) -> bool + Send + Sync + 'static,
) -> TransitionBuilder<'b> {
    let from = b.place::<u32>(format!("In {name}"));
    b.seed(from, [1]);
    let calls = AtomicU32::new(0);
    let mut built = b.transition(
        name,
        (TakeArc::new(from).named("x"),),
        (),
        move |_: Lent<u32>| {
            if act(calls.fetch_add(1, Ordering::SeqCst) + 1) {
                Ok(())
            } else {
                Err(std::io::Error::other("not yet"))
            }
        },
    );
    built.inline().real_time_limit(secs(600));
    built
}

/// `Other`, which fails its first try, its second due 5 seconds on.
fn other(b: &mut NetBuilder) -> TransitionId {
    doing(b, "Other", |call| call > 1)
        .tries(2)
        .wait_between_tries(Timing::after(secs(5)))
        .id()
}

/// `Mine`, of four tries, the first two failing: its second due `first`
/// seconds on, every later one at once. Each call takes 10 seconds.
fn mine(b: &mut NetBuilder, hand: &ManualTime, first: u64) {
    let moves = hand.clone();
    doing(b, "Mine", move |call| {
        moves.move_on(secs(10));
        call > 2
    })
    .tries(4)
    .wait_between_tries(Timing::wait_function(
        "pause",
        (),
        move |start: SystemTime, number: u32| {
            start.checked_add(secs(if number == 1 { first } else { 0 }))
        },
    ));
}

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    next: u64,
}

impl H {
    /// The net `make` builds, handed the source moved by hand that its clock
    /// goes by from nine.
    fn load(make: impl Fn(&mut NetBuilder, &ManualTime) + Send + Sync + 'static) -> H {
        let hand = ManualTime::new(nine());
        let source = hand.clone();
        let entry = NetEntry::new("desk", move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::real().source(source.clone()));
            make(&mut b, &source);
            Ok(b.build()?)
        });
        let mut owner = Owner::new(vec![entry], Default::default(), secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            hand,
            next: 0,
        };
        let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z", "rate": 1});
        let lines = h.lines("load", json!({"net": "desk", "threads": 4, "clock": clock}));
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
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

    fn lines(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    /// What a request that succeeds tells of its firings.
    fn send(&mut self, method: &str, params: Value) -> Vec<String> {
        let lines = self.lines(method, params);
        assert!(
            lines.iter().all(|line| line["error"].is_null()),
            "{lines:#?}"
        );
        told(&lines)
    }

    /// What the wake tells that the owner asks for now.
    fn woken(&mut self) -> Vec<String> {
        assert_eq!(self.owner.wake_in(), Some(Duration::ZERO), "a wake at once");
        told(&self.input(Input::Tick))
    }
}

/// What each line tells of a firing: its transition, but for a landing or a
/// failure, whose line names none, and what became of it.
fn told(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| match line["method"].as_str() {
            Some("nested") => &line["params"]["event"],
            _ => line,
        })
        .filter_map(|line| {
            let method = line["method"].as_str()?;
            let name = line["params"]["transition"].as_str().unwrap_or("?");
            ["launched", "try_failed", "try_launched", "landed", "failed"]
                .contains(&method)
                .then(|| format!("{name} {method}"))
        })
        .collect()
}

const AGAIN: [&str; 4] = [
    "Mine try_launched",
    "Mine try_failed",
    "Mine try_launched",
    "Mine landed",
];
const OTHER: [&str; 2] = ["Other try_launched", "Other landed"];

/// `Other`'s try came due while `Mine` ran in the call of a request, or of
/// the runner's own wake: the runner wakes at once for it, and not again.
#[test]
fn a_try_that_came_due_while_a_call_worked_launches_at_a_wake_at_once() {
    for by_a_wake in [false, true] {
        let first = u64::from(by_a_wake);
        let mut h = H::load(move |b, hand| {
            mine(b, hand, first);
            other(b);
        });
        if by_a_wake {
            h.send("fire", json!({"transition": "Mine"}));
            h.send("fire", json!({"transition": "Other"}));
            h.hand.move_on(secs(1));
            assert_eq!(h.woken(), AGAIN);
        } else {
            h.send("fire", json!({"transition": "Other"}));
            let told = h.send("fire", json!({"transition": "Mine"}));
            let launched = ["Mine launched", "Mine try_failed"];
            assert_eq!(told, [&launched[..], &AGAIN].concat());
        }
        assert_eq!(h.woken(), OTHER, "{by_a_wake}");
        assert_eq!(h.owner.wake_in(), None, "{by_a_wake}");
    }
}

/// A started net's turn is such a call too: `Mine`'s tries due at once run in
/// the turn that launches it, and `Other`'s, which came due meanwhile, before
/// the run chooses anything new.
#[test]
fn a_started_net_runs_every_try_due_at_once_in_the_turn_that_launches_the_firing() {
    let mut h = H::load(|b, hand| {
        mine(b, hand, 0);
        other(b);
        doing(b, "Free", |_| true);
    });
    h.send("fire", json!({"transition": "Other"}));
    let launched = ["Mine launched", "Mine try_failed"];
    let free = ["Free launched", "Free landed"];
    assert_eq!(
        h.send("start", json!({})),
        [&launched[..], &AGAIN, &OTHER, &free].concat()
    );
}

/// Two firings of `Peek`, reserved, read the token that carries `Other`'s
/// net, whose try has come due, or whose firing's deadline has passed. The
/// request that launches one, or cancels it, by name or by a press, looks
/// for tries due, and fails what is out of time, before that lets go of the
/// net: once the second has let go, the runner wakes at once for the try,
/// or to fail the firing (`rules/nets-inside-nets.md` 20), and neither after
/// the first nor after that wake.
#[test]
fn what_a_request_s_own_firing_held_back_in_a_net_happens_at_a_wake_at_once() {
    for (ends, deadline) in ["launch", "cancel", "press"]
        .into_iter()
        .flat_map(|ends| [(ends, false), (ends, true)])
    {
        let case = format!("{ends}, a deadline {deadline}");
        let mut h = H::load(move |b, _| {
            let mut inner = NetBuilder::new();
            inner.exposed();
            if deadline {
                doing(&mut inner, "Other", |call| call > 1)
                    .tries(2)
                    .wait_between_tries(Timing::after(secs(60)))
                    .net_time_deadline(Timing::after(secs(5)));
            } else {
                other(&mut inner);
            }
            let lot = b.place_nested::<Net>("Lot");
            b.seed(lot, [inner.build().unwrap()]);
            b.stepping(lot, Stepping::OuterFirst);
            let peeks = b.place::<u32>("Peeks");
            b.seed(peeks, [1, 2]);
            let peek = b
                .transition(
                    "Peek",
                    (
                        TakeArc::new(peeks).named("x"),
                        ReadArc::new(lot).named("net"),
                    ),
                    (),
                    |_: Lent<u32>, _: &Net| {},
                )
                .inline()
                .auto_concurrency(2)
                .waits_for_launch()
                .id();
            b.control(Control::launch("look", "Look", peek));
        });
        h.send("switch_off", json!({"transition": "Peek"}));
        assert_eq!(
            h.send("fire", json!({})),
            ["Other launched", "Other try_failed"]
        );
        h.send("switch_on", json!({"transition": "Peek"}));
        for _ in 0..2 {
            h.send("fire", json!({"transition": "Peek"}));
        }
        h.hand.move_on(secs(6));
        assert!(h.woken().is_empty(), "{case}: Peek holds the net");
        // The next try of the firing past its deadline.
        let later = deadline.then_some(secs(54));
        assert_eq!(h.owner.wake_in(), later, "{case}: held up");
        for left in [1, 0] {
            if ends == "press" {
                h.send("press", json!({"control": "look"}));
            } else {
                h.send(ends, json!({"transition": "Peek"}));
            }
            if left == 1 {
                let wake = h.owner.wake_in();
                assert_eq!(wake, later, "{case}: the other holds it still");
            }
        }
        let expected = if deadline {
            &["Other failed"][..]
        } else {
            &OTHER
        };
        assert_eq!(h.woken(), expected, "{case}");
        assert_eq!(h.owner.wake_in(), None, "{case}");
    }
}

/// `Other`'s try comes due while its transition is switched off, and a wake
/// of the runner's passes over it. Once a request switches the transition on, by name or by a press, the
/// runner wakes at once for the try, and for nothing once it has launched.
#[test]
fn a_due_try_switched_on_launches_at_a_wake_at_once() {
    for by in ["switch_on", "press"] {
        let mut h = H::load(|b, _| {
            let other = other(b);
            b.control(Control::switch("trying", "Trying", other));
        });
        let switch = |h: &mut H, on: bool| match (by, on) {
            ("press", _) => h.send("press", json!({"control": "trying", "value": on})),
            (_, true) => h.send("switch_on", json!({"transition": "Other"})),
            (_, false) => h.send("switch_off", json!({"transition": "Other"})),
        };
        h.send("fire", json!({"transition": "Other"}));
        switch(&mut h, false);
        assert_eq!(h.owner.wake_in(), None, "{by}: due nowhere");
        h.hand.move_on(secs(6));
        assert!(told(&h.input(Input::Tick)).is_empty(), "{by}");
        assert_eq!(h.owner.wake_in(), None, "{by}: due nowhere still");
        let told = switch(&mut h, true);
        assert!(told.is_empty(), "{by}: a setting launches nothing");
        assert_eq!(h.woken(), OTHER, "{by}");
        assert_eq!(h.owner.wake_in(), None, "{by}");
        switch(&mut h, true);
        assert_eq!(h.owner.wake_in(), None, "{by}: nothing is due");
    }
}
