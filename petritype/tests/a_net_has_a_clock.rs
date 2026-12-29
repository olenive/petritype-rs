//! Every tree of nets has a clock: real, following the time of day of its
//! source of real time, or simulated, from a start, at a rate, moved
//! forward by `advance`. A net inside another goes by the outermost net's
//! clock; a copy has a clock of its own, a copy of the one it had. None of
//! it sleeps: real time is a `ManualTime` the tests move by hand.

use std::time::{Duration, SystemTime};

use petritype::{
    BuildError, Clock, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, NetError, PathStep,
    RealTime, TakeArc, Timing,
};

/// An instant a clock starts at: 2027-01-15T08:00:00Z.
fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// An empty net going by `clock`.
fn on(clock: Clock) -> Net {
    let mut b = NetBuilder::new();
    b.clock(clock);
    b.build().expect("an empty net builds")
}

// ----- A. the source of real time -------------------------------------------

/// The machine's source is the default: a net given no clock reads the
/// real clock, whose reading lies between two readings of the machine's
/// time of day taken around it, down to the millisecond.
#[test]
fn a_net_given_no_clock_reads_the_machine_s_time_of_day() {
    let net = NetBuilder::new().build().unwrap();
    assert_eq!(net.clock_rate(), None, "the real clock");
    let before = SystemTime::now();
    let now = net.now();
    let after = SystemTime::now();
    let millis = |time: SystemTime| {
        time.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    };
    assert!(millis(before) <= millis(now) && millis(now) <= millis(after));
    assert_eq!(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
            % 1_000_000,
        0
    );
}

/// A manual source stands where it was made and moves only by hand, both
/// its readings by the length given.
#[test]
fn a_manual_time_moves_only_by_hand() {
    let hand = ManualTime::new(start());
    assert_eq!(
        (hand.time_of_day(), hand.elapsed()),
        (start(), Duration::ZERO)
    );
    assert_eq!(hand.time_of_day(), start(), "it never moves by itself");
    hand.move_on(Duration::from_millis(2_500));
    assert_eq!(hand.time_of_day(), start() + Duration::from_millis(2_500));
    assert_eq!(hand.elapsed(), Duration::from_millis(2_500));
    let source = RealTime::from(hand.clone());
    hand.move_on(secs(1));
    assert_eq!(
        source.elapsed(),
        Duration::from_millis(3_500),
        "a clone is the same source"
    );
}

/// A source is a value handed in: two nets given two sources go each by
/// its own, and moving one moves nothing of the other.
#[test]
fn a_source_is_a_value_each_net_is_handed() {
    let (one, other) = (ManualTime::new(start()), ManualTime::new(start()));
    let first = on(Clock::real().source(one.clone()));
    let second = on(Clock::real().source(other));
    one.move_on(secs(60));
    assert_eq!(first.now(), start() + secs(60));
    assert_eq!(second.now(), start());
}

// ----- B. the clock -----------------------------------------------------------

/// The real clock follows its source's time of day.
#[test]
fn the_real_clock_follows_the_time_of_day_of_its_source() {
    let hand = ManualTime::new(start());
    let net = on(Clock::real().source(hand.clone()));
    assert_eq!(net.now(), start());
    hand.move_on(secs(90));
    assert_eq!(net.now(), start() + secs(90));
    assert_eq!(net.real_time().time_of_day(), start() + secs(90));
}

/// A simulated clock at rate 0 stands still however real time moves; at 1
/// it runs at the speed of real time; at 60, an hour a minute.
#[test]
fn a_simulated_clock_runs_at_its_rate() {
    let hand = ManualTime::new(start());
    let still = on(Clock::simulated(start()).source(hand.clone()));
    let even = on(Clock::simulated(start()).rate(1.0).source(hand.clone()));
    let fast = on(Clock::simulated(start()).rate(60.0).source(hand.clone()));
    assert_eq!(still.clock_rate(), Some(0.0), "0 unless given");
    hand.move_on(secs(60));
    assert_eq!(still.now(), start());
    assert_eq!(even.now(), start() + secs(60));
    assert_eq!(fast.now(), start() + secs(3_600));
}

/// A rate is a finite number, 0 or more, and only a simulated clock has
/// one: anything else is refused as the net is built.
#[test]
fn a_rate_a_clock_cannot_run_at_is_refused_at_build() {
    for rate in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(start()).rate(rate));
        assert_eq!(
            b.build().err(),
            Some(BuildError::InvalidClockRate {
                also: Box::default()
            }),
            "{rate}"
        );
    }
    let mut b = NetBuilder::new();
    b.clock(Clock::real().rate(1.0));
    assert_eq!(
        b.build().err(),
        Some(BuildError::InvalidClockRate {
            also: Box::default()
        }),
        "the real clock"
    );
    let net = on(Clock::simulated(start()).rate(-0.0));
    assert!(
        net.clock_rate()
            .is_some_and(|rate| rate == 0.0 && rate.is_sign_positive())
    );
}

