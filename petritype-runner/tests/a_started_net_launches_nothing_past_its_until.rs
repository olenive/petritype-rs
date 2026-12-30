//! A started net given `until` on a clock that moves launches nothing once
//! that instant has passed, a due try included, and its stop names what was
//! due by then and did not launch (PROTOCOL.md §6.3), as the library's run
//! does (`rules/time.md` 21). `Mix` is in flight from nine until 15 seconds
//! past; `until` is 10; `Bake` has been due since 5. A try the run held
//! back launches right after the stop, as any does in a net not running. No
//! test sleeps or polls: the clock reads a source moved by hand, and
//! transition functions wait at gates.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing, TransitionBuilder};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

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

/// Moves `hand` on to `seconds` past nine, if it reads earlier.
fn move_to(hand: &ManualTime, seconds: u64) {
    if let Ok(left) = (nine() + secs(seconds)).duration_since(hand.time_of_day()) {
        hand.move_on(left);
    }
}

/// `name`, which takes the one token of its own place, `act` its function.
fn doing<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    act: impl Fn() -> std::io::Result<()> + Send + Sync + 'static,
) -> TransitionBuilder<'b> {
    let from = b.place::<u32>(format!("In {name}"));
    b.seed(from, [1]);
    b.transition(
        name,
        (TakeArc::new(from).named("x"),),
        (),
        move |_: Lent<u32>| act(),
    )
}

/// `name`, due `seconds` past nine.
fn timed<'b>(b: &'b mut NetBuilder, name: &str, seconds: u64) -> TransitionBuilder<'b> {
    let mut built = doing(b, name, || Ok(()));
    built.timing(Timing::after(secs(seconds)));
    built
}

/// `name`, inline, of two tries, whose first declines and whose next is due
/// `wait` seconds on, its second doing `then`.
fn tried<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    wait: u64,
    then: impl Fn() + Send + Sync + 'static,
) -> TransitionBuilder<'b> {
    let calls = AtomicUsize::new(0);
    let mut built = doing(b, name, move || {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(std::io::Error::other("declined"));
        }
        then();
        Ok(())
    });
    built
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(secs(wait)))
        .real_time_limit(secs(600));
    built
}

/// `Mix`, on a thread, which waits at `gate`, and fails where `fails`.
fn mix(b: &mut NetBuilder, gate: &Gate, fails: bool) {
    let held = gate.clone();
    doing(b, "Mix", move || {
        held.pass();
        if fails {
            return Err(std::io::Error::other("no"));
        }
        Ok(())
    })
    .real_time_limit(secs(600));
}

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    next: u64,
}

impl H {
    /// The net `make` builds, handed the source moved by hand its clock at
    /// nine reads, loaded with `threads`.
    fn load(
        threads: u32,
        make: impl Fn(&mut NetBuilder, &ManualTime) + Send + Sync + 'static,
    ) -> H {
        let hand = ManualTime::new(nine());
        let source = hand.clone();
        let entry = NetEntry::new("shop", move |_: &Params| -> Result<Net, LoadError> {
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
        let clock = json!({"kind": "simulated", "start": at(0), "rate": 1});
        let lines = h.send(
            "load",
            json!({"net": "shop", "threads": threads, "clock": clock}),
        );
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:#?}"
        );
        h
    }

    /// The lines of `input` and of each tick the owner then wants, but the
    /// `enabled` ones.
    fn input(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .filter(|line: &Value| line["method"] != "enabled")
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

    /// The lines of `start` until 10 seconds past nine, but its answer.
    fn start(&mut self) -> Vec<Value> {
        let mut lines = self.send("start", json!({"until": at(10)}));
        assert_eq!(lines.remove(0)["result"]["status"], "started");
        lines
    }

    /// The lines of the wake the owner asks for at `seconds` past nine.
    fn wake(&mut self, seconds: u64) -> Vec<Value> {
        let left = (nine() + secs(seconds))
            .duration_since(self.hand.time_of_day())
            .unwrap();
        assert!(self.owner.wake_in().is_some_and(|wake| wake <= left));
        self.hand.move_on(left);
        self.input(Input::Tick)
    }

    /// `Mix` let go of at 15 seconds past nine: the lines of its return.
    fn mix_returns(&mut self, gate: &Gate) -> Vec<Value> {
        move_to(&self.hand, 15);
        gate.open();
        self.wakes.take(1);
        self.input(Input::Returned)
    }
}

/// What each line tells: its method, and the transition of a launch.
fn told(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let method = line["method"].as_str().unwrap_or("answer");
            match (method, line["params"]["transition"].as_str()) {
                ("launched" | "try_launched", Some(name)) => format!("{method} {name}"),
                _ => method.to_owned(),
            }
        })
        .collect()
}

