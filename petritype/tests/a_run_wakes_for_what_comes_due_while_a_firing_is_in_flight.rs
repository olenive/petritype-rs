//! A run on a clock that moves wakes for what comes due while a firing is
//! in flight, and does not sleep until that firing ends (`rules/time.md`
//! 21): a due try, a timed transition, the deadline of a firing between
//! tries, and a recheck. No test sleeps or polls: the clock reads a source
//! moved by hand, by a guard the run's round asks once it has looked at what
//! is due, and the firing in flight waits at a gate that only what comes due
//! opens. A concurrent round looks for tries due once more after its choice,
//! so that no guard comes between that look and its wait: a unit test of the
//! drivers holds that one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    Clock, Event, ExternalState, FailureKind, Guard, Lent, ManualTime, Net, NetBuilder, Stepping,
    TakeArc, Timing,
};

use crate::support;
use support::gate::{Gate, patiently};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// What comes due 5 seconds on, and lets `Mix` go.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Due {
    /// `Charge`'s second try.
    Try,
    /// `Ring`, a timed transition.
    Timed,
    /// The net-time deadline of `Charge`, between its tries: it fails, which
    /// ends the run.
    Deadline,
    /// `Post`, whose guard reads outside the net and is asked again then.
    Recheck,
}

/// `Mix`, in flight, waiting at `gate`.
fn mix(b: &mut NetBuilder, gate: &Gate) {
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    let held = gate.clone();
    b.transition(
        "Mix",
        (TakeArc::new(jobs).named("job"),),
        (),
        move |_: Lent<u32>| held.pass(),
    )
    .real_time_limit(secs(600));
}

/// The net, `Mix` in it or in its subnet `Shed`, what comes due, and `Look`,
/// whose guard moves the time on by 5 seconds the first time it is asked and
/// always says no.
fn yard(due: Due, inside: bool, gate: &Gate, hand: &ManualTime) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    if inside {
        let mut shed = NetBuilder::new();
        shed.exposed();
        mix(&mut shed, gate);
        let shed = b.subnet_place("Shed", shed.build().unwrap());
        // A firing in flight in there holds no turn of this net's back.
        b.stepping(shed, Stepping::TakeTurns);
    } else {
        mix(&mut b, gate);
    }
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let (opens, tried) = (gate.clone(), AtomicBool::new(false));
    let first_declines = due == Due::Try || due == Due::Deadline;
    let act = move |_: Lent<u32>| {
        if first_declines && !tried.swap(true, Ordering::SeqCst) {
            return Err(std::io::Error::other("declined"));
        }
        opens.open();
        Ok(())
    };
    let order = (TakeArc::new(orders).named("order"),);
    match due {
        Due::Try => {
            b.transition("Charge", order, (), act)
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(secs(5)));
        }
        Due::Deadline => {
            b.transition("Charge", order, (), act)
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(secs(60)))
                .net_time_deadline(Timing::after(secs(5)));
        }
        Due::Timed => {
            b.transition("Ring", order, (), act)
                .inline()
                .timing(Timing::after(secs(5)));
        }
        Due::Recheck => {
            let (source, start) = (hand.clone(), hand.time_of_day());
            b.transition("Post", order, (), act)
                .inline()
                .guard(Guard::function("open", ("order",), move |_: &u32| {
                    source.time_of_day() >= start + secs(5)
                }))
                .reads_external_state(ExternalState::new().recheck_every(secs(5)));
        }
    }
    let skies = b.place::<u32>("Skies");
    b.seed(skies, [1]);
    let (moves, moved) = (hand.clone(), AtomicBool::new(false));
    b.transition(
        "Look",
        (TakeArc::new(skies).named("sky"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .guard(Guard::function("clear", ("sky",), move |_: &u32| {
        if !moved.swap(true, Ordering::SeqCst) {
            moves.move_on(secs(5));
        }
        false
    }))
    .reads_external_state(ExternalState::new());
    b.build().unwrap()
}

/// A run of each mode with `Mix` in flight wakes for `due`.
fn wakes_for(due: Due) {
    let cases = [
        (Mode::Concurrent, false),
        (Mode::Concurrent, true),
        // A firing of a net inside does not hold a sequential run's choice.
        (Mode::Sequential, true),
    ];
    for (mode, inside) in cases {
        let case = format!("{due:?}, {mode:?}, Mix inside {inside}");
        let gate = Gate::new();
        let hand = ManualTime::new(SystemTime::UNIX_EPOCH + secs(1_797_066_000));
        let mut net = yard(due, inside, &gate, &hand);
        if let Some(charge) = net.transition_named("Charge") {
            let firing = net.fire(charge).unwrap().expect("named");
            assert!(firing.is_between_tries(), "{case}");
        }
        let mix = |net: &mut Net| {
            let mix = net.transition_named("Mix").unwrap();
            net.fire(mix).unwrap().expect("named")
        };
        let mixing = if inside {
            let shed = net.place_named("Shed").unwrap();
            net.subnet_scope(shed, mix).unwrap()
        } else {
            mix(&mut net)
        };
        gate.arrivals(1);
        // A run that ends with a failure lands `Mix` first.
        let lets_go = gate.clone();
        net.observe(move |event, _, _| {
            if matches!(event, Event::Failed { .. }) {
                lets_go.open();
            }
        });

        let ran = patiently(&format!("{case}: the run"), &mut net, move |net| {
            drivers::run(net, mode, Limits::default())
        });
        if due == Due::Deadline {
            assert!(
                matches!(&ran, Err(DriverError::FiringFailed { error, .. })
                    if error.kind == FailureKind::DeadlinePassed),
                "{case}: {ran:?}"
            );
        } else {
            let summary = ran.unwrap_or_else(|error| panic!("{case}: {error}"));
            assert!(summary.quiesced, "{case}: {summary:?}");
            assert_eq!(summary.counts.landed, 2, "{case}");
        }
        assert!(
            mixing.outcome().is_some_and(petritype::Outcome::landed),
            "{case}: {:?}",
            mixing.outcome()
        );
    }
}

#[test]
fn a_run_with_a_firing_in_flight_wakes_for_a_due_try() {
    wakes_for(Due::Try);
}

#[test]
fn a_run_with_a_firing_in_flight_wakes_for_a_timed_transition_due() {
    wakes_for(Due::Timed);
}

#[test]
fn a_run_with_a_firing_in_flight_wakes_for_the_deadline_of_a_firing_between_tries() {
    wakes_for(Due::Deadline);
}

#[test]
fn a_run_with_a_firing_in_flight_wakes_for_a_recheck() {
    wakes_for(Due::Recheck);
}
