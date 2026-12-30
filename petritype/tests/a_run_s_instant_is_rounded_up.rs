//! The instant that a run is given to run until is rounded up to a whole
//! millisecond, once, as the run begins (`rules/time.md` 5): a due instant is
//! rounded so too, and the clock's reading is rounded down.
//!
//! No test waits by time: a clock that moves reads a source of real time that
//! the test moves by hand. That a run which sleeps wakes at the instant rounded
//! up is a unit test of `drivers.rs`, which can hear that the run waits.

use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSummary};
use petritype::{
    Clock, EndReason, HeldBackBy, Lent, ManualTime, Net, NetBuilder, ReadArc, TakeArc, Timing,
};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];
const HALF: Duration = Duration::from_micros(500);

/// 2027-01-15T09:00:00Z and `millis` milliseconds more.
fn at(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(1_800_003_600_000 + millis)
}

fn until(instant: SystemTime) -> Limits {
    Limits {
        until: Some(instant),
        ..Limits::default()
    }
}

fn run(net: &mut Net, mode: Mode, instant: SystemTime) -> RunSummary {
    drivers::run(net, mode, until(instant)).expect("it runs")
}

/// `name`, inline, due `millis` milliseconds after the start, once.
fn timed(b: &mut NetBuilder, name: &str, millis: u64) {
    let bells = b.place::<u32>(format!("Bells of {name}"));
    b.seed(bells, [1]);
    b.transition(
        name,
        (TakeArc::new(bells).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .timing(Timing::after(Duration::from_millis(millis)))
    .inline();
}

/// A net on `clock` in which `First` is due one millisecond on and `Second`
/// two, and which holds a net like it.
fn rings(clock: Clock) -> Net {
    let mut inner = NetBuilder::new();
    inner.exposed();
    timed(&mut inner, "First", 1);
    timed(&mut inner, "Second", 2);
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(clock);
    let cars = b.place_nested::<Net>("Cars");
    b.seed(cars, [inner.build().expect("a car")]);
    b.build().expect("a yard")
}

fn still() -> Clock {
    Clock::simulated(at(0))
}

/// `act` on the net inside.
fn in_car<R>(net: &mut Net, act: impl FnOnce(&mut Net) -> R) -> R {
    let cars = net.place_named("Cars").expect("a place");
    let (car, _) = net.tokens(cars).next().expect("a car");
    net.nested_scope(cars, car, |nets| act(nets[0].1))
        .expect("a car nothing holds")
}

/// A clock that stands still is left at the next whole millisecond, by a run of
/// the outermost net and by one of a net inside, and what is due then is done.
#[test]
fn a_run_until_half_a_millisecond_on_leaves_a_clock_that_stands_still_at_the_next_whole_one() {
    for mode in MODES {
        for inside in [false, true] {
            let mut net = rings(still());
            let instant = at(0) + HALF;
            let summary = match inside {
                true => in_car(&mut net, |car| run(car, mode, instant)),
                false => run(&mut net, mode, instant),
            };
            assert_eq!(net.now(), at(1), "{mode:?}, inside {inside}");
            assert_eq!(
                summary.counts.launched, 1,
                "what is due at .001 is launched"
            );
            assert_eq!(summary.reasons, [EndReason::InstantReached]);
            assert_eq!(net.next_due(), Some(at(2)));
        }
    }
}

/// A run until the same instant again is a run until the clock's reading: it is
/// not refused as past, and moves nothing.
#[test]
fn a_second_run_until_the_same_instant_is_a_run_until_the_reading() {
    for mode in MODES {
        let mut net = rings(still());
        run(&mut net, mode, at(0) + HALF);
        let summary = run(&mut net, mode, at(0) + HALF);
        assert_eq!((summary.counts.launched, net.now()), (0, at(1)), "{mode:?}");
        assert_eq!(summary.reasons, [EndReason::InstantReached]);
    }
}

/// On a clock that moves, which reads the next whole millisecond by then, a run
/// until the instant that has passed since launches what is due at the reading.
#[test]
fn on_a_clock_that_moves_a_run_until_half_a_millisecond_ago_is_a_run_until_the_reading() {
    for mode in MODES {
        let hand = ManualTime::new(at(0));
        let mut net = rings(Clock::real().source(hand.clone()));
        hand.move_on(Duration::from_millis(1));
        let summary = run(&mut net, mode, at(0) + HALF);
        assert_eq!((summary.counts.launched, net.now()), (1, at(1)), "{mode:?}");
        assert_eq!(summary.reasons, [EndReason::InstantReached]);
        let summary = run(&mut net, mode, at(0) + HALF);
        assert_eq!(summary.counts.launched, 0, "{mode:?}");
    }
}

/// A timer due at that millisecond which cannot launch is named, on either
/// clock: `Inspect`, reserved, reads the tool that `Grind` would take.
#[test]
fn a_timer_due_at_that_millisecond_that_cannot_launch_is_named() {
    for mode in MODES {
        for moves in [false, true] {
            let hand = ManualTime::new(at(0));
            let mut b = NetBuilder::new();
            b.clock(match moves {
                true => Clock::real().source(hand.clone()),
                false => still(),
            });
            let tools = b.place::<u32>("Tools");
            let looks = b.place::<u32>("Looks");
            b.seed(tools, [1]);
            b.seed(looks, [1]);
            let arcs = (
                ReadArc::new(tools).named("tool"),
                TakeArc::new(looks).named("look"),
            );
            let inspect = b
                .transition("Inspect", arcs, (), |_: &u32, _: Lent<u32>| {})
                .waits_for_launch()
                .id();
            let tool = (TakeArc::new(tools).named("tool"),);
            b.transition("Grind", tool, (), |_: Lent<u32>| {})
                .timing(Timing::after(Duration::from_millis(1)))
                .inline();
            let mut net = b.build().expect("a shop");
            net.fire(inspect).expect("it fires").expect("reserved");
            if moves {
                hand.move_on(Duration::from_millis(1));
            }
            let summary = run(&mut net, mode, at(0) + HALF);
            assert_eq!(net.now(), at(1));
            let grind = &summary.waits_for[0];
            assert_eq!(grind.name.as_deref(), Some("Grind"), "{summary:?}");
            assert_eq!(grind.at, Some(at(1)));
            assert!(
                matches!(grind.held_back_by[..], [HeldBackBy::Token { .. }]),
                "{summary:?}"
            );
            let reasons = [EndReason::InstantReached, EndReason::Waiting];
            assert_eq!(summary.reasons, reasons, "{mode:?}, moves {moves}");
        }
    }
}

/// An instant more than a millisecond before the reading is refused still, and
/// so is one that is rounded up past the last instant a clock keeps. The error
/// gives the instant that the run would have gone by.
#[test]
fn the_instant_is_refused_by_what_it_is_rounded_up_to() {
    let last = SystemTime::UNIX_EPOCH + Duration::from_millis(253_402_300_799_999);
    for mode in MODES {
        let mut net = rings(Clock::simulated(at(5)));
        let refused = drivers::run(&mut net, mode, until(at(3) + HALF));
        assert!(
            matches!(refused, Err(DriverError::BeforeNow { until, now, .. })
                if (until, now) == (at(4), at(5))),
            "{refused:?}"
        );
        let refused = drivers::run(&mut net, mode, until(last + HALF));
        assert!(
            matches!(refused, Err(DriverError::PastLastInstant { until, .. })
                if until == last + HALF * 2),
            "{refused:?}"
        );
        assert_eq!(net.now(), at(5));
    }
}