/// The params of the one `execution_stopped` of `lines`, but for those that say
/// why, checked against them.
fn stopped(lines: &[Value]) -> Value {
    let mut stops = lines
        .iter()
        .filter(|line| line["method"] == "execution_stopped");
    let stop = stops.next().unwrap_or_else(|| panic!("{lines:#?}"));
    assert!(stops.next().is_none(), "{lines:#?}");
    crate::why::without_why(&stop["params"])
}

fn bake() -> Value {
    json!({
        "kind": "clock",
        "at": at(5),
        "what": "fire",
        "transition": "Bake",
        "switched_off": false,
        "words": format!(
            "waits for the clock: transition \"Bake\" has been due to fire since {}",
            at(5)
        ),
    })
}

/// The run's own `Mix` passes `until`, the runner waking at 5 and at 10 or
/// not: the net stops once it has landed, launching nothing, and names
/// `Bake`, where it launched it, late.
#[test]
fn a_started_net_whose_own_firing_passes_until_launches_nothing_and_names_what_was_due() {
    for looks in [false, true] {
        let gate = Gate::new();
        let held = gate.clone();
        let mut h = H::load(1, move |b, _| {
            mix(b, &held, false);
            timed(b, "Bake", 5);
        });
        assert_eq!(told(&h.start()), ["launched Mix"]);
        if looks {
            assert!(h.wake(5).is_empty());
            assert!(h.wake(10).is_empty());
        }
        let lines = h.mix_returns(&gate);
        assert_eq!(told(&lines), ["landed", "execution_stopped"], "{looks}");
        assert_eq!(
            stopped(&lines),
            json!({
                "reason": "until_reached",
                "next_due": at(5),
                "waiting": bake(),
                "marking_stamp": 2,
                "running": false, "running_stamp": 2,
            }),
            "{looks}"
        );
        assert_eq!(h.owner.wake_in(), None, "{looks}");
    }
}

/// `Mix`, launched by a request, returned at 15 before the runner woke for
/// the instant: what lands lets nothing launch, whichever input comes next.
#[test]
fn a_started_net_launches_nothing_once_a_request_s_firing_has_returned_past_until() {
    for by_a_request in [false, true] {
        let gate = Gate::new();
        let held = gate.clone();
        let mut h = H::load(1, move |b, _| {
            mix(b, &held, false);
            timed(b, "Bake", 5);
        });
        h.send("fire", json!({"transition": "Mix"}));
        assert!(h.start().is_empty());
        let lines = if by_a_request {
            move_to(&h.hand, 15);
            gate.open();
            h.wakes.take(1);
            h.send("get_state", json!({}))
        } else {
            h.mix_returns(&gate)
        };
        let expected: &[&str] = if by_a_request {
            &["landed", "answer", "execution_stopped"]
        } else {
            &["landed", "execution_stopped"]
        };
        assert_eq!(told(&lines), expected);
        let stop = stopped(&lines);
        assert_eq!(
            (&stop["reason"], &stop["waiting"]),
            (&json!("until_reached"), &bake())
        );
    }
}

/// `Charge`'s second try, due at 5 or 12, waits while `Mix` holds the run
/// past `until`: the runner launches it right after the stop, whether that
/// names it or tells `Mix`'s failure.
#[test]
fn a_try_the_run_held_back_launches_once_the_net_has_stopped() {
    for (due, fails) in [(5, false), (12, false), (5, true), (12, true)] {
        let case = format!("due {due}, fails {fails}");
        let gate = Gate::new();
        let held = gate.clone();
        let mut h = H::load(1, move |b, _| {
            mix(b, &held, fails);
            tried(b, "Charge", due, || {});
        });
        h.send("fire", json!({"transition": "Charge"}));
        assert_eq!(told(&h.start()), ["launched Mix"], "{case}");
        // The time goes to 12 at once: neither try launches at that wake.
        assert!(h.wake(12).is_empty(), "{case}");
        assert_eq!(
            h.owner.wake_in(),
            Some(secs(600 - 12)),
            "{case}: only Mix's limit is waited for"
        );
        let lines = h.mix_returns(&gate);
        let ends = if fails { "failed" } else { "landed" };
        assert_eq!(
            told(&lines),
            [ends, "execution_stopped", "try_launched Charge", "landed"],
            "{case}"
        );
        assert_eq!(lines[2]["params"]["running"], false, "{case}");
        let stop = stopped(&lines);
        if fails {
            assert_eq!(stop["reason"], "transition_failed", "{case}");
        } else {
            assert_eq!(stop["reason"], "until_reached", "{case}");
            let named = (&stop["next_due"], &stop["waiting"]["what"]);
            if due == 5 {
                assert_eq!(named, (&json!(at(5)), &json!("try")), "{case}");
            } else {
                assert_eq!(named, (&Value::Null, &Value::Null), "{case}");
            }
        }
    }
}

