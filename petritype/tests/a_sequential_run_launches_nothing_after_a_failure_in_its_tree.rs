//! A failure in its tree that ends a run is the last thing before its end:
//! the run launches nothing more, a due try included (`rules/firing.md` 4),
//! also where the run waits for a firing of its own as it learns of the
//! failure. No test sleeps or polls: the clock reads a source moved by hand,
//! and functions wait at gates.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    Clock, Event, Lent, ManualTime, Net, NetBuilder, Stepping, TakeArc, Timing, TransitionBuilder,
};

mod support;
use support::gate::{Gate, patiently};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// `name`, which takes the one token of its own place, `act` its function,
/// handed the number of its call and saying whether it succeeds.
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
                Err(std::io::Error::other("it broke"))
            }
        },
    );
    built.real_time_limit(secs(600));
    built
}

/// The names of the transitions whose tries launch in `net` or inside.
fn tried(net: &mut Net) -> Arc<Mutex<Vec<String>>> {
    let told = Arc::new(Mutex::new(Vec::new()));
    let tells = Arc::clone(&told);
    net.observe(move |event, _, net| {
        if let Event::TryLaunched { transition, .. } = event {
            let (_, info) = net.transitions().find(|(id, _)| id == transition).unwrap();
            tells.lock().unwrap().push(info.name.to_owned());
        }
    });
    told
}

fn fire(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).unwrap().expect("named");
}

/// The run waits for `Own`, its own, as `Bad`, launched by the program in
/// the passive subnet `Shed`, fails: told of that, an observer moves the
/// time on, so that `Charge`'s next try is due, and lets `Own` go. The run
/// lands `Own` and ends with `Bad`'s failure, `Charge` still between tries;
/// where the failure switches `Bad` off it ends no run, and the run goes on
/// and tries `Charge` again.
#[test]
fn a_failure_met_as_a_sequential_run_waits_for_its_own_firing_launches_no_due_try() {
    for switches_off in [false, true] {
        let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
        let (own, bad) = (Gate::new(), Gate::new());
        let mut shed = NetBuilder::new();
        shed.exposed();
        let held = bad.clone();
        doing(&mut shed, "Bad", move |_| {
            held.pass();
            false
        })
        .switched_off_when_failed(switches_off);
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::real().source(hand.clone()));
        let shed = b.subnet_place("Shed", shed.build().unwrap());
        b.stepping(shed, Stepping::Passive);
        doing(&mut b, "Charge", |call| call > 1)
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(secs(5)));
        // `Bad` fails once the run waits for this one.
        let (held, lets_go) = (own.clone(), bad.clone());
        doing(&mut b, "Own", move |_| {
            lets_go.open();
            held.pass();
            true
        });
        let mut net = b.build().unwrap();
        // The time goes on a little as `Bad`'s function returns, which has
        // the run's wait look.
        let ticks = hand.clone();
        net.wake_on_return(move || ticks.move_on(Duration::from_millis(1)));
        fire(&mut net, "Charge");
        net.subnet_scope(shed.id(), |shed| fire(shed, "Bad"))
            .unwrap();
        bad.arrivals(1);
        let told = tried(&mut net);
        net.observe(move |event, _, _| {
            if matches!(event, Event::Failed { .. }) {
                hand.move_on(secs(5));
                own.open();
            }
        });

        let ended = patiently("the run", &mut net, |net| {
            drivers::run(net, Mode::Sequential, Limits::default())
        });
        if switches_off {
            assert!(ended.unwrap().quiesced);
            assert_eq!(*told.lock().unwrap(), ["Charge"]);
        } else {
            let Err(DriverError::FiringFailed { error, summary }) = ended else {
                panic!("{ended:?}")
            };
            assert!(error.to_string().contains("\"Bad\""), "{error}");
            assert!(told.lock().unwrap().is_empty(), "nothing more launched");
            assert_eq!(summary.counts.landed, 1, "Own landed");
            assert_eq!(net.in_flight_summary().between_tries, 1);
        }
    }
}

/// Two tries come due together as the run waits for `Own`, or as its turn
/// looks for tries due: the first is `First`'s last, and fails; `Second`'s
/// does not launch.
#[test]
fn a_try_that_fails_for_good_in_a_run_is_followed_by_no_other() {
    for waiting in [false, true] {
        let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
        let own = Gate::new();
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::real().source(hand.clone()));
        for name in ["First", "Second"] {
            doing(&mut b, name, |_| false)
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(secs(5)));
        }
        if waiting {
            let (held, moves) = (own.clone(), hand.clone());
            doing(&mut b, "Own", move |_| {
                moves.move_on(secs(5));
                held.pass();
                true
            });
        }
        let mut net = b.build().unwrap();
        for name in ["First", "Second"] {
            fire(&mut net, name);
        }
        if !waiting {
            hand.move_on(secs(5));
        }
        let told = tried(&mut net);
        net.observe(move |event, _, _| {
            if matches!(event, Event::Failed { .. }) {
                own.open();
            }
        });
        let ended = patiently("the run", &mut net, |net| {
            drivers::run(net, Mode::Sequential, Limits::default())
        });
        let Err(DriverError::FiringFailed { error, .. }) = ended else {
            panic!("{ended:?}")
        };
        assert!(error.to_string().contains("\"First\""), "{error}");
        assert_eq!(*told.lock().unwrap(), ["First"], "waiting {waiting}");
    }
}
