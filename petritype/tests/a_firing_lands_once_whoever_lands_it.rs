//! A firing lands once, whichever call lands it. Every call that can launch
//! lands what has come back anywhere in its tree (`firing.md` 2), so a
//! firing a run keeps in flight in a net inside may be landed by a call of
//! the program's `each_round` on the net around it: the run then accounts
//! for it as landed, places nothing again and tells no second `Landed`. So a
//! firing out of time fails once, whichever call finds it so.
//!
//! A function a test needs held waits at a [`Gate`]; a return is heard
//! through `wake_on_return`. Nothing sleeps or polls.

use std::num::NonZeroUsize;
use std::time::Duration;

use petritype::drivers::{self, DriverError, Mode, RunSignal};
use petritype::{
    Clock, Event, FailureKind, Launch, Lent, Loan, ManualTime, Net, NetBuilder, SystemTime, TakeArc,
};

use crate::support;
use support::executors::{Pool, Signal};
use support::gate::{Deadline, Gate, Returns};

/// The call of `each_round` that lands the firing inside.
#[derive(Debug, Clone, Copy)]
enum Lander {
    CatchUp,
    Wait,
    Fire,
}

/// With one thread, `Work`, in the net at `Desk`, is in flight as the run
/// starts, and the run takes it over; it returns before the first round,
/// and `each_round`, called once before it, lands it by a call on the net
/// around: a catch-up, a wait or a fire of `Other`. The run's rounds then
/// land it no more: its output is placed once, its `Landed` told once, and
/// the run counts it once, beside `Other`, which the run or the fire
/// launches.
#[test]
fn a_firing_a_run_keeps_inside_lands_once_when_a_call_around_lands_it() {
    for mode in [
        Mode::Sequential,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::MIN,
        },
    ] {
        for lander in [Lander::CatchUp, Lander::Wait, Lander::Fire] {
            let gate = Gate::new();
            let mut inner = NetBuilder::new();
            let todo = inner.place::<u32>("Todo");
            let done = inner.place::<u32>("Done");
            inner.seed(todo, [1]);
            let held = gate.clone();
            let work = inner
                .transition(
                    "Work",
                    (TakeArc::new(todo).named("from"),),
                    (done.named("to").passing_on("from"),),
                    move |n: Lent<u32>| {
                        held.pass();
                        (n.pass_on(),)
                    },
                )
                .id();
            let mut b = NetBuilder::new();
            let desk = b.place_nested::<Net>("Desk");
            let other_in = b.place::<u32>("OtherIn");
            let out = b.place::<u32>("Out");
            b.seed(desk, [inner.build().unwrap()]);
            b.seed(other_in, [2]);
            let other = b
                .transition(
                    "Other",
                    (TakeArc::new(other_in).named("from"),),
                    (out.named("to").passing_on("from"),),
                    |n: Lent<u32>| (n.pass_on(),),
                )
                .id();
            let mut net = b.build().unwrap();
            net.record_events(true);
            let (token, _) = net.tokens(desk.id()).next().unwrap();
            let working = net
                .nested_scope(desk.id(), token, |nets| {
                    nets[0].1.fire_with(
                        work,
                        Launch {
                            threads: NonZeroUsize::new(1),
                            wait: false,
                        },
                    )
                })
                .unwrap()
                .unwrap()
                .expect("named");
            let returns = Returns::of(&mut net);
            let signal = RunSignal::new();
            let _deadline = Deadline::on(&signal);
            let stop = signal.clone();
            let mut calls = 0;
            let mut landed_by_call = false;
            let summary = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
                calls += 1;
                if calls == 1 {
                    gate.open();
                    returns.next();
                    match lander {
                        Lander::CatchUp => {
                            net.catch_up().unwrap();
                        }
                        Lander::Wait => {
                            net.wait(&[]).unwrap();
                        }
                        Lander::Fire => {
                            net.fire(other).unwrap().expect("named");
                        }
                    }
                    landed_by_call = working.outcome().is_some();
                }
                if calls == 3 {
                    stop.stop();
                }
            })
            .unwrap();
            assert!(landed_by_call, "{mode:?} {lander:?}: the call landed Work");
            let landings = net
                .drain_events()
                .filter(|event| {
                    matches!(event, Event::Nested { event, .. }
                        if matches!(**event, Event::Landed { .. }))
                })
                .count();
            assert_eq!(landings, 1, "{mode:?} {lander:?}: Work told landed once");
            let placed = net
                .nested(desk.id(), token)
                .unwrap()
                .first()
                .map(|(_, inner)| inner.count(done.id()));
            assert_eq!(placed, Some(1), "{mode:?} {lander:?}: placed once");
            assert_eq!(
                net.count(out.id()),
                1,
                "{mode:?} {lander:?}: Other fired once"
            );
            assert_eq!(
                summary.counts.landed, 2,
                "{mode:?} {lander:?}: Work and Other, each once: {summary:?}"
            );
        }
    }
}

/// How a firing of the run's, out of time, comes to be failed by another
/// call than the run's.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Finder {
    CatchUp,
    Cancel,
}

/// An async function is past its real-time limit as `each_round` looks: the
/// call it makes there fails the firing by the limit, and the run, which
/// kept it in flight, fails it no second time, told and counted once, its
/// token back once.
#[test]
fn a_firing_out_of_time_fails_once_whichever_call_finds_it() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for finder in [Finder::CatchUp, Finder::Cancel] {
            let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
            let signal = Signal::new();
            let mut b = NetBuilder::new();
            b.clock(Clock::real().source(hand.clone()));
            let inbox = b.place::<u32>("Inbox");
            b.seed(inbox, [1]);
            let gives = signal.clone();
            let work = b
                .transition_async(
                    "Work",
                    (TakeArc::new(inbox).named("n"),),
                    (),
                    move |_: Loan<u32>| {
                        let gives = gives.clone();
                        async move { gives.wait().await }
                    },
                )
                .real_time_limit(Duration::from_secs(5))
                .id();
            let mut net = b.build().unwrap();
            let pool = Pool::new(1);
            net.set_spawner(pool.spawner()).unwrap();
            let firing = net.fire(work).unwrap().expect("named");
            signal.arrivals(1);
            pool.steps_end();
            net.record_events(true);

            let stop = RunSignal::new();
            let _deadline = Deadline::on(&stop);
            let ended = drivers::run_indefinitely(&mut net, mode, None, &stop, |net| {
                if firing.outcome().is_some() {
                    return;
                }
                hand.move_on(Duration::from_secs(6));
                let ended = match finder {
                    Finder::CatchUp => net.catch_up().unwrap(),
                    Finder::Cancel => net.cancel_in_flight(),
                };
                assert_eq!(ended, std::slice::from_ref(&firing));
            });
            let case = format!("{mode:?}, {finder:?}");
            let Err(DriverError::FiringFailed { error, summary }) = ended else {
                panic!("{case}: {ended:?}");
            };
            assert_eq!(error.kind, FailureKind::TimedOut, "{case}");
            assert_eq!(summary.counts.failed, 1, "{case}");
            assert_eq!(net.counts().failed, 1, "{case}");
            assert_eq!(net.count(inbox.id()), 1, "{case}: its token is back once");
            let told = net
                .drain_events()
                .filter(|event| matches!(event, Event::Failed { .. }))
                .count();
            assert_eq!(told, 1, "{case}");
        }
    }
}
