//! The instant that a run is given to run until is rounded up to a whole
//! millisecond, once, as the run begins, and everything after goes by the
//! rounded instant (`rules/time.md` 5): whether it is past, how far the clock is
//! moved, what is due by then, whether the run was held past it, and why the
//! run ended (`rules/firing.md` 36).
//!
//! The clock starts at eight, and most runs go until half a millisecond past
//! it, which is one millisecond past. No test waits by time: the clock stands
//! still, or its source of real time is moved by hand. That a run which sleeps
//! wakes at the rounded instant is a unit test of `drivers.rs`, which can hear
//! that the run waits.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSummary};
use petritype::{
    Clock, EndReason, HeldBackBy, HorizonForRunsInside, Lent, ManualTime, Net, NetBuilder,
    NotFiredHere, ReadArc, Stepping, TakeArc, Timing, TransitionBuilder,
};

use EndReason::{AtRest, HorizonReached, InstantReached, LaunchLimitReached, Waiting};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];
const MS: Duration = Duration::from_millis(1);
const HALF: Duration = Duration::from_micros(500);

/// 2027-01-15T08:00:00Z.
fn eight() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn until(instant: SystemTime) -> Limits {
    Limits {
        until: Some(instant),
        ..Limits::default()
    }
}

/// A run until half a millisecond past eight.
fn run(net: &mut Net, mode: Mode) -> RunSummary {
    drivers::run(net, mode, until(eight() + HALF)).expect("it runs")
}

/// `name`, due once, `due` after eight, which does `act`.
fn timer<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    due: Duration,
    act: impl Fn() + Send + Sync + 'static,
) -> TransitionBuilder<'b> {
    let left = b.place::<u32>(format!("{name} left"));
    b.seed(left, [1]);
    let arc = (TakeArc::new(left).named("x"),);
    let mut timed = b.transition(name, arc, (), move |_: Lent<u32>| act());
    timed.timing(Timing::after(due));
    timed
}

/// `Ring`, inline, due at one millisecond past eight.
fn ring(b: &mut NetBuilder) {
    timer(b, "Ring", MS, || {}).inline();
}

fn net_on(clock: Clock, declare: impl FnOnce(&mut NetBuilder)) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(clock);
    declare(&mut b);
    b.build().expect("a net")
}

/// On a clock that stands still at eight.
fn still(declare: impl FnOnce(&mut NetBuilder)) -> Net {
    net_on(Clock::simulated(eight()), declare)
}

/// On a clock that stands still at eight, or on one that moves and has come to
/// one millisecond past.
fn on(moving: bool, declare: impl FnOnce(&mut NetBuilder)) -> Net {
    if !moving {
        return still(declare);
    }
    let hand = ManualTime::new(eight());
    let net = net_on(Clock::real().source(hand.clone()), declare);
    hand.move_on(MS);
    net
}

fn inner(declare: impl FnOnce(&mut NetBuilder)) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    declare(&mut b);
    b.build().expect("a net")
}

/// How many times `name` may still fire.
fn left(net: &Net, name: &str) -> usize {
    let place = net.place_named(&format!("{name} left")).expect("a place");
    net.tokens(place).count()
}

/// `act` on the net that the one token of `Cars` carries.
fn in_car<R>(net: &mut Net, act: impl FnOnce(&mut Net) -> R) -> R {
    let cars = net.place_named("Cars").expect("a place");
    let (car, _) = net.tokens(cars).next().expect("a car");
    net.nested_scope(cars, car, |nets| act(nets[0].1))
        .expect("a car nothing holds")
}

#[test]
fn the_run_goes_to_the_millisecond_after_its_instant_and_says_it_was_reached() {
    for mode in MODES {
        let mut net = still(|_| {});
        let summary = run(&mut net, mode);
        assert_eq!(net.now(), eight() + MS, "{mode:?}");
        assert_eq!(summary.reasons, [InstantReached, AtRest]);
        assert!(summary.waits_for.is_empty());
    }
}

#[test]
fn a_second_run_until_the_same_instant_is_not_past() {
    for mode in MODES {
        for moving in [false, true] {
            let mut net = on(moving, |_| {});
            for _ in 0..2 {
                let summary = run(&mut net, mode);
                assert_eq!(summary.reasons, [InstantReached, AtRest], "{mode:?}");
                assert_eq!(net.now(), eight() + MS);
            }
        }
    }
}

