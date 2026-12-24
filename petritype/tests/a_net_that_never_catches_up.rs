//! "A net that never catches up", one of the two tests the rules of a
//! net's clock ask of both libraries, in their words.
//!
//! Given `Ping`, timed every 10 seconds, and `Tick`, timed every 60 seconds
//! from 7 seconds past, so the two are never due together; functions that
//! return at once; a clock starting at 09:00:00. When, 100 times, the test
//! moves time on by 25 seconds and steps, then each numbered outcome below
//! holds. And when the test then moves time on 10 seconds at a time for 10
//! steps, every `Ping` is on time from the first: the net is back on the
//! ideal clock, and nothing is made up.
//!
//! The clock runs at rate 1 over a `ManualTime` the test moves by hand, so
//! that it moves without a sleep; each `step` is one look.

use std::time::{Duration, SystemTime};

use petritype::{Clock, Firing, ManualTime, Net, NetBuilder, Timing, TransitionId};

/// 2027-01-15T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The first instant strictly after `after` on the grid of `every` from
/// `anchor`.
fn next_on_grid(after: SystemTime, every: Duration, anchor: SystemTime) -> SystemTime {
    let since = after.duration_since(anchor).unwrap().as_millis();
    let every = every.as_millis();
    anchor + Duration::from_millis(u64::try_from((since / every + 1) * every).unwrap())
}

struct Clocked {
    net: Net,
    hand: ManualTime,
    ping: TransitionId,
    tick: TransitionId,
}

fn net() -> Clocked {
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let ping = b
        .transition("Ping", (), (), || ())
        .inline()
        .timing(Timing::every(secs(10)))
        .id();
    let tick = b
        .transition("Tick", (), (), || ())
        .inline()
        .timing(Timing::every(secs(60)).anchor(nine() + secs(7)))
        .id();
    Clocked {
        net: b.build().unwrap(),
        hand,
        ping,
        tick,
    }
}

fn late(firing: &Firing) -> Duration {
    let (launched, due) = (firing.launched_at().unwrap(), firing.due_at().unwrap());
    launched.duration_since(due).unwrap()
}

/// What the net holds: nothing in flight or reserved, and one due instant
/// for each transition, after the clock's reading, so nothing waits to be
/// made up.
fn holds_one_due_each(c: &Clocked) {
    assert!(c.net.firings_in_flight().is_empty());
    assert!(c.net.firings_reserved().is_empty());
    let now = c.net.now();
    for transition in [c.ping, c.tick] {
        let due = c
            .net
            .transition_status(transition)
            .unwrap()
            .due
            .expect("one due instant each");
        assert!(due > now, "nothing due waits: {due:?} at {now:?}");
    }
    assert!(c.net.next_due().is_some_and(|due| due > now));
}

#[test]
fn a_net_that_never_catches_up() {
    let mut c = net();
    let mut pings: Vec<Firing> = Vec::new();
    let mut last_ping_launch = nine();
    for step in 0..100 {
        c.hand.move_on(secs(25));
        let now = c.net.now();
        let tick_due = c.net.transition_status(c.tick).unwrap().due.unwrap();
        let firings = c.net.step().unwrap();
        // 1. each step launches Ping once.
        let ping: Vec<&Firing> = firings
            .iter()
            .filter(|firing| firing.transition() == c.ping)
            .collect();
        assert_eq!(ping.len(), 1, "step {step}: {firings:?}");
        let ping = ping[0].clone();
        // 2. late, by less than 25 seconds.
        assert!(late(&ping) > Duration::ZERO, "step {step}");
        assert!(late(&ping) < secs(25), "step {step}");
        // 3. a due time on the 10-second grid, the first after its previous
        // launch.
        let due = ping.due_at().unwrap();
        assert_eq!(
            due.duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_millis()
                % 10_000,
            0
        );
        assert_eq!(
            due,
            next_on_grid(last_ping_launch, secs(10), SystemTime::UNIX_EPOCH)
        );
        assert_eq!(ping.launched_at(), Some(now));
        last_ping_launch = now;
        // 4. both late: the earlier due launches first, and Tick is never
        // passed over.
        let dues: Vec<SystemTime> = firings.iter().map(|f| f.due_at().unwrap()).collect();
        assert!(dues.is_sorted(), "step {step}: launched in due order");
        let ticked = firings.iter().any(|firing| firing.transition() == c.tick);
        assert_eq!(ticked, tick_due <= now, "step {step}: Tick when due");
        if step == 0 {
            assert_eq!(
                firings.iter().map(Firing::transition).collect::<Vec<_>>(),
                [c.tick, c.ping],
                "Tick, due at 09:00:07, before Ping, due at 09:00:10"
            );
            // 5. what the net holds after the first step.
            holds_one_due_each(&c);
        }
        pings.push(ping);
    }
    // 1. 100 firings, where the ideal clock would have had 250.
    assert_eq!(pings.len(), 100);
    let (_, info) = c.net.transitions().find(|(id, _)| *id == c.ping).unwrap();
    assert_eq!(info.counts.landed, 100);
    // 2. no later at the end than at the start.
    let first = pings[..10].iter().map(late).max().unwrap();
    let last = pings[90..].iter().map(late).max().unwrap();
    assert!(last <= first, "{last:?} at the end, {first:?} at the start");
    // 5. no more at the end than after the first step.
    holds_one_due_each(&c);

    // Back on the ideal clock: every Ping on time from the first, and
    // nothing made up.
    for step in 0..10 {
        c.hand.move_on(secs(10));
        let firings = c.net.step().unwrap();
        let ping: Vec<&Firing> = firings
            .iter()
            .filter(|firing| firing.transition() == c.ping)
            .collect();
        assert_eq!(ping.len(), 1, "after, step {step}");
        assert_eq!(late(ping[0]), Duration::ZERO, "after, step {step}");
    }
    holds_one_due_each(&c);
}