/// A simulated clock starts at 1970-01-01T00:00:00Z or later, which an
/// instant on the wire can name: an earlier start is refused where the
/// clock is made, as the net is built or given its clock.
#[test]
fn a_simulated_clock_starts_in_1970_or_later() {
    let before = SystemTime::UNIX_EPOCH - Duration::from_millis(1);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(before));
    assert_eq!(
        b.build().err(),
        Some(BuildError::InvalidClockStart {
            start: before,
            also: Box::default()
        })
    );
    let mut net = on(Clock::simulated(SystemTime::UNIX_EPOCH));
    assert_eq!(net.now(), SystemTime::UNIX_EPOCH, "1970 itself");
    assert!(matches!(
        net.set_clock(Clock::simulated(before)),
        Err(NetError::InvalidClockStart { start }) if start == before
    ));
    assert_eq!(net.now(), SystemTime::UNIX_EPOCH, "nothing changed");
}

/// The last instant a net's clock keeps is 9999-12-31T23:59:59.999Z, since
/// an instant on the wire has a year of four digits: a clock does not
/// start after it, and an advance past it is refused with an error of its
/// own, [`NetError::PastLastInstant`], carrying the instant asked for. A
/// clock that moves holds there.
#[test]
fn a_clock_keeps_no_instant_after_9999() {
    let last = SystemTime::UNIX_EPOCH + Duration::from_millis(253_402_300_799_999);
    let past = last + Duration::from_millis(1);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(past));
    let refused = b.build().err();
    assert_eq!(
        refused,
        Some(BuildError::InvalidClockStart {
            start: past,
            also: Box::default()
        })
    );
    assert_eq!(
        refused.unwrap().to_string(),
        "the net's simulated clock starts at 10000-01-01T00:00:00.000Z: a clock reads \
         9999-12-31T23:59:59.999Z at the latest"
    );
    let mut net = on(Clock::simulated(last));
    assert_eq!(net.now(), last, "the last instant itself");
    let refusal = net.set_clock(Clock::simulated(past)).unwrap_err();
    assert!(matches!(refusal, NetError::InvalidClockStart { start } if start == past));
    assert_eq!(
        refusal.to_string(),
        "a simulated clock reads 9999-12-31T23:59:59.999Z at the latest, not \
         10000-01-01T00:00:00.000Z"
    );
    // The words of a start before 1970 are as they were.
    let before = SystemTime::UNIX_EPOCH - Duration::from_millis(1);
    assert_eq!(
        net.set_clock(Clock::simulated(before))
            .unwrap_err()
            .to_string(),
        "a simulated clock starts at 1970-01-01T00:00:00.000Z or later, not \
         1969-12-31T23:59:59.999Z"
    );
    let mut near = on(Clock::simulated(last - secs(10)));
    let refusal = near.advance_to(past).unwrap_err();
    assert!(matches!(refusal, NetError::PastLastInstant { to } if to == past));
    assert_eq!(
        refusal.to_string(),
        "a simulated clock reads 9999-12-31T23:59:59.999Z at the latest, not \
         10000-01-01T00:00:00.000Z"
    );
    assert!(matches!(
        near.advance_by(secs(11)),
        Err(NetError::PastLastInstant { to }) if to == last + secs(1)
    ));
    assert!(matches!(
        near.advance_by(Duration::MAX),
        Err(NetError::PastLastInstant { to }) if to == past
    ));
    assert_eq!(near.now(), last - secs(10), "nothing changed");
    assert_eq!(near.advance_by(secs(10)).unwrap(), last, "to it is allowed");
    assert!(matches!(
        near.advance_by(Duration::from_millis(1)),
        Err(NetError::PastLastInstant { to }) if to == past
    ));
    // A clock that moves holds at the last instant.
    let hand = ManualTime::new(start());
    let mut moving = on(Clock::simulated(last - secs(1))
        .rate(1.0)
        .source(hand.clone()));
    hand.move_on(secs(5));
    assert_eq!(moving.now(), last, "it holds there");
    assert_eq!(moving.advance_by(Duration::ZERO).unwrap(), last);
}

/// What the builder is handed is a setting: two nets built from one have
/// two clocks.
#[test]
fn two_nets_built_from_one_setting_have_two_clocks() {
    let setting = Clock::simulated(start());
    let mut one = on(setting.clone());
    let other = on(setting);
    one.advance_by(secs(10)).unwrap();
    assert_eq!((one.now(), other.now()), (start() + secs(10), start()));
}

