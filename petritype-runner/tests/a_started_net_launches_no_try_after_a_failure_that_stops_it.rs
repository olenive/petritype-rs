//! Where a started net's wake or turn meets a failure that ends its run, a
//! firing's or a key's, the run launches nothing more, a try due included
//! (`rules/firing.md` 4): it stops. The try, due and free to launch once the
//! net no longer runs, launches in the next call that lands, which on a
//! clock that moves the runner makes itself, at once (PROTOCOL.md §6.3). No
//! test sleeps or polls: a function on a thread waits at a gate, and the
//! clock stands still or reads a source moved by hand.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing, TransitionBuilder};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    UNIX_EPOCH + secs(1_797_066_000)
}

/// `name`, inline, of two tries, its first `failing` calls failing, its
/// second try due 5 seconds after its first failed.
fn tried<'b>(b: &'b mut NetBuilder, name: &str, failing: u32) -> TransitionBuilder<'b> {
    let from = b.place::<u32>(format!("{name} in"));
    b.seed(from, [1]);
    let calls = AtomicU32::new(0);
    let mut built = b.transition(
        name,
        (TakeArc::new(from).named("x"),),
        (),
        move |_: Lent<u32>| {
            if calls.fetch_add(1, Ordering::SeqCst) < failing {
                Err(std::io::Error::other("not yet"))
            } else {
                Ok(())
            }
        },
    );
    built
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(secs(5)));
    built
}

/// `Mix`, on a thread, which waits at `gate` and then fails.
fn mixing(b: &mut NetBuilder, gate: &Gate) {
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    let held = gate.clone();
    b.transition(
        "Mix",
        (TakeArc::new(jobs).named("job"),),
        (),
        move |_: Lent<u32>| {
            held.pass();
            Err::<(), _>(std::io::Error::other("the oven is cold"))
        },
    )
    .real_time_limit(secs(600));
}

/// A net with `Other` alone.
fn till() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    tried(&mut b, "Other", 1);
    b.build().unwrap()
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    hand: ManualTime,
    moving: bool,
    next: u64,
}

impl H {
    /// The net `make` builds, handed the gate, loaded on a clock that reads
    /// nine and moves, or stands still.
    fn load(moving: bool, make: impl Fn(&mut NetBuilder, &Gate) + Send + Sync + 'static) -> H {
        let (gate, hand) = (Gate::new(), ManualTime::new(nine()));
        let (held, source) = (gate.clone(), hand.clone());
        let entry = NetEntry::new("shop", move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::real().source(source.clone()));
            make(&mut b, &held);
            Ok(b.build()?)
        });
        let mut owner = Owner::new(vec![entry], Default::default(), secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            hand,
            moving,
            next: 0,
        };
        let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z",
                           "rate": u32::from(moving)});
        let lines = h.send("load", json!({"net": "shop", "threads": 4, "clock": clock}));
        assert!(lines.last().unwrap().get("result").is_some(), "{lines:#?}");
        h
    }

    /// The lines `input` makes, and those of each tick the run then asks
    /// for, but the `enabled` ones.
    fn input(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str::<Value>(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .filter(|line| line["method"] != "enabled")
            .filter(|line| line["params"]["event"]["method"] != "enabled")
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

    /// The clock five seconds on, a request of the program's where it stands
    /// still, with what that tells.
    fn on(&mut self) -> Vec<Value> {
        if self.moving {
            self.hand.move_on(secs(5));
            Vec::new()
        } else {
            self.send("advance", json!({"by": 5}))
        }
    }

    /// `Mix` let go, its return heard.
    fn mix_returns(&mut self) -> Vec<Value> {
        self.gate.arrivals(1);
        self.gate.open();
        self.wakes.take(1);
        self.input(Input::Returned)
    }

    /// What the next call that lands tells: on a clock that moves the
    /// owner's own, which it asks for at once, and else a request's.
    fn next_call(&mut self) -> Vec<Value> {
        if !self.moving {
            assert_ne!(self.owner.wake_in(), Some(Duration::ZERO), "no wake comes");
            let mut lines = self.send("cancel", json!({"firing": 99}));
            assert_eq!(lines.pop().unwrap()["error"]["code"], "not_reserved");
            return lines;
        }
        assert_eq!(self.owner.wake_in(), Some(Duration::ZERO), "a wake at once");
        let lines = self.input(Input::Tick);
        assert_ne!(self.owner.wake_in(), Some(Duration::ZERO), "and no other");
        lines
    }

    /// `Other`'s try, held back by the failure that stopped the run, launches
    /// and lands in the next call that lands, the net not running.
    fn other_follows(&mut self, case: &str) {
        let lines = self.next_call();
        let told = moments(&lines);
        assert_eq!(told, OTHER, "{case}: {lines:#?}");
        for line in &lines {
            assert_eq!(line["params"]["running"], false, "{case}: {line}");
        }
    }
}

const OTHER: [&str; 2] = ["try_launched Other", "landed Other"];

/// Each line that tells of a firing, in the loaded net or one inside it, or
/// that the net stopped: its method and transition.
fn moments(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| match line["method"].as_str() {
            Some("nested") => &line["params"]["event"],
            _ => line,
        })
        .filter_map(|line| {
            let method = line["method"].as_str()?;
            match line["params"]["transition"].as_str() {
                Some(name) => Some(format!("{method} {name}")),
                None => (method == "execution_stopped").then(|| method.to_owned()),
            }
        })
        .collect()
}