/// `Mix`, inline here, takes until 15, and lands or fails with its next try
/// due at once: that try launches after the stop.
#[test]
fn a_started_net_whose_inline_firing_passes_until_launches_nothing_more() {
    for fails in [false, true] {
        let mut h = H::load(1, move |b, hand| {
            let (moves, calls) = (hand.clone(), AtomicUsize::new(0));
            doing(b, "Mix", move || {
                move_to(&moves, 15);
                if fails && calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Err(std::io::Error::other("declined"));
                }
                Ok(())
            })
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(Duration::ZERO))
            .real_time_limit(secs(600));
            timed(b, "Bake", 5).inline();
        });
        let lines = h.start();
        let expected: &[&str] = if fails {
            &[
                "launched Mix",
                "try_failed",
                "execution_stopped",
                "try_launched Mix",
                "landed",
            ]
        } else {
            &["launched Mix", "landed", "execution_stopped"]
        };
        assert_eq!(told(&lines), expected);
        let stop = stopped(&lines);
        assert_eq!(
            (&stop["reason"], &stop["waiting"]),
            (&json!("until_reached"), &bake())
        );
    }
}

/// `Charge`'s second try, due at 5, takes until 15, launched by a wake or by
/// the run's first turn: `Later`'s, due at 6, is left, and launches after the
/// stop, and `Bake`, due at 7.
#[test]
fn a_started_net_whose_inline_try_passes_until_launches_nothing_more() {
    for by_a_wake in [true, false] {
        let mut h = H::load(1, |b, hand| {
            let moves = hand.clone();
            tried(b, "Charge", 5, move || move_to(&moves, 15));
            tried(b, "Later", 6, || {});
            timed(b, "Bake", 7).inline();
        });
        h.send("fire", json!({"transition": "Charge"}));
        h.send("fire", json!({"transition": "Later"}));
        let lines = if by_a_wake {
            assert!(h.start().is_empty());
            h.wake(8)
        } else {
            move_to(&h.hand, 8);
            h.start()
        };
        assert_eq!(
            told(&lines),
            [
                "try_launched Charge",
                "landed",
                "execution_stopped",
                "try_launched Later",
                "landed",
            ],
            "{by_a_wake}"
        );
        assert_eq!(stopped(&lines)["waiting"]["transition"], "Later");
    }
}

/// The last turn fires one of two things due, and names the other, which a
/// turn more would launch.
#[test]
fn a_started_net_whose_last_turn_fires_one_of_two_due_names_the_other() {
    let mut h = H::load(1, |b, _| {
        timed(b, "Tick", 10).inline();
        timed(b, "Bake", 5).inline();
    });
    assert!(h.start().is_empty());
    let lines = h.wake(10);
    assert_eq!(
        told(&lines),
        ["launched Bake", "landed", "execution_stopped"]
    );
    let stop = stopped(&lines);
    assert_eq!(
        (
            &stop["reason"],
            &stop["waiting"]["transition"],
            &stop["next_due"]
        ),
        (&json!("until_reached"), &json!("Tick"), &json!(at(10)))
    );
}