/// Every reading is a whole millisecond, the exact one taken down.
#[test]
fn a_reading_is_a_whole_millisecond() {
    let fraction = Duration::from_micros(1_999);
    let hand = ManualTime::new(start() + fraction);
    assert_eq!(
        on(Clock::real().source(hand.clone())).now(),
        start() + Duration::from_millis(1)
    );
    let mut net = on(Clock::simulated(start() + fraction));
    assert_eq!(net.now(), start() + Duration::from_millis(1));
    assert_eq!(
        net.advance_by(Duration::from_micros(500)).unwrap(),
        start() + Duration::from_millis(2),
        "a fraction of a second; the reading stays whole"
    );
    let mut fast = on(Clock::simulated(start()).rate(0.75).source(hand.clone()));
    hand.move_on(Duration::from_millis(3));
    assert_eq!(
        fast.now(),
        start() + Duration::from_millis(2),
        "2.25 ms taken down"
    );
    fast.set_clock_rate(0.0).unwrap();
    assert_eq!(fast.now(), start() + Duration::from_millis(2));
}

/// A simulated clock's reading is its start, plus what it was advanced,
/// plus its rate times the real time passed at that rate.
#[test]
fn a_simulated_reading_adds_up_its_moves() {
    let hand = ManualTime::new(start());
    let mut net = on(Clock::simulated(start()).rate(2.0).source(hand.clone()));
    hand.move_on(secs(10));
    assert_eq!(net.now(), start() + secs(20));
    assert_eq!(net.advance_by(secs(5)).unwrap(), start() + secs(25));
    net.set_clock_rate(0.5).unwrap();
    assert_eq!(net.now(), start() + secs(25), "the same just after");
    hand.move_on(secs(10));
    assert_eq!(net.now(), start() + secs(30));
    assert_eq!(
        net.advance_to(start() + secs(40)).unwrap(),
        start() + secs(40)
    );
    hand.move_on(secs(2));
    assert_eq!(net.now(), start() + secs(41));
}

/// The reading is the exact sum of what the clock ran at each rate, taken
/// down once: no change of the rate takes it down on its way, and no error
/// of a rate no binary fraction holds leaves it a millisecond low or high
/// (`rules/time.md` 2, 5). A rate is the fraction of a small denominator it
/// is the nearest number to, a third for `1.0 / 3.0`, or else the decimal it
/// is written as. The rows are those of the Python library.
#[test]
fn a_reading_after_changes_of_a_fractional_rate_is_the_exact_sum_taken_down_once() {
    for (runs, reads) in [
        (&[(0.2, 1), (0.4, 1), (0.4, 1)][..], 1),
        (&[(0.2, 7), (0.9, 6), (0.9, 8)][..], 14),
        (&[(0.3, 10)][..], 3),
        (&[(1.0, 1001)][..], 1001),
        (&[(1.0 / 3.0, 3)][..], 1),
        (&[(1.0 / 60.0, 60)][..], 1),
        (&[(0.999, 1)][..], 0),
        (&[(0.333_333_333_333, 3)][..], 0),
        // Thirds and sevenths, whose parts of a nanosecond add up.
        (&[(1.0 / 3.0, 1), (1.0 / 7.0, 1), (11.0 / 21.0, 1)][..], 1),
        (
            &[(1.0 / 3.0, 1), (1.0 / 7.0, 1), (0.523_809_523_8, 1)][..],
            0,
        ),
    ] {
        let hand = ManualTime::new(start());
        let mut net = on(Clock::simulated(start()).source(hand.clone()));
        for &(rate, millis) in runs {
            net.set_clock_rate(rate).unwrap();
            hand.move_on(Duration::from_millis(millis));
        }
        let read = start() + Duration::from_millis(reads);
        assert_eq!(net.now(), read, "{runs:?}");
    }
}

/// What an advance leaves of a millisecond and what a rate gave of a
/// nanosecond are both kept, whichever comes first.
#[test]
fn a_part_of_a_nanosecond_is_kept_through_an_advance() {
    let hand = ManualTime::new(start());
    let mut net = on(Clock::simulated(start())
        .rate(1.0 / 3.0)
        .source(hand.clone()));
    let (nano, milli) = (Duration::from_nanos(1), Duration::from_millis(1));
    let third = [
        (milli - 3 * nano, start()),
        (nano, start()),
        (nano, start() + milli),
    ];
    for (length, reads) in third {
        hand.move_on(nano);
        assert_eq!(net.advance_by(length).unwrap(), reads);
    }
}

