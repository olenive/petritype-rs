//! A firing lands once, whichever call lands it. Every call that can launch
//! lands what has come back anywhere in its tree (`firing.md` 2), so a
//! firing a run keeps in flight in a net inside may be landed by a call of
//! the program's `each_round` on the net around it: the run then accounts
//! for it as landed, places nothing again and tells no second `Landed`.
//!
//! A function a test needs held waits at a [`Gate`]; a return is heard
//! through `wake_on_return`. Nothing sleeps or polls.

use std::num::NonZeroUsize;

use petritype::drivers::{self, Mode, RunSignal};
use petritype::{Event, Launch, Lent, Net, NetBuilder, TakeArc};

use crate::support;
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
