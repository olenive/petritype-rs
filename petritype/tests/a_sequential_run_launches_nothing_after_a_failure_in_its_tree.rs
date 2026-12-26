//! A failure in its tree that ends a run is the last thing before its end:
//! the run launches nothing more, a due try included (`rules/firing.md` 4),
//! also where the run waits for a firing of its own as it learns of the
//! failure. A key that fails as a net its token carries changes ends a run
//! as a failed firing does (`rules/nets-and-tokens.md` 12), and is followed
//! by nothing either, in the turn of the protocol runner's started net too.
//! No test sleeps or polls: the clock reads a source moved by hand, and
//! functions wait at gates.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    Clock, Event, KeyRefused, Launch, Lent, ManualTime, Net, NetBuilder, PlaceRef, Stepping,
    TakeArc, Timing, TransitionBuilder,
};

use crate::support;
use support::gate::{Gate, Returns, patiently};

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

/// A passive bay in `Bays`, in which `Mix` waits at `gate`; its key counts
/// what `Mix` takes, and fails once that is used up.
fn bay(b: &mut NetBuilder, gate: &Gate) -> PlaceRef<Net> {
    let mut inner = NetBuilder::new();
    inner.exposed();
    let held = gate.clone();
    doing(&mut inner, "Mix", move |_| {
        held.pass();
        true
    });
    let bays = b.place_nested::<Net>("Bays");
    b.stepping(bays, Stepping::Passive);
    b.key(bays, "jobs", |bay: &Net| {
        let jobs = bay.place_named("In Mix").expect("declared");
        let left = bay.count(jobs) + bay.in_flight().len();
        assert!(left > 0, "the key broke");
        1_i64
    });
    b.seed(bays, [inner.build().unwrap()]);
    bays
}

/// `Mix` launched by the program in the bay of `bays`.
fn mix(net: &mut Net, bays: PlaceRef<Net>) {
    let (token, _) = net.tokens(bays.id()).next().unwrap();
    net.nested_scope(bays.id(), token, |nets| fire(nets[0].1, "Mix"))
        .unwrap();
}

/// `Mix` has returned as the turn of a started net begins: its landing fails
/// the bay's key, and the turn neither tries `Charge` again, due, nor fires
/// `Free`. The key is what the turn meets.
#[test]
fn a_key_that_fails_as_a_started_net_s_turn_lands_is_followed_by_no_launch() {
    for due in [false, true] {
        let (hand, gate) = (ManualTime::new(SystemTime::UNIX_EPOCH), Gate::new());
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::real().source(hand.clone()));
        let bays = bay(&mut b, &gate);
        if due {
            doing(&mut b, "Charge", |call| call > 1)
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(secs(5)));
        }
        doing(&mut b, "Free", |_| true).inline();
        let mut net = b.build().unwrap();
        if due {
            fire(&mut net, "Charge");
        }
        mix(&mut net, bays);
        let returns = Returns::of(&mut net);
        gate.arrivals(1);
        gate.open();
        returns.take(1);
        hand.move_on(secs(5));
        let turn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            net.fire_turn_with(Launch::default(), |_, _| {})
        }));
        let refused = turn.expect_err("the key goes on");
        let refused = refused.downcast::<KeyRefused>().expect("a key's failure");
        assert_eq!(refused.key, "jobs", "due {due}");
        let free = net.place_named("In Free").unwrap();
        assert_eq!(net.count(free), 1, "due {due}: nothing chosen after it");
        let between = net.in_flight_summary().between_tries;
        assert_eq!(between, usize::from(due), "due {due}: nothing tried");
    }
}

/// `Mix` lands as a sequential run waits for `Own`, its own, and fails the
/// bay's key; told of the landing, an observer moves the time on, so that
/// `Charge`'s next try is due, and lets `Own` go. The run lands `Own` and
/// ends with the key's failure, `Charge` still between tries.
#[test]
fn a_key_that_fails_as_a_sequential_run_waits_for_its_own_firing_launches_no_due_try() {
    let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
    let (own, gate) = (Gate::new(), Gate::new());
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    let bays = bay(&mut b, &gate);
    doing(&mut b, "Charge", |call| call > 1)
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(secs(5)));
    let (held, lets_go) = (own.clone(), gate.clone());
    doing(&mut b, "Own", move |_| {
        lets_go.open();
        held.pass();
        true
    });
    let mut net = b.build().unwrap();
    let ticks = hand.clone();
    net.wake_on_return(move || ticks.move_on(Duration::from_millis(1)));
    fire(&mut net, "Charge");
    mix(&mut net, bays);
    gate.arrivals(1);
    let told = tried(&mut net);
    net.observe(move |event, _, _| {
        if matches!(event, Event::Landed { .. }) {
            hand.move_on(secs(5));
            own.open();
        }
    });
    let ended = patiently("the run", &mut net, |net| {
        drivers::run(net, Mode::Sequential, Limits::default())
    });
    let error = ended.expect_err("the key ends the run");
    assert!(error.to_string().contains("the key broke"), "{error}");
    assert!(told.lock().unwrap().is_empty(), "nothing more launched");
    assert_eq!(net.in_flight_summary().between_tries, 1);
}