/// An advance to where the clock reads already, or to what it has passed,
/// takes nothing from it, the part of a millisecond it does not tell
/// included.
#[test]
fn an_advance_to_what_the_clock_has_passed_keeps_the_part_of_a_millisecond() {
    let half = Duration::from_micros(500);
    let mut still = on(Clock::simulated(start()));
    assert_eq!(still.advance_by(half).unwrap(), start());
    assert_eq!(still.advance_to(start()).unwrap(), start());
    assert_eq!(still.advance_by(half).unwrap(), start() + 2 * half);

    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()).rate(1.0).source(hand.clone()));
    let sky = b.place::<u32>("Sky");
    b.seed(sky, [1]);
    b.transition(
        "Look",
        (TakeArc::new(sky).named("sky"),),
        (),
        |_: Lent<u32>| (),
    )
    .timing(Timing::after(2 * half));
    let mut net = b.build().expect("it builds");
    hand.move_on(3 * half);
    assert_eq!(net.advance().unwrap(), start() + 2 * half, "due already");
    hand.move_on(half);
    assert_eq!(net.now(), start() + 4 * half);
}

/// The real time until something is due is never short, and no more than a
/// nanosecond over: after it the clock reads the instant, and a nanosecond
/// before it does not.
#[test]
fn the_real_time_until_an_instant_is_what_the_clock_takes_to_read_it() {
    let (milli, year) = (Duration::from_millis(1), secs(31_536_000));
    for rate in [
        1.0 / 3.0,
        0.333_333_333_333,
        0.1,
        0.999,
        1.0,
        7.3,
        60.0,
        1e-6,
    ] {
        for until in [milli, 7 * milli, secs(43_200), 20 * year] {
            let hand = ManualTime::new(start());
            let mut b = NetBuilder::new();
            b.clock(Clock::simulated(start()).rate(rate).source(hand.clone()));
            let sky = b.place::<u32>("Sky");
            b.seed(sky, [1]);
            b.transition(
                "Look",
                (TakeArc::new(sky).named("sky"),),
                (),
                |_: Lent<u32>| (),
            )
            .timing(Timing::after(until));
            let net = b.build().expect("it builds");
            assert_eq!(net.enabled().len(), 1, "asked");
            let left = net.recheck_in().expect("the clock moves");
            let nano = Duration::from_nanos(1);
            hand.move_on(left - nano);
            let due = start() + until;
            assert!(
                net.now() < due,
                "rate {rate}, {until:?}: a nanosecond before"
            );
            hand.move_on(nano);
            assert_eq!(net.now(), due, "rate {rate}, {until:?}");
        }
    }
}

/// A rate at either end of what a number holds runs the clock: the least
/// moves it by nothing a millisecond shows, and the most to the last
/// instant a clock keeps.
#[test]
fn a_clock_runs_at_the_least_and_the_greatest_rate_there_is() {
    let last = SystemTime::UNIX_EPOCH + Duration::from_millis(253_402_300_799_999);
    for (rate, read) in [
        (5e-324, start()),
        (f64::MIN_POSITIVE, start()),
        (f64::MAX, last),
    ] {
        let hand = ManualTime::new(start());
        let net = on(Clock::simulated(start()).rate(rate).source(hand.clone()));
        hand.move_on(secs(1_000_000));
        assert_eq!(net.now(), read, "{rate:e}");
    }
}

/// `advance` moves a simulated clock forward and hands back the new
/// reading; to the reading itself it changes nothing; before it, it is a
/// bad argument; with nothing due, the next time anything is due is no
/// time at all.
#[test]
fn advance_moves_a_simulated_clock_forward_only() {
    let mut net = on(Clock::simulated(start()));
    assert_eq!(
        net.advance_to(start()).unwrap(),
        start(),
        "to the reading itself"
    );
    assert_eq!(net.advance_by(Duration::ZERO).unwrap(), start());
    assert!(matches!(
        net.advance_to(start() - Duration::from_millis(1)),
        Err(NetError::BeforeNow { to, now }) if now == start() && to < now
    ));
    assert!(matches!(net.advance(), Err(NetError::NothingDue)));
    assert_eq!(net.now(), start(), "nothing changed");
}

/// The real clock is moved by nobody: `advance` and `set_clock_rate` are
/// refused.
#[test]
fn the_real_clock_is_not_advanced_nor_given_a_rate() {
    let mut net = on(Clock::real().source(ManualTime::new(start())));
    assert!(matches!(net.advance(), Err(NetError::ClockNotSimulated)));
    assert!(matches!(
        net.advance_by(secs(1)),
        Err(NetError::ClockNotSimulated)
    ));
    assert!(matches!(
        net.advance_to(start()),
        Err(NetError::ClockNotSimulated)
    ));
    assert!(matches!(
        net.set_clock_rate(1.0),
        Err(NetError::ClockNotSimulated)
    ));
    assert_eq!(net.now(), start());
}

/// `set_clock_rate` keeps the reading and refuses a rate a clock cannot
/// run at.
#[test]
fn set_clock_rate_keeps_the_reading() {
    let hand = ManualTime::new(start());
    let mut net = on(Clock::simulated(start()).source(hand.clone()));
    net.set_clock_rate(60.0).unwrap();
    assert_eq!((net.now(), net.clock_rate()), (start(), Some(60.0)));
    hand.move_on(secs(1));
    assert_eq!(net.now(), start() + secs(60));
    for rate in [-0.5, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            net.set_clock_rate(rate),
            Err(NetError::InvalidClockRate { .. })
        ));
    }
    assert_eq!(net.clock_rate(), Some(60.0), "nothing changed");
}

