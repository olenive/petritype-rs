//! What a net keeps of what can launch is asked again once a run is given
//! an instant to go until, and once it no longer is. What is due is judged
//! by no later an instant, so where the clock had already passed it, a net
//! inside that kept that its transition can launch launches nothing until
//! the run is over.

use std::time::{Duration, SystemTime};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, Stepping, TakeArc, Timing};

/// 2027-01-15T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

/// A net whose subnet `Shop`, stepped as `stepping` says, has `Bake`, inline
/// and due 12 seconds past nine, on a clock at nine that `hand` moves. It
/// checks what it keeps at every reading.
fn shop(hand: &ManualTime, stepping: Stepping) -> Net {
    let mut shop = NetBuilder::new();
    shop.exposed();
    let tray = shop.place::<u32>("Tray");
    shop.seed(tray, [1]);
    shop.transition(
        "Bake",
        (TakeArc::new(tray).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .timing(Timing::after(Duration::from_secs(12)));
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let shop = b.subnet_place("Shop", shop.build().unwrap());
    b.stepping(shop, stepping);
    let mut net = b.build().unwrap();
    net.check_kept_answers(true);
    net
}

/// The clock reads 15 seconds past nine, `Bake` due at 12, as a run is given
/// 10: the net kept that `Bake` can launch, and holds it back for the run.
#[test]
fn a_run_given_an_instant_the_clock_has_passed_launches_nothing_due_after_it() {
    for stepping in [Stepping::InnerFirst, Stepping::OuterFirst] {
        let hand = ManualTime::new(nine());
        let mut net = shop(&hand, stepping);
        assert!(net.fire(None).unwrap().is_none(), "{stepping:?}");
        hand.move_on(Duration::from_secs(15));
        // Asks what can launch inside, and keeps it.
        assert!(!net.is_quiescent_deep(), "{stepping:?}");

        let until = nine() + Duration::from_secs(10);
        let (fired, _) = net.in_a_run_until(until, false, |net| net.fire(None));
        assert!(fired.unwrap().unwrap().is_none(), "{stepping:?}");

        let fired = net.fire(None).unwrap();
        assert!(fired.is_some(), "{stepping:?}");
        assert!(net.is_quiescent_deep(), "{stepping:?}");
    }
}
