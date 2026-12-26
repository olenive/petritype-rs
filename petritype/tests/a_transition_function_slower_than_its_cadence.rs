//! "A transition function slower than its cadence", one of the two tests
//! the rules of a net's clock ask of both libraries, in their words.
//!
//! Given `Ping`, timed every 10 seconds, auto-concurrency 1, its function
//! held open by a gate. When, repeatedly, time moves to the due time, the
//! net steps, time moves on 25 seconds, and the gate opens: then each
//! firing launches at its own due time, 30 seconds after the last. Two grid
//! points in three pass while it is in flight and were never due, since the
//! transition was not enabled; nothing is called late and nothing piles up.
//! With auto-concurrency 3 the same net keeps every grid point.
//!
//! The clock runs at rate 1 over a `ManualTime` the test moves by hand, so
//! that it moves without a sleep; each `step` is one look, and the firing
//! whose gate opened is waited for, which lands it. With auto-concurrency 3
//! each step states a thread limit of three, so that three calls can be in
//! flight at once.

use std::num::NonZeroUsize;
use std::time::{Duration, SystemTime};

use petritype::{Clock, Firing, Launch, ManualTime, Net, NetBuilder, Timing, TransitionId};

use crate::support;
use support::gate::{Gate, InTurn};

/// 2027-01-15T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// `Ping`, every 10 seconds, up to `auto_concurrency` firings at once,
/// each transition function held at its own gate, in turn.
fn ping(auto_concurrency: u32, gates: &[Gate]) -> (Net, ManualTime, TransitionId) {
    let hand = ManualTime::new(nine());
    let turn = InTurn::new(gates);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let ping = b
        .transition("Ping", (), (), move || turn.pass())
        .auto_concurrency(auto_concurrency)
        .timing(Timing::every(secs(10)))
        .id();
    (b.build().unwrap(), hand, ping)
}

/// Moves `hand` on until `net`'s clock reads `at`.
fn move_to(net: &Net, hand: &ManualTime, at: SystemTime) {
    hand.move_on(at.duration_since(net.now()).unwrap());
    assert_eq!(net.now(), at);
}

#[test]
fn a_transition_function_slower_than_its_cadence() {
    let gates: Vec<Gate> = (0..6).map(|_| Gate::new()).collect();
    let (mut net, hand, ping) = ping(1, &gates);
    let mut launches = Vec::new();
    for gate in &gates {
        let due = net.next_due().expect("Ping is enabled, and due");
        assert!(due > net.now(), "nothing is called late");
        move_to(&net, &hand, due);
        let firings = net.step().unwrap();
        assert_eq!(firings.len(), 1);
        let firing = firings[0].clone();
        assert_eq!(
            firing.launched_at(),
            Some(due),
            "launched at its own due time"
        );
        assert_eq!(firing.due_at(), Some(due), "on time");
        assert_eq!(
            net.transition_status(ping).unwrap().due,
            None,
            "in flight, it is not enabled"
        );
        assert_eq!(net.next_due(), None, "and nothing is due meanwhile");
        hand.move_on(secs(25));
        gate.open();
        net.wait(std::slice::from_ref(&firing)).unwrap();
        launches.push(due);
    }
    for pair in launches.windows(2) {
        assert_eq!(pair[1].duration_since(pair[0]).unwrap(), secs(30));
    }
    // Nothing piles up: one due instant, the next on the grid.
    assert!(net.firings_in_flight().is_empty());
    assert_eq!(
        net.transition_status(ping).unwrap().due,
        Some(*launches.last().unwrap() + secs(30))
    );
}

#[test]
fn with_auto_concurrency_3_it_keeps_every_grid_point() {
    let gates: Vec<Gate> = (0..9).map(|_| Gate::new()).collect();
    let (mut net, hand, ping) = ping(3, &gates);
    let three = Launch {
        threads: NonZeroUsize::new(3),
        wait: false,
    };
    let mut flying: Vec<(Firing, usize)> = Vec::new();
    let mut launches = Vec::new();
    for at in 0..gates.len() {
        // The next grid point: with three in flight Ping is not enabled,
        // and is due again only once one lands.
        let due = launches.last().map_or_else(
            || net.next_due().expect("Ping is due"),
            |last| *last + secs(10),
        );
        // Each transition function returns 25 seconds after its launch:
        // what returns before the next grid point lands then.
        while let Some(&(ref firing, gate)) = flying.first() {
            let back = firing.launched_at().unwrap() + secs(25);
            if back > due {
                break;
            }
            move_to(&net, &hand, back);
            gates[gate].open();
            net.wait(std::slice::from_ref(firing)).unwrap();
            flying.remove(0);
        }
        assert_eq!(net.next_due(), Some(due), "landing moved nothing due");
        move_to(&net, &hand, due);
        let firings = net.step_with(three).unwrap();
        assert_eq!(firings.len(), 1, "one firing each time it comes due");
        assert_eq!(firings[0].due_at(), Some(due));
        assert_eq!(firings[0].launched_at(), Some(due), "on time");
        assert!(net.firings_in_flight().len() <= 3);
        flying.push((firings[0].clone(), at));
        launches.push(due);
    }
    for pair in launches.windows(2) {
        assert_eq!(
            pair[1].duration_since(pair[0]).unwrap(),
            secs(10),
            "every grid point"
        );
    }
    for (firing, gate) in flying {
        gates[gate].open();
        net.wait(&[firing]).unwrap();
    }
    assert!(net.transition_status(ping).unwrap().due.is_some());
}