/// `set_clock_rate` refuses in the order `advance` does: a net inside
/// first, then the real clock, and only then the rate.
#[test]
fn the_refusals_of_a_rate_come_in_order() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let dock = b.subnet_place("Dock", on(Clock::simulated(start()))).id();
    let mut net = b.build().unwrap();
    let inside = net
        .subnet_scope(dock, |dock| dock.set_clock_rate(f64::NAN).err())
        .unwrap();
    assert!(matches!(inside, Some(NetError::NotOutermost { .. })));
    let mut real = on(Clock::real().source(ManualTime::new(start())));
    assert!(matches!(
        real.set_clock_rate(-1.0),
        Err(NetError::ClockNotSimulated)
    ));
    assert!(matches!(
        net.set_clock_rate(-1.0),
        Err(NetError::InvalidClockRate { .. })
    ));
}

/// A net built to go by its own clock goes by the outermost net's once it
/// is inside, in a subnet place or carried by a token, put in after the
/// build included: `now` asked of it tells the tree's reading, and its
/// clock is moved through the outermost net alone.
#[test]
fn a_net_inside_another_goes_by_the_outermost_clock() {
    let elsewhere = start() + secs(86_400);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(elsewhere));
    b.place::<u32>("Seat");
    let dock = b.build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(elsewhere).rate(3.0));
    let carried = b.build().unwrap();

    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    b.exposed();
    let harbour = b.subnet_place("Harbour", dock);
    let ships = b.place_nested::<Net>("Ships");
    let mut net = b.build().unwrap();
    net.put(ships, carried);
    net.advance_by(secs(5)).unwrap();

    let (ship, _) = net.tokens(ships.id()).next().unwrap();
    let dock = net.subnet(harbour.id()).unwrap();
    assert_eq!(dock.now(), start() + secs(5));
    assert_eq!(dock.clock_rate(), Some(0.0), "the tree's rate");
    let inner = &net.nested(ships.id(), ship).unwrap()[0].1;
    assert_eq!(inner.now(), start() + secs(5));

    let refused = net
        .subnet_scope(harbour.id(), |dock| {
            (
                dock.advance_by(secs(1)).err(),
                dock.set_clock_rate(1.0).err(),
            )
        })
        .unwrap();
    assert!(matches!(refused.0, Some(NetError::NotOutermost { .. })));
    assert!(matches!(refused.1, Some(NetError::NotOutermost { .. })));
    let refused = net
        .nested_scope(ships.id(), ship, |nets| {
            nets[0].1.set_clock(Clock::simulated(start())).err()
        })
        .unwrap();
    assert!(matches!(refused, Some(NetError::NotOutermost { .. })));
    assert_eq!(net.now(), start() + secs(5), "nothing moved");
}

/// A net that enters a tree goes by its clock from then on, and what it
/// waited for starts over: an answer it kept until an instant of the clock
/// it had is asked again.
#[test]
fn a_net_that_enters_a_tree_starts_its_waits_over() {
    use petritype::{ExternalState, Guard};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start() - secs(86_400)));
    let lamp = b.place::<u32>("Lamp");
    b.seed(lamp, [1]);
    b.transition(
        "Look",
        (TakeArc::new(lamp).named("lamp"),),
        (),
        |_: Lent<u32>| {},
    )
    .guard(Guard::function("dark", ("lamp",), move |_: &u32| {
        counted.fetch_add(1, Ordering::SeqCst);
        false
    }))
    .reads_external_state(ExternalState::new().recheck_every(secs(10)));
    let mut room = b.build().unwrap();
    assert!(room.step().unwrap().is_empty());
    assert!(
        asked.load(Ordering::SeqCst) > 0,
        "asked, a day before the tree's start"
    );

    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    b.exposed();
    let rooms = b.place_nested::<Net>("Rooms");
    let mut house = b.build().unwrap();
    house.put(rooms, room);
    // The answer the room kept until a day ago is gone, not due: nothing
    // is due until the room is asked again on the house's clock.
    assert!(matches!(house.advance(), Err(NetError::NothingDue)));
    // An unnamed fire is the house's next choice, which asks the room.
    let before = asked.load(Ordering::SeqCst);
    assert!(house.fire(None).unwrap().is_none());
    assert!(
        asked.load(Ordering::SeqCst) > before,
        "asked on the house's clock"
    );
    assert_eq!(house.advance().unwrap(), start() + secs(10));
}