/// The reason and the message of the stop `lines` end with.
fn stopped(lines: &[Value]) -> (&str, &str) {
    let params = &lines.last().expect("a line")["params"];
    assert_eq!(params["running"], false);
    let field = |name: &str| params[name].as_str().expect("a text");
    (field("reason"), field("message"))
}

/// `Mix`, the run's own firing, returns and fails as `Other`'s try is due,
/// in the loaded net or a subnet.
#[test]
fn a_failure_a_wake_lands_stops_the_net_before_a_due_try_launches() {
    for moving in [false, true] {
        for inside in [false, true] {
            let case = format!("moving {moving}, inside {inside}");
            let mut h = H::load(moving, move |b, gate| {
                mixing(b, gate);
                if inside {
                    b.subnet_place("Till", till());
                } else {
                    tried(b, "Other", 1);
                }
            });
            h.send("switch_off", json!({"transition": "Mix"}));
            h.send("fire", json!({}));
            h.send("switch_on", json!({"transition": "Mix"}));
            let begun = moments(&h.send("start", json!({})));
            assert_eq!(begun, ["launched Mix"], "{case}");
            assert_eq!(moments(&h.on()), [""; 0], "{case}");
            let lines = h.mix_returns();
            assert_eq!(
                moments(&lines),
                ["failed Mix", "execution_stopped"],
                "{case}"
            );
            let why = ("transition_failed", "the oven is cold");
            assert_eq!(stopped(&lines), why, "{case}");
            h.other_follows(&case);
        }
    }
}

/// The lines of the wire, whole: no stamp is spent between the `failed`
/// and the stop.
#[test]
fn the_lines_of_a_failure_that_stops_the_net_and_of_the_try_after_it() {
    for moving in [false, true] {
        let mut h = H::load(moving, |b, gate| {
            mixing(b, gate);
            tried(b, "Other", 1);
        });
        h.send("fire", json!({"transition": "Other"}));
        h.send("start", json!({}));
        h.on();
        assert_eq!(
            h.mix_returns(),
            [
                json!({"method": "failed", "params": {
                    "firing": 2, "transition": "Mix", "kind": "transition_function",
                    "error": "the oven is cold",
                    "put_back": [{"arc": "job", "place": "Jobs", "id": "0"}],
                    "marking_stamp": 4, "running": true, "running_stamp": 1}}),
                json!({"method": "execution_stopped", "params": {
                    "reason": "transition_failed", "error_type": "error",
                    "message": "the oven is cold",
                    "marking_stamp": 4, "running": false, "running_stamp": 2}}),
            ],
            "moving {moving}"
        );
        assert_eq!(
            h.next_call(),
            [
                json!({"method": "try_launched", "params": {
                    "firing": 1, "transition": "Other", "try_number": 2,
                    "launched_at": "2026-12-12T09:00:05.000Z",
                    "marking_stamp": 5, "running": false, "running_stamp": 2}}),
                json!({"method": "landed", "params": {
                    "firing": 1, "transition": "Other", "produced": [], "duration_ms": 0.0,
                    "marking_stamp": 6, "running": false, "running_stamp": 2}}),
            ],
            "moving {moving}"
        );
    }
}

/// `Bad`, due as `Other` is and before it, fails for good as the wake or the
/// turn tries it, or by its deadline as that looks. `Mix` keeps the run
/// going.
#[test]
fn a_firing_whose_try_or_deadline_was_due_first_fails_and_the_next_try_does_not_launch() {
    for moving in [false, true] {
        for deadline in [false, true] {
            for by_a_turn in [false, true] {
                // On a clock that stands still an advance brings a turn.
                if !moving && !by_a_turn {
                    continue;
                }
                let case = format!("moving {moving}, deadline {deadline}, turn {by_a_turn}");
                let mut h = H::load(moving, move |b, gate| {
                    mixing(b, gate);
                    let limit = Timing::after(secs(if deadline { 5 } else { 600 }));
                    tried(b, "Bad", 2).net_time_deadline(limit);
                    tried(b, "Other", 1);
                });
                for name in ["Bad", "Other", "Mix"] {
                    h.send("fire", json!({"transition": name}));
                }
                let lines = if by_a_turn && moving {
                    h.on();
                    h.send("start", json!({}))
                } else {
                    h.send("start", json!({}));
                    let told = h.on();
                    if moving { h.input(Input::Tick) } else { told }
                };
                let tries: &[&str] = if deadline { &[] } else { &["try_launched Bad"] };
                let ends = ["failed Bad", "execution_stopped"];
                assert_eq!(moments(&lines), [tries, &ends].concat(), "{case}");
                assert_eq!(stopped(&lines).0, "transition_failed", "{case}");
                h.other_follows(&case);
                h.gate.open();
            }
        }
    }
}