/// The clock goes past `until` to 15 with nothing in flight: the turn the
/// runner wakes for is the last, and launches what was due by `until` alone.
/// `Late`, due at 12, neither launches nor is named, nor does it hold `Bake`
/// back, though of a higher priority; `Charge`'s try, due at 12, launches
/// once the net has stopped.
#[test]
fn the_last_turn_launches_only_what_was_due_by_until() {
    let fired = Arc::new(AtomicUsize::new(0));
    let counts = Arc::clone(&fired);
    let mut h = H::load(1, move |b, _| {
        timed(b, "Bake", 5).inline();
        timed(b, "Late", 12)
            .inline()
            .priority(petritype::Priority::number(1.0));
        let counts = Arc::clone(&counts);
        tried(b, "Charge", 12, move || {
            counts.fetch_add(1, Ordering::SeqCst);
        });
    });
    h.send("fire", json!({"transition": "Charge"}));
    assert!(h.start().is_empty());
    let lines = h.wake(15);
    assert_eq!(
        told(&lines),
        [
            "launched Bake",
            "landed",
            "execution_stopped",
            "try_launched Charge",
            "landed",
        ]
    );
    assert_eq!(fired.load(Ordering::SeqCst), 1);
    assert_eq!(
        stopped(&lines),
        json!({"reason": "until_reached", "marking_stamp": 4, "running": false, "running_stamp": 2})
    );
}

/// The runner wakes at 5, or at 10, the clock then reading 15: `Bake`
/// fires, and `Cake`, due at 12, neither fires nor is named.
#[test]
fn a_late_last_turn_fires_only_what_was_due_by_until() {
    for bake in [false, true] {
        let mut h = H::load(4, move |b, _| {
            if bake {
                timed(b, "Bake", 5).inline();
            }
            timed(b, "Cake", 12).inline();
        });
        assert!(told(&h.start()).is_empty());
        let lines = h.wake(15);
        let expected: &[&str] = if bake {
            &["launched Bake", "landed", "execution_stopped"]
        } else {
            &["execution_stopped"]
        };
        assert_eq!(told(&lines), expected, "{bake}");
        let stop = stopped(&lines);
        assert_eq!(stop["reason"], "until_reached", "{bake}");
        assert_eq!(stop["waiting"], Value::Null, "{bake}");
    }
}

/// `Charge`'s try, due at 12, is not the run's: the runner launches it once
/// the net has stopped after its late last turn, as in any net not running.
#[test]
fn a_try_due_after_until_launches_once_the_late_last_turn_has_ended() {
    for beside in [false, true] {
        let mut h = H::load(4, move |b, _| {
            tried(b, "Charge", 12, || {});
            if beside {
                timed(b, "Bake", 5).inline();
            }
        });
        h.send("fire", json!({"transition": "Charge"}));
        assert!(told(&h.start()).is_empty());
        let lines = h.wake(15);
        let turn: &[&str] = if beside {
            &["launched Bake", "landed"]
        } else {
            &[]
        };
        let after = ["execution_stopped", "try_launched Charge", "landed"];
        assert_eq!(told(&lines), [turn, &after].concat(), "{beside}");
        let stop = stopped(&lines);
        assert_eq!(stop["reason"], "until_reached", "{beside}");
        assert_eq!(stop["waiting"], Value::Null, "{beside}");
    }
}

/// A request that fires `Cake`, due at 12, comes at 15, before the runner's
/// wake: it launches, as the program's own launch, and the late last turn
/// then ends the run.
#[test]
fn a_request_fires_what_came_due_after_until_as_the_run_s_last_turn_begins() {
    let mut h = H::load(4, |b, _| {
        timed(b, "Cake", 12).inline();
    });
    assert!(told(&h.start()).is_empty());
    move_to(&h.hand, 15);
    let lines = h.send("fire", json!({"transition": "Cake"}));
    let told: Vec<String> = told(&lines);
    assert!(told.contains(&"launched Cake".to_owned()), "{lines:#?}");
    assert_eq!(told.last().unwrap(), "execution_stopped");
    assert_eq!(stopped(&lines)["reason"], "until_reached");
}

/// The late last turn goes as any: `Charge`'s try, due at 5, takes longer
/// still, and `Later`'s, due at 6, and `Bake`, due at 7, launch after it.
#[test]
fn a_try_that_takes_long_in_the_last_turn_keeps_nothing_due_by_until_from_it() {
    let mut h = H::load(4, |b, hand| {
        let moves = hand.clone();
        tried(b, "Charge", 5, move || move_to(&moves, 20));
        tried(b, "Later", 6, || {});
        timed(b, "Bake", 7).inline();
    });
    for name in ["Charge", "Later"] {
        h.send("fire", json!({"transition": name}));
    }
    assert!(told(&h.start()).is_empty());
    let lines = h.wake(15);
    let expected = [
        "try_launched Charge",
        "landed",
        "try_launched Later",
        "landed",
        "launched Bake",
        "landed",
        "execution_stopped",
    ];
    assert_eq!(told(&lines), expected);
    assert_eq!(stopped(&lines)["reason"], "until_reached");
}