/// A net moved from place to place within one tree goes by the clock it
/// went by already, and what it waits for stays: its recheck, asked before
/// the move, is still what is due after it.
#[test]
fn a_net_moved_within_its_tree_keeps_its_waits() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    b.exposed();
    let here = b.place_nested::<Net>("Here");
    let there = b.place_nested::<Net>("There");
    let moved = b
        .transition(
            "Move",
            (TakeArc::new(here).named("room"),),
            (there.named("there").passing_on("room"),),
            |room: Lent<Net>| (room.pass_on(),),
        )
        .inline()
        .id();
    let mut house = b.build().unwrap();
    house.put(here, room());
    let (token, _) = house.tokens(here.id()).next().unwrap();
    house
        .nested_scope(here.id(), token, |nets| {
            assert!(nets[0].1.fire(None).unwrap().is_none(), "asked, and dark");
        })
        .unwrap();
    house.advance_by(secs(5)).unwrap();
    house.fire(moved).unwrap();
    assert_eq!(house.tokens(there.id()).count(), 1, "moved");
    assert_eq!(
        house.advance().unwrap(),
        start() + secs(10),
        "due as it was before the move, not asked again nor forgotten"
    );
}

/// A tree going by `clock`, and the net it carried in `Dock`, a port,
/// taken out: a net with a port, `Seat`, built with no clock of its own.
fn tree_with_a_traveller(clock: Clock) -> (Net, petritype::PlaceRef<Net>, Net) {
    let mut b = NetBuilder::new();
    let seat = b.place::<u32>("Seat");
    b.port(seat);
    let traveller = b.build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(clock);
    let dock = b.place_nested::<Net>("Dock");
    b.port(dock);
    b.seed(dock, [traveller]);
    let mut outer = b.build().unwrap();
    let traveller = outer.take(dock, 1).pop().expect("the traveller");
    (outer, dock, traveller)
}

/// A net carried by a token taken out of its tree goes by a copy of the
/// clock it had: the same reading, rate and source, which the old tree's
/// clock moves no more; and it may be advanced as any outermost net. As the
/// Python library's
/// `test_a_net_that_leaves_a_tree_goes_by_a_copy_of_the_clock_it_had`.
#[test]
fn a_net_that_leaves_a_tree_goes_by_a_copy_of_the_clock_it_had() {
    let source = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.place::<u32>("Seat");
    let traveller = b.build().unwrap();
    let id = traveller.id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()).rate(1.0).source(source.clone()));
    let dock = b.place_nested::<Net>("Dock");
    b.port(dock);
    b.seed(dock, [traveller]);
    let mut outer = b.build().unwrap();

    source.move_on(secs(10));
    let mut taken = outer.take(dock, 1).pop().expect("the traveller");
    assert_eq!(taken.id(), id);
    assert_eq!(taken.now(), start() + secs(10), "the same reading");
    source.move_on(secs(5));
    assert_eq!(taken.now(), start() + secs(15), "the same rate and source");
    outer.advance_by(secs(3_600)).unwrap();
    assert_eq!(
        taken.now(),
        start() + secs(15),
        "the tree's clock moves it no more"
    );
    taken.advance_by(secs(60)).unwrap();
    assert_eq!(taken.now(), start() + secs(75));
    assert_eq!(outer.now(), start() + secs(3_615));
}

/// A net that left its tree and is moved first leaves the tree its clock,
/// as the Python library's
/// `test_a_net_that_left_and_is_moved_first_leaves_the_tree_its_clock`; a
/// clock given to the tree then is not the net's either. Put into another
/// tree, it enters it as any net does.
#[test]
fn a_net_that_left_and_is_moved_first_leaves_the_tree_its_clock() {
    // Real time from a source that moves only when told: at a rate of 5 on
    // the machine's, the traveller's reading moves between two lines on a
    // busy machine.
    let source = ManualTime::new(start());
    let clock = Clock::simulated(start()).source(source.clone());
    let (mut outer, _, mut taken) = tree_with_a_traveller(clock);
    taken.advance_by(secs(60)).unwrap();
    assert_eq!(outer.now(), start());
    taken.set_clock_rate(5.0).unwrap();
    outer.advance_by(secs(1)).unwrap();
    assert_eq!(taken.now(), start() + secs(60));
    source.move_on(secs(2));
    assert_eq!(taken.now(), start() + secs(70), "at its own rate");
    assert_eq!(outer.now(), start() + secs(1), "the tree's stands still");
    outer
        .set_clock(Clock::simulated(start() + secs(86_400)))
        .unwrap();
    assert_eq!(taken.now(), start() + secs(70));
    taken.advance_by(secs(1)).unwrap();
    assert_eq!(outer.now(), start() + secs(86_400));

    let (mut elsewhere, harbour, _) = tree_with_a_traveller(Clock::simulated(start() - secs(60)));
    let ship = elsewhere.put(harbour, taken);
    let inside = &elsewhere.nested(harbour.id(), ship).unwrap()[0].1;
    assert_eq!(
        inside.now(),
        start() - secs(60),
        "the clock of the tree it entered"
    );
    assert!(matches!(
        elsewhere.nested_scope(harbour.id(), ship, |nets| nets[0].1.advance_by(secs(1))),
        Ok(Err(NetError::NotOutermost { .. }))
    ));
}

