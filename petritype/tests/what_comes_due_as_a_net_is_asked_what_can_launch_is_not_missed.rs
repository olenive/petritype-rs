//! What comes due while a net works out what can launch is launched at the
//! next look. A net keeps that answer until the next instant something is
//! due, so the whole of it goes by one reading of the clock: where the
//! clock passed a due instant between two readings, the net kept that
//! nothing can launch with no instant to ask again at, and the net around
//! never entered it. The clock moves here within a priority function, asked
//! as the answer is worked out, as another thread or real time moves it at
//! any moment.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode};
use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, Priority, Stepping, TakeArc, Timing};

use crate::support;
use support::gate::patiently;

/// 2027-01-15T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

/// A net whose subnet `Shop`, stepped as `stepping` says, has `Bake`, inline
/// and due 5 seconds past nine; its clock goes from nine to 15 seconds past
/// as `Bake`'s priority is first asked.
fn passing_its_due_instant(stepping: Stepping) -> Net {
    let hand = ManualTime::new(nine());
    let mut shop = NetBuilder::new();
    shop.exposed();
    let tray = shop.place::<u32>("Tray");
    shop.seed(tray, [1]);
    let (moves, moved) = (hand.clone(), AtomicBool::new(false));
    shop.transition(
        "Bake",
        (TakeArc::new(tray).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .timing(Timing::after(Duration::from_secs(5)))
    .priority(Priority::function("size", ("x",), move |_: &u32| {
        if !moved.swap(true, Ordering::SeqCst) {
            moves.move_on(Duration::from_secs(15));
        }
        1.0
    }));
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand));
    let shop = b.subnet_place("Shop", shop.build().unwrap());
    b.stepping(shop, stepping);
    b.build().unwrap()
}

const STEPPINGS: [Stepping; 2] = [Stepping::InnerFirst, Stepping::OuterFirst];

/// The fire that looks as `Bake` comes due may leave it; the next fires it.
#[test]
fn a_fire_launches_what_came_due_as_the_fire_before_it_looked() {
    for stepping in STEPPINGS {
        let mut net = passing_its_due_instant(stepping);
        let fired = [net.fire(None).unwrap(), net.fire(None).unwrap()];
        assert_eq!(fired.iter().flatten().count(), 1, "{stepping:?}");
        assert!(net.is_quiescent_deep(), "{stepping:?}");
    }
}

/// A run launches it before it comes to rest.
#[test]
fn a_run_launches_what_came_due_as_it_looked() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for stepping in STEPPINGS {
            let mut net = passing_its_due_instant(stepping);
            let summary = patiently("the run", &mut net, move |net| {
                drivers::run(net, mode, Limits::default())
            })
            .unwrap();
            let case = format!("{mode:?}, {stepping:?}");
            assert_eq!(summary.counts.landed, 1, "{case}");
            assert!(summary.quiesced, "{case}");
        }
    }
}
