//! A `landed` carries the time its transition function took as `duration_ms`
//! (PROTOCOL.md §6.3), from the launch of its try until the function
//! returned, on the net's source of real time, and so does its log entry:
//! also for a function that runs within a call, whose lines the runner
//! writes once the call is over. No test sleeps: the source is moved by
//! hand.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing, TransitionBuilder};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// `Work`, which takes 10 seconds a call and fails its first `fails`.
fn work<'b>(b: &'b mut NetBuilder, hand: &ManualTime, fails: u32) -> TransitionBuilder<'b> {
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    let (moves, calls) = (hand.clone(), AtomicU32::new(0));
    let mut work = b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (),
        move |_: Lent<u32>| {
            moves.move_on(secs(10));
            match calls.fetch_add(1, Ordering::SeqCst) < fails {
                true => Err(std::io::Error::other("declined")),
                false => Ok(()),
            }
        },
    );
    work.real_time_limit(secs(600));
    work
}

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    next: u64,
}

impl H {
    fn load(make: impl Fn(&mut NetBuilder, &ManualTime) + Send + Sync + 'static) -> H {
        let hand = ManualTime::new(UNIX_EPOCH);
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
        let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z", "rate": 1});
        h.lines("load", json!({"net": "shop", "clock": clock}));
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
        let lines = self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }));
        let error = lines.iter().find(|line| !line["error"].is_null());
        assert_eq!(error, None);
        lines
    }

    /// The `duration_ms` of the one entry of the log.
    fn logged(&mut self) -> Value {
        let lines = self.lines("get_log", json!({}));
        let entries = lines[0]["result"]["entries"].as_array().unwrap().clone();
        assert_eq!(entries.len(), 1, "{entries:#?}");
        entries[0]["duration_ms"].clone()
    }
}

/// The `duration_ms` of the one `landed` of `lines`, in the loaded net or
/// inside.
fn landed(lines: &[Value]) -> Value {
    let landed: Vec<&Value> = lines
        .iter()
        .map(|line| match line["method"] == "nested" {
            true => &line["params"]["event"],
            false => line,
        })
        .filter(|line| line["method"] == "landed")
        .collect();
    assert_eq!(landed.len(), 1, "{lines:#?}");
    landed[0]["params"]["duration_ms"].clone()
}

/// In the call of a `fire`, by name or not, of a `step` and of a started
/// net's turn; in a net inside; and at a runner's wake for a later try. Of
/// a firing tried again at once, the time is that of the try that landed.
#[test]
fn an_inline_function_that_takes_ten_seconds_is_told_so() {
    let fires = [
        ("fire", json!({"transition": "Work"})),
        ("fire", json!({})),
        ("step", json!({})),
        ("start", json!({})),
    ];
    for (method, params) in fires {
        for fails in [0, 1] {
            let case = format!("{method} {params}, {fails} failing");
            let mut h = H::load(move |b, hand| {
                let at_once = Timing::wait_function("at once", (), |start, _: u32| Some(start));
                work(b, hand, fails)
                    .inline()
                    .tries(2)
                    .wait_between_tries(at_once);
            });
            let lines = h.lines(method, params.clone());
            assert_eq!(landed(&lines), 10_000.0, "{case}");
            assert_eq!(h.logged(), 10_000.0, "{case}");
        }
    }

    let mut h = H::load(|b, hand| {
        let mut inner = NetBuilder::new();
        inner.exposed();
        work(&mut inner, hand, 1)
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(secs(5)));
        b.subnet_place("Desk", inner.build().unwrap());
    });
    h.lines("fire", json!({}));
    h.hand.move_on(secs(5));
    assert_eq!(h.owner.wake_in(), Some(Duration::ZERO));
    let lines = h.input(Input::Tick);
    assert_eq!(landed(&lines), 10_000.0, "a try inside");
    assert_eq!(h.logged(), 10_000.0, "a try inside");
}

/// `Work`, on a thread, returns after 10 seconds, and the runner lands it 5
/// seconds later.
#[test]
fn a_function_on_a_thread_is_told_with_the_time_it_took_and_not_until_it_landed() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut h = H::load(move |b, hand| {
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let (moves, held) = (hand.clone(), held.clone());
        b.transition(
            "Work",
            (TakeArc::new(jobs).named("job"),),
            (),
            move |_: Lent<u32>| {
                held.pass();
                moves.move_on(secs(10));
            },
        )
        .real_time_limit(secs(600));
    });
    h.lines("fire", json!({"transition": "Work"}));
    gate.open();
    h.wakes.take(1);
    h.hand.move_on(secs(5));
    let lines = h.input(Input::Returned);
    assert_eq!(landed(&lines), 10_000.0);
    assert_eq!(h.logged(), 10_000.0);
}

/// `Pump`, which has no transition function, waits for its launch.
fn pump(b: &mut NetBuilder) {
    let water = b.quantitative_place::<f64>("Water");
    b.seed_amount(water, 3.0);
    let mut pump = b.transition_no_function("Pump");
    pump.amount_arc(water.take(1.0).named("water"));
    pump.waits_for_launch();
}

/// Nothing ran, however long the firing stood reserved (PROTOCOL.md §7.1):
/// in the loaded net and in a net inside, whether it is cancelled or
/// launched.
#[test]
fn a_reservation_with_no_transition_function_is_told_with_no_time() {
    for inside in [false, true] {
        for end in ["cancel", "launch"] {
            let case = format!("{end}, inside: {inside}");
            let mut h = H::load(move |b, _| match inside {
                false => pump(b),
                true => {
                    let mut inner = NetBuilder::new();
                    inner.exposed();
                    pump(&mut inner);
                    b.subnet_place("Works", inner.build().unwrap());
                }
            });
            let reserved = h.lines("fire", json!({}));
            h.hand.move_on(secs(10));
            let mut firing = json!({"firing": 1});
            if inside {
                let nested = reserved.iter().find(|line| line["method"] == "nested");
                firing["nested_id"] = nested.expect("a line")["params"]["nested_id"].clone();
            }
            let lines = h.lines(end, firing);
            if end == "launch" {
                assert_eq!(landed(&lines), 0.0, "{case}");
            }
            assert_eq!(h.logged(), 0.0, "{case}");
        }
    }
}

/// The same in the log of a host program's net while no viewer listens.
#[test]
fn nor_with_no_one_listening() {
    for cancelled in [false, true] {
        let hand = ManualTime::new(UNIX_EPOCH);
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::real().source(hand.clone()));
        pump(&mut b);
        let mut host = petritype_runner::Host::new("pump", b.build().unwrap());
        host.set_listening(false);
        host.change(|net| {
            let pump = net.transition_named("Pump").expect("the transition");
            net.fire(pump).expect("it is reserved");
        });
        hand.move_on(secs(10));
        host.change(|net| {
            let pump = net.transition_named("Pump").expect("the transition");
            match cancelled {
                true => drop(net.cancel(pump).expect("it is reserved")),
                false => drop(
                    net.launch(pump, petritype::control::Value::None)
                        .expect("it is reserved"),
                ),
            }
        });
        let asked = json!({"id": "1", "method": "get_log", "params": {}}).to_string();
        let answer: Value = serde_json::from_str(&host.request(&asked)[0]).unwrap();
        let entries = answer["result"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{entries:#?}");
        assert_eq!(entries[0]["duration_ms"], 0.0, "cancelled: {cancelled}");
    }
}