/// A net that leaves its tree keeps its waits, as the Python library's
/// does: its copy of the clock reads the instants the tree's read. Every
/// net inside it leaves with it, going by the copy.
#[test]
fn a_net_that_leaves_keeps_its_waits_and_takes_the_nets_inside_along() {
    let mut b = NetBuilder::new();
    let lamp = b.place::<u32>("Lamp");
    let out = b.place::<u32>("Out");
    let bunks = b.place_nested::<Net>("Bunks");
    b.seed(lamp, [1]);
    b.seed(bunks, [NetBuilder::new().build().unwrap()]);
    let wait = b
        .transition(
            "Wait",
            (TakeArc::new(lamp).named("lamp"),),
            (out.named("out").passing_on("lamp"),),
            |lamp: Lent<u32>| (lamp.pass_on(),),
        )
        .timing(petritype::Timing::after(secs(10)))
        .inline()
        .id();
    let traveller = b.build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let dock = b.place_nested::<Net>("Dock");
    b.port(dock);
    b.seed(dock, [traveller]);
    let mut outer = b.build().unwrap();
    outer.advance_by(secs(4)).unwrap();

    let mut taken = outer.take(dock, 1).pop().expect("the traveller");
    let status = taken.transition_status(wait).unwrap();
    assert_eq!(status.enabled_since, Some(start()), "its wait as it was");
    assert_eq!(status.due, Some(start() + secs(10)));
    assert_eq!(
        taken.advance().unwrap(),
        start() + secs(10),
        "due as it was"
    );
    let (bunk, _) = taken.tokens(bunks.id()).next().unwrap();
    let inside = |taken: &Net| taken.nested(bunks.id(), bunk).unwrap()[0].1.now();
    assert_eq!(
        inside(&taken),
        start() + secs(10),
        "the nets inside go by its copy"
    );
    outer.advance_by(secs(100)).unwrap();
    assert_eq!(inside(&taken), start() + secs(10), "and not by the tree's");
}

/// No observer of the tree a net left hears what it does from then on.
#[test]
fn no_observer_of_the_tree_hears_a_net_that_left_it() {
    use std::sync::{Arc, Mutex};

    let (mut outer, dock, traveller) = tree_with_a_traveller(Clock::real());
    outer.put(dock, traveller);
    let heard = Arc::new(Mutex::new(0_usize));
    let counted = Arc::clone(&heard);
    outer.observe(move |_, _, _| *counted.lock().unwrap() += 1);
    let mut taken = outer.take(dock, 1).pop().expect("the traveller");
    assert_eq!(*heard.lock().unwrap(), 1, "the removal of its token");
    let seat = taken.place_named("Seat").expect("its seat");
    taken
        .apply(petritype::Command::Extend {
            place: seat,
            tokens: vec![Box::new(1_u32)],
            net: None,
        })
        .unwrap();
    assert_eq!(taken.count(seat), 1);
    assert_eq!(*heard.lock().unwrap(), 1, "nothing more");
}

/// A room whose one transition, `Look`, reads external state and is asked
/// again every ten seconds, its guard false; built with no clock of its own.
fn room() -> Net {
    let mut b = NetBuilder::new();
    let lamp = b.place::<u32>("Lamp");
    b.seed(lamp, [1]);
    b.transition(
        "Look",
        (TakeArc::new(lamp).named("lamp"),),
        (),
        |_: Lent<u32>| {},
    )
    .guard(Guard::function("dark", ("lamp",), |_: &u32| false))
    .reads_external_state(ExternalState::new().recheck_every(secs(10)));
    b.build().unwrap()
}

