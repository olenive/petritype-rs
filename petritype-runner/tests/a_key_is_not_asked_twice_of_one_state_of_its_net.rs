//! How often the key of a token whose net several due tries change in one
//! call is asked, and of what (`rules/nets-and-tokens.md` 9): a catch-up,
//! the library's or the runner's own at a wake, asks it once, as it ends, of
//! the net as the call left it; a run of either mode and a started net ask
//! it once each try has landed, never with an inline one between its launch
//! and its own landing; and whatever launches the tries never asks it twice
//! of one state of that net. No test sleeps or polls: the clock
//! stands still, or reads a source moved by hand.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::drivers::{self, Limits, Mode};
use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, PlaceRef, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

const WAIT: Duration = Duration::from_secs(5);

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_797_066_000)
}

/// A state of a yard as its key was handed it: how many jobs were done, and
/// all else a key can read of what goes on there.
#[derive(Debug, Clone, PartialEq)]
struct State {
    done: usize,
    in_flight: usize,
    under_way: String,
}

type Asked = Arc<Mutex<Vec<State>>>;

/// `Yards` holds a yard whose `Work`, inline, moves each of `jobs` jobs to
/// `Done`, the first `declined` tries of each declined, the next 5 seconds
/// on; its key records each state it is asked of.
fn yards(b: &mut NetBuilder, jobs: u32, declined: u32, asked: &Asked) -> PlaceRef<Net> {
    let mut yard = NetBuilder::new();
    yard.exposed();
    let todo = yard.place::<u32>("Todo");
    let done = yard.place::<u32>("Done");
    yard.seed(todo, 0..jobs);
    let calls = AtomicU32::new(0);
    yard.transition(
        "Work",
        (TakeArc::new(todo).named("job"),),
        (done.named("done").passing_on("job"),),
        move |job: Lent<u32>| {
            if calls.fetch_add(1, Ordering::SeqCst) < jobs * declined {
                Err(std::io::Error::other("declined"))
            } else {
                Ok((job.pass_on(),))
            }
        },
    )
    .inline()
    .auto_concurrency(3)
    .tries(3)
    .wait_between_tries(Timing::after(WAIT));
    b.exposed();
    let yards = b.place_nested::<Net>("Yards");
    let asked = Arc::clone(asked);
    b.key(yards, "done", move |yard: &Net| {
        let done = yard.count(done.id());
        let tries: Vec<_> = yard
            .firings_between_tries()
            .iter()
            .map(|each| (each.firing, each.try_number, each.next_try_at))
            .collect();
        asked.lock().unwrap().push(State {
            done,
            in_flight: yard.firings_in_flight().len(),
            under_way: format!(
                "{tries:?} {:?} {:?}",
                yard.firings_in_flight(),
                yard.counts()
            ),
        });
        done as i64
    });
    b.seed(yards, [yard.build().unwrap()]);
    yards
}

/// What was asked since the last take.
fn take(asked: &Asked) -> Vec<State> {
    std::mem::take(&mut asked.lock().unwrap())
}

/// The states asked as each round of the tries of `jobs` firings comes due,
/// all at once, and `how` launches them, `declined` rounds of them.
fn asked_by_the_library(jobs: u32, declined: u32, how: &str) -> Vec<Vec<State>> {
    let asked = Asked::default();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    yards(&mut b, jobs, declined, &asked);
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    for _ in 0..jobs {
        net.fire(None).unwrap().expect("a job");
    }
    let round = |_| {
        net.advance_by(WAIT).unwrap();
        take(&asked);
        match how {
            "a catch-up" => drop(net.catch_up_deep().unwrap()),
            "a sequential run" => {
                drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
            }
            _ => drop(drivers::run(&mut net, Mode::Concurrent, Limits::default()).unwrap()),
        }
        take(&asked)
    };
    (0..declined).map(round).collect()
}

/// The same, as the runner wakes for the tries, the net started or not.
fn asked_by_the_runner(jobs: u32, declined: u32, running: bool) -> Vec<Vec<State>> {
    let asked = Asked::default();
    let hand = ManualTime::new(nine());
    let (source, recorded) = (hand.clone(), Arc::clone(&asked));
    let entry = NetEntry::new("yards", move |_: &Params| -> Result<Net, LoadError> {
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(source.clone()));
        yards(&mut b, jobs, declined, &recorded);
        let mut net = b.build()?;
        net.check_kept_answers(false);
        Ok(net)
    });
    let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
    let wakes = Wakes::of(&mut owner);
    let mut send = |method: &str, params: Value| {
        let request = Request {
            id: "1".into(),
            method: method.into(),
            params,
        };
        settle(&mut owner, &wakes, Input::Request(request), false);
    };
    let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z", "rate": 1});
    send(
        "load",
        json!({"net": "yards", "threads": 4, "clock": clock}),
    );
    for _ in 0..jobs {
        send("fire", json!({}));
    }
    if running {
        send("start", json!({}));
    }
    let round = |_| {
        take(&asked);
        hand.move_on(WAIT);
        settle(&mut owner, &wakes, Input::Tick, false);
        take(&asked)
    };
    (0..declined).map(round).collect()
}