/// `Load`, in the bay `Bays` holds, lands at its second try, due first, and
/// the bay's key, which counts what is loaded, fails: the key stops the net,
/// and `Other`'s try waits until then.
#[test]
fn a_key_that_fails_as_a_wake_or_a_turn_lands_stops_the_net_before_a_due_try_launches() {
    for moving in [false, true] {
        for by_a_turn in [false, true] {
            if !moving && !by_a_turn {
                continue;
            }
            let case = format!("moving {moving}, turn {by_a_turn}");
            let mut h = H::load(moving, |b, gate| {
                let mut inner = NetBuilder::new();
                inner.exposed();
                tried(&mut inner, "Load", 1);
                let bays = b.place_nested::<Net>("Bays");
                b.key(bays, "crates", |bay: &Net| {
                    let crates = bay.place_named("Load in").expect("declared");
                    let left = bay.count(crates) + bay.firings_between_tries().len();
                    assert!(left > 0, "the key broke");
                    1_i64
                });
                b.seed(bays, [inner.build().unwrap()]);
                b.subnet_place("Till", till());
                mixing(b, gate);
            });
            h.send("fire", json!({"transition": "Mix"}));
            for name in ["Load", "Other"] {
                let told = h.send("fire", json!({}));
                assert_eq!(moments(&told)[0], format!("launched {name}"), "{told:#?}");
            }
            let lines = if by_a_turn && moving {
                h.on();
                h.send("start", json!({}))
            } else {
                h.send("start", json!({}));
                let told = h.on();
                if moving { h.input(Input::Tick) } else { told }
            };
            assert_eq!(
                moments(&lines),
                ["try_launched Load", "landed Load", "execution_stopped"],
                "{case}: {lines:#?}"
            );
            assert_eq!(stopped(&lines).0, "key_failed", "{case}");
            h.other_follows(&case);
            h.gate.open();
        }
    }
}

/// So too where the run was given an `until` that has not come: the try is
/// held back by the failure, not by `until`, and launches in the call after
/// the stop.
#[test]
fn a_try_the_failure_holds_back_is_not_one_until_holds_back() {
    let mut h = H::load(true, |b, gate| {
        mixing(b, gate);
        tried(b, "Other", 1);
    });
    h.send("fire", json!({"transition": "Other"}));
    h.send("start", json!({"until": "2026-12-12T09:01:00.000Z"}));
    h.on();
    assert_eq!(
        moments(&h.mix_returns()),
        ["failed Mix", "execution_stopped"]
    );
    h.other_follows("until");
}

/// A try not due yet as the failure stops the net launches at its instant,
/// at a wake on a clock that moves and by a request on one that stands
/// still.
#[test]
fn a_try_due_later_launches_at_its_instant_though_a_failure_stopped_the_net() {
    for moving in [false, true] {
        let mut h = H::load(moving, |b, gate| {
            mixing(b, gate);
            tried(b, "Other", 1);
        });
        h.send("fire", json!({"transition": "Other"}));
        h.send("start", json!({}));
        assert_eq!(
            moments(&h.mix_returns()),
            ["failed Mix", "execution_stopped"]
        );
        assert_eq!(h.owner.wake_in(), moving.then_some(secs(5)));
        assert_eq!(moments(&h.on()), [""; 0]);
        h.other_follows(&format!("moving {moving}"));
    }
}

/// A failure that switched its transition off ends no run: `Other`'s try
/// launches in the call that landed it.
#[test]
fn a_failure_that_ends_no_run_holds_back_no_try() {
    let mut h = H::load(true, |b, gate| {
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let held = gate.clone();
        b.transition(
            "Mix",
            (TakeArc::new(jobs).named("job"),),
            (),
            move |_: Lent<u32>| {
                held.pass();
                Err::<(), _>(std::io::Error::other("the oven is cold"))
            },
        )
        .switched_off_when_failed(true);
        tried(b, "Other", 1);
    });
    h.send("fire", json!({"transition": "Other"}));
    h.send("start", json!({}));
    h.on();
    let told = moments(&h.mix_returns());
    assert_eq!(
        told[..4],
        ["failed Mix", "switched Mix", OTHER[0], OTHER[1]],
        "{told:?}"
    );
}
