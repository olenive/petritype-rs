//! An instant the library hands out is accepted when given back, whatever
//! its year: the instant a net's clock reads, and one at which something is
//! due (`rules/time.md` 3, 5). A clock keeps every whole millisecond up to
//! 9999-12-31T23:59:59.999Z, so the instant it is moved to is that
//! millisecond, not one beside it. The same instants as the Python
//! library's test of it.

use std::time::Duration;

use petritype::{
    Clock, Lent, ManualTime, Net, NetBuilder, SystemTime, TakeArc, Timing, TransitionBuilder,
};

/// 9999-12-31T23:59:59.999Z, the last instant a clock keeps, in
/// milliseconds since 1970.
const LAST: u64 = 253_402_300_799_999;

const fn hours(hours: u64) -> Duration {
    Duration::from_secs(hours * 3600)
}

fn at(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(millis)
}

/// Milliseconds spread over every year a clock keeps, none a round number,
/// and the last.
fn instants() -> impl Iterator<Item = SystemTime> {
    (663..LAST).step_by(1_234_567_890_123).chain([LAST]).map(at)
}

/// `T`, inline, taking the one token of `S` as `options` says, on `clock`.
fn net(clock: Clock, fails: bool, options: impl FnOnce(&mut TransitionBuilder<'_>)) -> Net {
    let mut b = NetBuilder::new();
    b.clock(clock);
    let s = b.place::<u32>("S");
    b.seed(s, [1]);
    let arc = TakeArc::new(s).named("x");
    let mut t = b.transition("T", (arc,), (), move |_: Lent<u32>| {
        assert!(!fails, "the press is jammed");
    });
    options(t.inline());
    b.build().expect("the net builds")
}

#[test]
fn a_clock_started_or_moved_at_any_instant_reads_that_instant() {
    let mut moved = net(Clock::simulated(at(0)), false, |_| ());
    for each in instants() {
        assert_eq!(moved.advance_to(each).expect("later"), each);
        assert_eq!(moved.now(), each);
        assert_eq!(moved.advance_to(moved.now()).expect("where it is"), each);
        let started = net(Clock::simulated(each), false, |_| ());
        assert_eq!(started.now(), each);
        // One that moves with real time, which stands still here.
        let still = ManualTime::new(at(0));
        let moves = Clock::simulated(each).rate(1.0).source(still);
        let mut moves = net(moves, false, |_| ());
        assert_eq!(moves.now(), each);
        assert_eq!(moves.advance_to(each).expect("where it is"), each);
    }
}

#[test]
fn a_timed_transition_due_at_any_instant_is_reached_by_it() {
    for each in instants().filter(|each| *each > at(0) + hours(1)) {
        let mut net = net(Clock::simulated(each - hours(1)), false, |t| {
            t.timing(Timing::after(hours(1)));
        });
        let due = net.next_due().expect("T is timed");
        assert_eq!(due, each);
        assert_eq!(net.advance_to(due).expect("nothing is due before"), each);
        assert!(net.fire(None).expect("not refused").is_some(), "T is due");
    }
}

/// The instant a wait between tries ends: from a millisecond, doubled 47
/// times, which passes the year 6400.
#[test]
fn each_next_try_of_a_wait_that_doubles_is_reached_by_the_instant_handed_out() {
    let nine = at(1_765_530_000_000);
    let mut net = net(Clock::simulated(nine), true, |t| {
        t.tries(60)
            .wait_between_tries(Timing::doubling(Duration::from_millis(1)));
    });
    let firing = net.fire(None).expect("not refused").expect("T is firable");
    let mut due = nine;
    for tried in 0..47 {
        due += Duration::from_millis(1 << tried);
        assert!(firing.is_between_tries(), "after {tried}");
        assert_eq!(net.next_due(), Some(due));
        assert_eq!(net.advance_to(due).expect("nothing is due before"), due);
        net.catch_up().expect("nothing is refused");
    }
    assert!(due > at(140_000_000_000_000), "past the year 6400");
}

#[test]
fn a_deadline_at_any_instant_is_reached_by_it() {
    // Its next try, an hour after it, is one the clock keeps too.
    let kept = at(0) + hours(1)..at(LAST) - hours(1);
    for each in instants().filter(|each| kept.contains(each)) {
        let mut net = net(Clock::simulated(each - hours(1)), true, |t| {
            t.tries(2)
                .wait_between_tries(Timing::after(hours(2)))
                .net_time_deadline(Timing::after(hours(1)));
        });
        let firing = net.fire(None).expect("not refused").expect("T is firable");
        assert!(firing.is_between_tries());
        assert_eq!(net.next_due(), Some(each));
        assert_eq!(net.advance_to(each).expect("nothing is due before"), each);
        net.catch_up().expect("nothing is refused");
        assert!(firing.outcome().is_some(), "past its deadline");
    }
}