/// `set_clock` is refused while a firing anywhere in the tree is reserved
/// or in flight, as an import of a marking is: such a firing keeps
/// instants of the clock it was chosen on. The refusal names the first one
/// in the order the tree is walked, with the way down to it, here through
/// a token; once it is gone the net takes its new clock.
#[test]
fn set_clock_waits_for_every_firing_in_the_tree() {
    let held = |name: &str| {
        let mut b = NetBuilder::new();
        let ready = b.place::<u32>("Ready");
        b.seed(ready, [1]);
        b.transition(
            name,
            (TakeArc::new(ready).named("ready"),),
            (),
            |_: Lent<u32>| {},
        )
        .waits_for_launch();
        b
    };
    let mut b = NetBuilder::new();
    b.exposed();
    let ships = b.place_nested::<Net>("Ships");
    b.stepping(ships, petritype::Stepping::Passive);
    let mut net = b.build().unwrap();
    net.put(ships, held("Sail").build().unwrap());
    let (ship, _) = net.tokens(ships.id()).next().unwrap();
    net.nested_scope(ships.id(), ship, |nets| {
        assert!(nets[0].1.fire(None).unwrap().unwrap().is_reserved());
    })
    .unwrap();
    match net.set_clock(Clock::simulated(start())) {
        Err(NetError::InFlight {
            name,
            path,
            reserved,
            ..
        }) => {
            assert_eq!((name.as_str(), reserved), ("Sail", true));
            assert!(
                matches!(&path[..], [PathStep::Token { place, token, .. }]
                    if *place == ships.id() && *token == ship),
                "{path:?}"
            );
        }
        other => panic!("in flight, not {other:?}"),
    }
    assert_eq!(net.clock_rate(), None, "nothing changed");
    net.nested_scope(ships.id(), ship, |nets| nets[0].1.cancel_in_flight())
        .unwrap();
    net.set_clock(Clock::simulated(start())).unwrap();
    assert_eq!(net.now(), start());

    let mut own = held("Moor").build().unwrap();
    assert!(own.fire(None).unwrap().unwrap().is_reserved());
    assert!(matches!(
        own.set_clock(Clock::simulated(start())),
        Err(NetError::InFlight { path, reserved: true, .. }) if path.is_empty()
    ));
}

/// `set_clock` gives a net made already the clock its setting makes,
/// reading the source the net read unless the setting names one, and
/// every net inside goes by it.
#[test]
fn set_clock_makes_the_clock_again() {
    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    b.subnet_place("Inner", NetBuilder::new().build().unwrap());
    let mut net = b.build().unwrap();
    let later = start() + secs(3_600);
    net.set_clock(Clock::simulated(later).rate(2.0)).unwrap();
    assert_eq!((net.now(), net.clock_rate()), (later, Some(2.0)));
    hand.move_on(secs(1));
    assert_eq!(net.now(), later + secs(2), "the source the net read");
    let inner = net.place_named("Inner").unwrap();
    assert_eq!(net.subnet(inner).unwrap().now(), later + secs(2));
    assert!(matches!(
        net.set_clock(Clock::simulated(later).rate(f64::NAN)),
        Err(NetError::InvalidClockRate { .. })
    ));
    assert!(matches!(
        net.set_clock(Clock::real().rate(1.0)),
        Err(NetError::InvalidClockRate { .. })
    ));
    assert_eq!(net.clock_rate(), Some(2.0), "nothing changed");
}

// ----- B8, B10: a copy, a duplicate, a save ------------------------------------

#[cfg(feature = "serde")]
mod copies {
    use super::*;
    use petritype::Templates;

    /// The templates of a net whose factory gives it `clock`.
    fn templates(clock: Clock) -> Templates {
        let mut templates = Templates::new();
        templates.register("Plain", move |_| {
            let mut b = NetBuilder::new();
            let boxed = b.place::<u32>("Box");
            b.serializable(boxed);
            b.clock(clock.clone());
            b.build()
        });
        templates
    }

    /// A duplicate has a clock of its own that starts as a copy of the one
    /// the net had: the same kind, reading, rate and source.
    #[test]
    fn a_duplicate_has_a_copy_of_the_clock() {
        let hand = ManualTime::new(start());
        let mut net = templates(Clock::real())
            .build("Plain", &Default::default())
            .unwrap();
        net.set_clock(Clock::simulated(start()).rate(2.0).source(hand.clone()))
            .unwrap();
        hand.move_on(secs(5));
        net.advance_by(secs(1)).unwrap();
        let mut copy = net.duplicate().unwrap();
        assert_eq!(
            (copy.now(), copy.clock_rate()),
            (start() + secs(11), Some(2.0))
        );
        hand.move_on(secs(1));
        assert_eq!(copy.now(), start() + secs(13), "the same source");
        copy.advance_by(secs(100)).unwrap();
        assert_eq!(net.now(), start() + secs(13), "a clock of its own");
    }

    /// A save keeps no clock: a net restored from one goes by the clock its
    /// factory gives it, the real clock unless it gives another.
    #[test]
    fn a_restored_net_goes_by_the_clock_its_factory_gives() {
        let mut net = templates(Clock::real())
            .build("Plain", &Default::default())
            .unwrap();
        net.set_clock(Clock::simulated(start())).unwrap();
        net.advance_by(secs(30)).unwrap();
        let saved = serde_json::to_value(&net).unwrap();
        let restored = templates(Clock::real()).restore(saved.clone()).unwrap();
        assert_eq!(restored.clock_rate(), None, "the real clock");
        let restored = templates(Clock::simulated(start())).restore(saved).unwrap();
        assert_eq!(
            (restored.now(), restored.clock_rate()),
            (start(), Some(0.0)),
            "the factory's, from its start"
        );
    }
}