/// The refusal names the rounded instant, and its field holds the instant that
/// was given.
#[test]
fn an_instant_whose_millisecond_is_before_the_reading_is_past() {
    for mode in MODES {
        for clock in [
            Clock::simulated(eight() + 2 * MS),
            Clock::real().source(ManualTime::new(eight() + 2 * MS)),
        ] {
            let mut net = net_on(clock, |_| {});
            let refused = drivers::run(&mut net, mode, until(eight() + HALF));
            let refused = refused.expect_err("it is past");
            assert_eq!(
                refused.to_string(),
                "the run was refused: it was asked to run until 2027-01-15T08:00:00.001Z, and the \
                 clock reads 2027-01-15T08:00:00.002Z already"
            );
            let DriverError::BeforeNow { until, now, .. } = refused else {
                panic!("{refused:?}");
            };
            assert_eq!((until, now), (eight() + HALF, eight() + 2 * MS));
        }
    }
}

/// So too of an instant rounded up past the last one a clock keeps.
#[test]
fn an_instant_whose_millisecond_is_after_the_last_is_refused() {
    let last = SystemTime::UNIX_EPOCH + Duration::from_millis(253_402_300_799_999);
    for mode in MODES {
        let mut net = still(|_| {});
        let refused = drivers::run(&mut net, mode, until(last + HALF));
        let refused = refused.expect_err("no clock reads it");
        assert_eq!(
            refused.to_string(),
            "the run was refused: it was asked to run until 10000-01-01T00:00:00.000Z, and a \
             clock reads 9999-12-31T23:59:59.999Z at the latest"
        );
        let DriverError::PastLastInstant { until, .. } = refused else {
            panic!("{refused:?}");
        };
        assert_eq!((until, net.now()), (last + HALF, eight()));
    }
}

#[test]
fn a_timer_due_at_the_rounded_instant_is_launched() {
    for mode in MODES {
        for moving in [false, true] {
            let mut net = on(moving, |b| {
                ring(b);
                timer(b, "Later", 2 * MS, || {}).inline();
            });
            let summary = run(&mut net, mode);
            assert_eq!((left(&net, "Ring"), left(&net, "Later")), (0, 1));
            assert_eq!(summary.counts.launched, 1, "{mode:?}, moving {moving}");
            assert_eq!(summary.reasons, [InstantReached]);
            assert!(summary.waits_for.is_empty());
        }
    }
}

/// `Ring` is due in the net of a passive place, where no run fires it.
#[test]
fn a_timer_due_at_the_rounded_instant_that_cannot_launch_is_named() {
    for mode in MODES {
        for moving in [false, true] {
            let mut net = on(moving, |b| {
                let lot = b.place_nested::<Net>("Lot");
                b.stepping(lot, Stepping::Passive);
                b.seed(lot, [inner(ring)]);
            });
            let summary = run(&mut net, mode);
            assert_eq!(net.now(), eight() + MS);
            assert_eq!(summary.counts.launched, 0, "{mode:?}, moving {moving}");
            assert_eq!(summary.reasons, [InstantReached, Waiting]);
            let [named] = &summary.waits_for[..] else {
                panic!("{summary:?}");
            };
            assert_eq!(named.name.as_deref(), Some("Ring"));
            assert_eq!(named.at, Some(eight() + MS));
            assert!(matches!(
                named.held_back_by[..],
                [HeldBackBy::NotFiredHere {
                    why: NotFiredHere::Passive,
                    ..
                }]
            ));
        }
    }
}

/// `Inspect`, reserved, reads the tool that `Grind` would take.
#[test]
fn a_timer_due_at_the_rounded_instant_that_waits_for_a_token_is_named() {
    for mode in MODES {
        for moving in [false, true] {
            let mut inspect = None;
            let mut net = on(moving, |b| {
                let tools = b.place::<u32>("Tools");
                let looks = b.place::<u32>("Looks");
                b.seed(tools, [1]);
                b.seed(looks, [1]);
                let arcs = (
                    ReadArc::new(tools).named("tool"),
                    TakeArc::new(looks).named("look"),
                );
                let reads = b
                    .transition("Inspect", arcs, (), |_: &u32, _: Lent<u32>| {})
                    .waits_for_launch()
                    .id();
                inspect = Some(reads);
                let tool = (TakeArc::new(tools).named("tool"),);
                b.transition("Grind", tool, (), |_: Lent<u32>| {})
                    .timing(Timing::after(MS))
                    .inline();
            });
            net.fire(inspect).expect("it fires").expect("reserved");
            let summary = run(&mut net, mode);
            let grind = &summary.waits_for[0];
            assert_eq!(grind.name.as_deref(), Some("Grind"), "{summary:?}");
            assert_eq!(grind.at, Some(eight() + MS));
            assert!(
                matches!(grind.held_back_by[..], [HeldBackBy::Token { .. }]),
                "{summary:?}"
            );
            assert_eq!(summary.reasons, [InstantReached, Waiting], "{mode:?}");
        }
    }
}