/// The first of three due tries to land fails the yard's key: the run of
/// either mode ends with that, and the other two stay due.
#[test]
fn a_run_launches_no_due_try_after_one_whose_landing_failed_a_key() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()));
        let yards = yards(&mut b, 3, 1, &Asked::default());
        b.key(yards, "breaks", |yard: &Net| {
            match yard.count(yard.place_named("Done").unwrap()) {
                1 => f64::NAN,
                done => done as f64,
            }
        });
        let mut net = b.build().unwrap();
        for _ in 0..3 {
            net.fire(None).unwrap().expect("a job");
        }
        net.advance_by(WAIT).unwrap();
        let error = drivers::run(&mut net, mode, Limits::default()).expect_err("the key ends it");
        assert!(error.to_string().contains("breaks"), "{mode:?}: {error}");
        assert_eq!(net.in_flight_summary().between_tries, 2, "{mode:?}");
    }
}

/// `jobs`, then how many tries of each are declined: the tries due land, or
/// are declined once more before they do.
const CASES: [(u32, u32); 4] = [(2, 1), (3, 1), (2, 2), (3, 2)];

#[test]
fn a_catch_up_asks_once_of_the_net_as_every_try_due_left_it() {
    for (jobs, declined) in CASES {
        for (how, asked) in [
            (
                "library",
                asked_by_the_library(jobs, declined, "a catch-up"),
            ),
            ("runner", asked_by_the_runner(jobs, declined, false)),
        ] {
            let done: Vec<Vec<usize>> = asked
                .iter()
                .map(|round| round.iter().map(|state| state.done).collect())
                .collect();
            let mut expected = vec![vec![0]; declined as usize - 1];
            expected.push(vec![jobs as usize]);
            assert_eq!(done, expected, "{how}, {jobs} tries, {declined} declined");
        }
    }
}

/// A run launches nothing after a key that failed, so it asks before each
/// launch that follows a change, and as the last try lands.
#[test]
fn a_run_asks_once_each_try_has_landed_and_with_none_in_flight() {
    for (jobs, declined) in CASES {
        for how in ["a sequential run", "a concurrent run", "a started net"] {
            let asked = match how {
                "a started net" => asked_by_the_runner(jobs, declined, true),
                _ => asked_by_the_library(jobs, declined, how),
            };
            let states: Vec<Vec<(usize, usize)>> = asked
                .iter()
                .map(|round| round.iter().map(|it| (it.done, it.in_flight)).collect())
                .collect();
            // Each declined once more, and then each done.
            let mut expected = vec![vec![(0, 0); jobs as usize]; declined as usize - 1];
            expected.push((1..=jobs as usize).map(|done| (done, 0)).collect());
            assert_eq!(states, expected, "{how}, {jobs} tries, {declined} declined");
        }
    }
}

#[test]
fn no_call_run_or_wake_asks_twice_of_one_state_of_the_net() {
    for (jobs, declined) in CASES {
        for (how, asked) in [
            (
                "a catch-up",
                asked_by_the_library(jobs, declined, "a catch-up"),
            ),
            (
                "a sequential run",
                asked_by_the_library(jobs, declined, "a sequential run"),
            ),
            (
                "a concurrent run",
                asked_by_the_library(jobs, declined, "a concurrent run"),
            ),
            ("a wake", asked_by_the_runner(jobs, declined, false)),
            (
                "a started net's wake",
                asked_by_the_runner(jobs, declined, true),
            ),
        ] {
            let case = format!("{how}, {jobs} tries, {declined} declined");
            for round in &asked {
                assert!(!round.is_empty(), "{case}");
                for (at, state) in round.iter().enumerate() {
                    assert!(!round[..at].contains(state), "{case}: {round:#?}");
                }
            }
            let last = asked.last().and_then(|round| round.last()).unwrap();
            assert_eq!(last.done, jobs as usize, "{case}: as it ended");
        }
    }
}