#[test]
fn a_try_due_at_the_rounded_instant_is_launched() {
    for mode in MODES {
        for moving in [false, true] {
            let hand = ManualTime::new(eight());
            let clock = match moving {
                true => Clock::real().source(hand.clone()),
                false => Clock::simulated(eight()),
            };
            let calls = AtomicU32::new(0);
            let mut net = net_on(clock, |b| {
                let orders = b.place::<u32>("Orders");
                b.seed(orders, [1]);
                let order = (TakeArc::new(orders).named("x"),);
                b.transition("Charge", order, (), move |_: Lent<u32>| {
                    match calls.fetch_add(1, Ordering::Relaxed) {
                        0 => Err(std::io::Error::other("declined")),
                        _ => Ok(()),
                    }
                })
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(MS));
            });
            if moving {
                let charge = net.transition_named("Charge").expect("a transition");
                net.fire(charge).expect("it fires").expect("named");
                hand.move_on(MS);
            }
            let summary = run(&mut net, mode);
            assert_eq!(summary.counts.landed, 1, "{mode:?}, moving {moving}");
            assert_eq!(summary.reasons, [InstantReached, AtRest]);
        }
    }
}

/// `Mix` returns as the clock, which moves, reads the millisecond, so the run
/// has its last round, which launches `Ring`.
#[test]
fn a_function_that_returns_at_the_rounded_instant_has_not_held_the_run_past_it() {
    for mode in MODES {
        for inline in [true, false] {
            let hand = ManualTime::new(eight());
            let mut net = net_on(Clock::real().source(hand.clone()), |b| {
                let mut mix = timer(b, "Mix", Duration::ZERO, move || hand.move_on(MS));
                if inline {
                    mix.inline();
                }
                ring(b);
            });
            let summary = run(&mut net, mode);
            assert_eq!(net.now(), eight() + MS);
            assert_eq!(left(&net, "Ring"), 0, "{mode:?}, inline {inline}");
            assert_eq!(summary.reasons, [InstantReached, AtRest]);
        }
    }
}

/// The clock was advanced by 0.7 ms and reads eight: the run's instant, 0.5 ms
/// past, is not behind it, but the millisecond after.
#[test]
fn a_clock_that_stands_between_two_milliseconds_goes_on_to_the_rounded_instant() {
    for mode in MODES {
        let mut net = still(ring);
        net.advance_by(Duration::from_micros(700))
            .expect("it moves");
        assert_eq!(net.now(), eight());
        let summary = run(&mut net, mode);
        assert_eq!((net.now(), left(&net, "Ring")), (eight() + MS, 0));
        assert_eq!(summary.reasons, [InstantReached, AtRest], "{mode:?}");
    }
}

/// The horizon at the rounded instant, and one taken down to the millisecond
/// before.
#[test]
fn a_run_of_a_net_inside_goes_to_the_earlier_of_the_rounded_instant_and_the_horizon() {
    let cases: [(_, _, _, &[EndReason]); 2] = [
        (MS, MS, 1, &[InstantReached, HorizonReached, AtRest]),
        (HALF, Duration::ZERO, 0, &[HorizonReached]),
    ];
    for mode in MODES {
        for (horizon, reading, launched, reasons) in cases {
            let mut net = still(|b| {
                b.horizon_for_runs_inside(HorizonForRunsInside::UpTo(eight() + horizon));
                let cars = b.place_nested::<Net>("Cars");
                b.seed(cars, [inner(ring)]);
            });
            let summary = in_car(&mut net, |car| run(car, mode));
            assert_eq!(net.now(), eight() + reading, "{mode:?}");
            assert_eq!(summary.counts.launched, launched);
            assert_eq!(summary.reasons, reasons);
        }
    }
}

/// `Ring` spends the limit as the clock reads the millisecond.
#[test]
fn a_run_at_its_limit_on_launches_says_that_the_rounded_instant_was_reached() {
    for mode in MODES {
        for moving in [false, true] {
            let mut net = on(moving, ring);
            let limits = Limits {
                stop_after_n_firings: Some(1),
                ..until(eight() + HALF)
            };
            let summary = drivers::run(&mut net, mode, limits).expect("it runs");
            assert_eq!(left(&net, "Ring"), 0);
            assert_eq!(
                summary.reasons,
                [InstantReached, LaunchLimitReached],
                "{mode:?}, moving {moving}"
            );
        }
    }
}
