//! A firing takes a fixed amount from a quantitative place at its first moment
//! and puts one as it lands (`TransitionBuilder::amount_arc`): what it holds
//! meanwhile, how the number changes once, and what a failure, a new try, an
//! abandoned function, a write from outside, a save and a copy meet.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BindingFunction, Candidates, Clock, FailureKind, Launch, Lent, Level, Net, NetBuilder,
    NetError, Outcome, PassOn, QuantityRef, ResetArc, TakeArc, Timing, TransitionBuilder,
    TransitionId,
};

use crate::support;
use support::gate::Gate;

/// 2027-01-15T08:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn blocked() -> Result<(), std::io::Error> {
    Err(std::io::Error::other("the pump is blocked"))
}

/// A transition whose function does nothing, inline.
fn moves<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let mut transition = b.transition(name, (), (), || ());
    transition.inline();
    transition
}

/// One whose firings wait for their launch, up to 20 at once.
fn waits<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let mut transition = moves(b, name);
    transition.waits_for_launch().auto_concurrency(20);
    transition
}

/// What is present at a place, out and coming.
macro_rules! figures {
    ($net:expr, $place:expr) => {{
        let level = $net.level($place);
        (level.amount, level.out, level.coming)
    }};
}

fn degree(net: &Net, transition: TransitionId) -> u32 {
    let status = net.transition_status(transition).expect("its status");
    status.enabling_degree
}

fn enabled(net: &Net, transition: TransitionId) -> bool {
    let status = net.transition_status(transition).expect("its status");
    status.enabled
}

fn launch(net: &mut Net, transition: TransitionId) {
    net.launch(transition, Value::None)
        .expect("one is reserved");
}

fn fire(net: &mut Net, transition: TransitionId) -> petritype::Firing {
    let fired = net.fire(transition).expect("it can launch");
    fired.expect("a named fire launches or is refused")
}

#[test]
fn a_take_is_out_and_a_put_coming_until_the_firing_lands_once() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 10);
    b.minimum(vat, 2);
    let tank = b.quantitative_place::<i64>("Tank");
    b.seed_amount(tank, 1);
    b.capacity(tank, 9);
    let pour = waits(&mut b, "Pour")
        .amount_arc(vat.take(3).named("syrup"))
        .amount_arc(tank.put(4).named("mix"))
        .id();
    let mut net = b.build().unwrap();

    assert_eq!(
        degree(&net, pour),
        2,
        "both the minimum and the capacity count each firing"
    );
    fire(&mut net, pour);
    let level = Level::of(7).out(3).minimum(2).build().unwrap();
    assert_eq!(net.level(vat), level);
    let level = Level::of(1).coming(4).capacity(9).build().unwrap();
    assert_eq!(net.level(tank), level, "available, and room for 4 more");
    assert_eq!(degree(&net, pour), 1);
    launch(&mut net, pour);
    assert_eq!(figures!(net, vat), (7, 0, 0));
    assert_eq!(figures!(net, tank), (5, 0, 0));
    fire(&mut net, pour);
    launch(&mut net, pour);
    assert_eq!(figures!(net, vat), (4, 0, 0));
    assert_eq!(figures!(net, tank), (9, 0, 0));
    let refused = net.fire(pour).unwrap_err();
    assert!(matches!(refused, NetError::NotEnabled { .. }), "{refused}");
}

/// Whether one arc of `amount`, made by `$way`, fits a place that holds
/// `present` with the limits `$limit`; and, where it does, what the place
/// holds once the firing has landed.
macro_rules! one_arc {
    ($number:ty, $way:ident $amount:expr, $present:expr $(, $limit:ident: $value:expr)*) => {{
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount(vat, $present);
        $(b.$limit(vat, $value);)*
        let pour = moves(&mut b, "Pour")
            .amount_arc(vat.$way($amount).named("syrup"))
            .id();
        let mut net = b.build().unwrap();
        let fits = enabled(&net, pour);
        match net.fire(pour) {
            Ok(_) => assert!(fits),
            Err(refused) => {
                assert!(!fits && matches!(refused, NetError::NotEnabled { .. }));
                assert_eq!(net.level(vat).amount, $present);
            }
        }
        assert_eq!((net.level(vat).out, net.level(vat).coming), Default::default());
        fits.then(|| net.level(vat).amount)
    }};
}

#[test]
fn a_take_fits_up_to_what_is_available_and_lands_at_the_minimum() {
    assert_eq!(one_arc!(i64, take 3, 5, minimum: 2), Some(2));
    assert_eq!(one_arc!(i64, take 4, 5, minimum: 2), None);
    assert_eq!(one_arc!(i64, take 600, 100, minimum: -500), Some(-500));
    assert_eq!(one_arc!(i64, take 601, 100, minimum: -500), None);
    assert_eq!(
        one_arc!(f64, take 0.19999999999999998, 0.3, minimum: 0.1),
        Some(0.1)
    );
    assert_eq!(one_arc!(f64, take 0.2, 0.3, minimum: 0.1), Some(0.1));
    assert_eq!(one_arc!(f64, take 0.200_001, 0.3, minimum: 0.1), None);
    assert_eq!(
        one_arc!(f64, take 0.200_001, 0.3, minimum: 0.1, relative_tolerance: 1e-5),
        Some(0.1)
    );
    assert_eq!(
        one_arc!(f64, take 1.25, 1.0, absolute_tolerance: 0.25),
        Some(0.0)
    );
    assert_eq!(
        one_arc!(f64, take 1.250_001, 1.0, absolute_tolerance: 0.25),
        None
    );
}

#[test]
fn a_put_fits_up_to_the_room_and_lands_at_the_capacity() {
    assert_eq!(one_arc!(i64, put 3, 5, capacity: 8), Some(8));
    assert_eq!(one_arc!(i64, put 4, 5, capacity: 8), None);
    assert_eq!(one_arc!(i64, put 2, i64::MAX - 2), Some(i64::MAX));
    assert_eq!(one_arc!(i64, put 3, i64::MAX - 2), None);
    assert_eq!(
        one_arc!(f64, put 0.6000000000000001, 0.3, capacity: 0.9),
        Some(0.9)
    );
    assert_eq!(one_arc!(f64, put 0.600_001, 0.3, capacity: 0.9), None);
    assert_eq!(one_arc!(f64, put 0.1, 0.9, capacity: 1.0), Some(1.0));
    // One no larger than the difference allowed is compared exactly.
    assert_eq!(one_arc!(f64, put 0.000_001, 1000.0, capacity: 1000.0), None);
    assert_eq!(
        one_arc!(f64, take 0.000_001, 1000.0, capacity: 1000.0),
        Some(1000.0 - 0.000_001)
    );
    assert_eq!(
        one_arc!(f64, put 1.25, 1.0, capacity: 2.0, absolute_tolerance: 0.25),
        Some(2.0)
    );
    assert_eq!(
        one_arc!(f64, put 1.250_001, 1.0, capacity: 2.0, absolute_tolerance: 0.25),
        None
    );
}

#[test]
fn a_take_and_a_put_at_one_place_reserve_the_larger_and_land_as_one_change() {
    let mut b = NetBuilder::new();
    let mix = b.quantitative_place::<i64>("Mix");
    b.seed_amount(mix, 5);
    b.capacity(mix, 6);
    let stir = waits(&mut b, "Stir")
        .amount_arc(mix.take(3).named("old"))
        .amount_arc(mix.put(4).named("new"))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, stir);
    assert_eq!(figures!(net, mix), (2, 3, 1));
    assert_eq!(degree(&net, stir), 0);
    launch(&mut net, stir);
    assert_eq!(figures!(net, mix), (6, 0, 0));

    let mut b = NetBuilder::new();
    let mix = b.quantitative_place::<i64>("Mix");
    b.seed_amount(mix, 5);
    b.capacity(mix, 5);
    let turn = moves(&mut b, "Turn")
        .amount_arc(mix.take(3).named("old"))
        .amount_arc(mix.put(3).named("new"))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, turn);
    fire(&mut net, turn);
    assert_eq!(
        figures!(net, mix),
        (5, 0, 0),
        "what it takes makes room for what it puts"
    );
}

#[test]
fn a_failure_leaves_the_number_exactly_as_it_was() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 0.3);
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 0.1);
    b.capacity(tank, 1.0);
    let pour = b
        .transition("Pour", (), (), blocked)
        .amount_arc(vat.take(0.1).named("syrup"))
        .amount_arc(tank.put(0.2).named("mix"))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let firing = fire(&mut net, pour);
    let outcome = firing.outcome().expect("it ended");
    let failed = outcome.failure().expect("it failed");
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert_eq!(figures!(net, vat), (0.3, 0.0, 0.0));
    assert_eq!(figures!(net, tank), (0.1, 0.0, 0.0));
}

/// A result that lands nowhere fails the firing, and its amounts go back with
/// its tokens.
#[test]
fn a_result_that_cannot_be_placed_gives_the_amounts_back() {
    let mut b = NetBuilder::new();
    let slips = b.place::<u32>("Slips");
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 5);
    let tank = b.quantitative_place::<i64>("Tank");
    let pour = b
        .transition(
            "Pour",
            (),
            (slips.named("slip").at_least(0).at_most(1),),
            || (vec![1, 2, 3],),
        )
        .amount_arc(vat.take(2).named("syrup"))
        .amount_arc(tank.put(2).named("mix"))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let firing = fire(&mut net, pour);
    let outcome = firing.outcome().expect("it ended");
    let failed = outcome.failure().expect("it failed");
    assert_eq!(failed.kind, FailureKind::Unplaced);
    assert_eq!(figures!(net, vat), (5, 0, 0));
    assert_eq!(figures!(net, tank), (0, 0, 0));
}

#[test]
fn tokens_and_amounts_move_in_one_firing_or_not_at_all() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    b.seed(orders, ["ale", "stout", "mild"].map(str::to_owned));
    let served = b.place::<String>("Served");
    b.capacity(served, 2);
    let keg = b.quantitative_place::<f64>("Keg");
    b.seed_amount(keg, 1.25);
    let serve = b
        .transition(
            "Serve",
            (TakeArc::new(orders).named("order"),),
            (served.named("served").passing_on("order"),),
            |order: Lent<String>| (order.pass_on(),),
        )
        .amount_arc(keg.take(0.5).named("beer"))
        .auto_concurrency(9)
        .inline()
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(degree(&net, serve), 2);
    let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    assert!(summary.quiesced);
    assert_eq!((net.count(orders.id()), net.count(served.id())), (1, 2));
    assert_eq!(figures!(net, keg), (0.25, 0.0, 0.0));
}

#[test]
fn every_try_keeps_the_amounts_while_the_place_changes() {
    let tries = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&tries);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    b.exposed();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 5);
    let tank = b.quantitative_place::<i64>("Tank");
    b.capacity(tank, 9);
    let pour = b
        .transition("Pour", (), (), move || {
            if counted.fetch_add(1, Ordering::SeqCst) < 2 {
                blocked()
            } else {
                Ok(())
            }
        })
        .amount_arc(vat.take(4).named("syrup"))
        .amount_arc(tank.put(6).named("mix"))
        .tries(3)
        .wait_between_tries(Timing::after(secs(9)))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, pour);
    assert_eq!(figures!(net, vat), (1, 4, 0), "held between tries");
    assert_eq!(figures!(net, tank), (0, 0, 6));
    net.add_amount(vat, 10).unwrap();
    net.remove_amount(vat, 8).unwrap();
    let refused = net.add_amount(tank, 4).unwrap_err().to_string();
    let said = "has a capacity of 9 and holds 0, with 0 out and 6 coming by firings";
    assert!(refused.contains(said), "{refused}");
    for _ in 0..2 {
        net.advance().unwrap();
        net.catch_up().unwrap();
    }
    assert_eq!(tries.load(Ordering::SeqCst), 3);
    assert_eq!(figures!(net, vat), (3, 0, 0));
    assert_eq!(figures!(net, tank), (6, 0, 0));
}

#[test]
fn what_an_abandoned_function_s_firing_took_is_free_at_once() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 5);
    let tank = b.quantitative_place::<i64>("Tank");
    b.capacity(tank, 9);
    let pour = b
        .transition("Pour", (), (), move || held.pass())
        .amount_arc(vat.take(4).named("syrup"))
        .amount_arc(tank.put(6).named("mix"))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, pour);
    assert_eq!(figures!(net, vat), (1, 4, 0));
    let ended = net.cancel_in_flight();
    assert!(matches!(
        ended[0].outcome(),
        Some(Outcome::Failed(failed)) if failed.kind == FailureKind::Cancelled
    ));
    assert_eq!(net.abandoned().len(), 1, "it runs on");
    assert_eq!(figures!(net, vat), (5, 0, 0), "free while it runs on");
    assert_eq!(figures!(net, tank), (0, 0, 0));
    net.remove_amount(vat, 5).unwrap();
    net.add_amount(tank, 9).unwrap();
    gate.open();
    while !net.abandoned().is_empty() {
        net.catch_up().unwrap();
        std::thread::yield_now();
    }
    assert_eq!(figures!(net, vat), (0, 0, 0), "its return changes nothing");
    assert_eq!(figures!(net, tank), (9, 0, 0));
}

struct Tank {
    net: Net,
    tank: QuantityRef<f64>,
    drain: TransitionId,
    fill: TransitionId,
}

/// `Tank`, 6.0 from 1.0 to 10.0, with a `Drain` of 2.5 and a `Fill` of 3.0
/// reserved.
fn tank() -> Tank {
    let mut b = NetBuilder::new();
    b.exposed();
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 6.0);
    b.minimum(tank, 1.0);
    b.capacity(tank, 10.0);
    let drain = waits(&mut b, "Drain")
        .amount_arc(tank.take(2.5).named("down"))
        .id();
    let fill = waits(&mut b, "Fill")
        .amount_arc(tank.put(3.0).named("up"))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, drain);
    fire(&mut net, fill);
    Tank {
        net,
        tank,
        drain,
        fill,
    }
}

#[test]
fn a_set_while_firings_are_under_way_leaves_what_they_took_out_beside_it() {
    for lands in [true, false] {
        let Tank {
            mut net,
            tank,
            drain,
            fill,
        } = tank();
        let level = net.level(tank);
        assert_eq!((level.amount, level.out, level.coming), (3.5, 2.5, 3.0));
        assert_eq!(level.room, Some(1.0));
        let full = net.set_amount(tank, 5.0).unwrap_err();
        assert!(matches!(full, NetError::AmountPastCapacity { .. }));
        let low = net.set_amount(tank, 0.5).unwrap_err();
        assert!(matches!(low, NetError::AmountBelowMinimum { .. }));
        net.set_amount(tank, 4.0).unwrap();
        assert_eq!(figures!(net, tank), (4.0, 2.5, 3.0));
        assert_eq!(net.level(tank).room, Some(0.5));
        #[cfg(feature = "serde")]
        assert_eq!(
            petritype::serde_json::to_value(net.export_marking().unwrap()).unwrap(),
            petritype::serde_json::json!({"Tank": 6.5}),
            "a save writes what was taken back in"
        );
        if lands {
            launch(&mut net, drain);
            assert_eq!(
                figures!(net, tank),
                (4.0, 0.0, 3.0),
                "what it took is no longer in the number"
            );
            launch(&mut net, fill);
            assert_eq!(figures!(net, tank), (7.0, 0.0, 0.0));
        } else {
            net.cancel(drain).unwrap();
            assert_eq!(figures!(net, tank), (6.5, 0.0, 3.0));
            launch(&mut net, fill);
            assert_eq!(figures!(net, tank), (9.5, 0.0, 0.0));
        }
    }
}

/// A put just as large as a take made before a set is added all the same,
/// since that take is no longer in the number (`rules/quantitative-places.md`
/// 24); with no set the two leave the number as it was.
#[test]
fn a_put_equal_to_a_take_made_before_a_set_is_added() {
    for (sets, lands) in [(false, 6.0), (true, 6.5)] {
        let mut b = NetBuilder::new();
        b.exposed();
        let tank = b.quantitative_place::<f64>("Tank");
        b.seed_amount(tank, 6.0);
        let stir = waits(&mut b, "Stir")
            .amount_arc(tank.take(2.5).named("out"))
            .amount_arc(tank.put(2.5).named("back"))
            .id();
        let mut net = b.build().unwrap();
        fire(&mut net, stir);
        if sets {
            net.set_amount(tank, 4.0).unwrap();
        }
        launch(&mut net, stir);
        assert_eq!(net.level(tank).amount, lands, "set {sets}");
    }
}

/// A snapshot has what firings hold, as it has what is in flight; a marking
/// has the number as if none were under way.
#[test]
fn a_save_has_the_number_as_if_no_firing_were_under_way_and_a_snapshot_the_level() {
    let Tank {
        mut net,
        tank,
        drain,
        ..
    } = tank();
    let snapshot = net.snapshot().unwrap();
    let level = snapshot.level(tank);
    assert_eq!((level.amount, level.out, level.coming), (3.5, 2.5, 3.0));
    #[cfg(feature = "serde")]
    assert_eq!(
        petritype::serde_json::to_value(net.export_marking().unwrap()).unwrap(),
        petritype::serde_json::json!({"Tank": 6.0})
    );
    net.cancel(drain).unwrap();
    assert_eq!(figures!(net, tank), (6.0, 0.0, 3.0));
    assert_eq!(snapshot.level(tank), level, "the snapshot stays");
}

#[cfg(feature = "serde")]
#[test]
fn a_duplicate_has_the_number_and_its_own_firings() {
    use petritype::{Params, Templates};

    let mut templates = Templates::new();
    templates.register("a vat", |_: &Params| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 6);
        waits(&mut b, "Drain").amount_arc(vat.take(2).named("down"));
        b.build()
    });
    let level = |net: &Net| {
        let vat = net.place_named("Vat").unwrap();
        match net.any_level(vat).unwrap() {
            petritype::AnyLevel::Whole(level) => (level.amount, level.out),
            petritype::AnyLevel::Real(_) => unreachable!(),
        }
    };
    let mut net = templates.build("a vat", &Params::new()).unwrap();
    let drain = net.transition_named("Drain").unwrap();
    fire(&mut net, drain);
    let mut other = net.duplicate().unwrap();
    assert_eq!((level(&net), level(&other)), ((4, 2), (6, 0)));
    let drain = other.transition_named("Drain").unwrap();
    fire(&mut other, drain);
    fire(&mut other, drain);
    assert_eq!((level(&net), level(&other)), ((4, 2), (2, 4)));
}

#[test]
fn ten_takes_of_a_tenth_at_once_land_one_after_another() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1.0);
    let sip = waits(&mut b, "Sip")
        .amount_arc(vat.take(0.1).named("sip"))
        .id();
    let mut net = b.build().unwrap();
    for _ in 0..10 {
        fire(&mut net, sip);
    }
    let level = net.level(vat);
    assert_eq!(
        (level.amount, level.out),
        (1.1102230246251565e-16, 0.9999999999999999)
    );
    for _ in 0..10 {
        launch(&mut net, sip);
    }
    assert_eq!(net.level(vat).amount, 0.0);
}

#[test]
fn the_order_firings_land_in_may_change_a_real_by_a_step() {
    for (order, amount, room) in [
        ([0, 1, 2], 0.6, 0.4),
        ([2, 1, 0], 0.6000000000000001, 0.3999999999999999),
    ] {
        let mut b = NetBuilder::new();
        let vessel = b.quantitative_place::<f64>("Vessel");
        b.capacity(vessel, 1.0);
        let pours = [("A", 0.3), ("B", 0.2), ("C", 0.1)].map(|(name, put)| {
            waits(&mut b, name)
                .amount_arc(vessel.put(put).named("pour"))
                .id()
        });
        let top_up = moves(&mut b, "Top Up")
            .amount_arc(vessel.put(0.4).named("pour"))
            .id();
        let mut net = b.build().unwrap();
        for pour in pours {
            fire(&mut net, pour);
        }
        let level = net.level(vessel);
        assert_eq!((level.coming, level.room), (0.6, Some(0.4)));
        for at in order {
            launch(&mut net, pours[at]);
        }
        let level = net.level(vessel);
        assert_eq!((level.amount, level.room), (amount, Some(room)));
        assert!(enabled(&net, top_up), "0.4 is that room but for rounding");
    }
}

#[test]
fn a_landing_lifts_to_the_minimum_only_a_place_its_firing_took_from() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 0.7);
    b.minimum(vat, 0.1);
    let low = b.quantitative_place::<f64>("Low");
    b.seed_amount(low, 0.25);
    b.minimum(low, 1.0);
    let pour = moves(&mut b, "Move")
        .amount_arc(vat.take(0.6).named("from"))
        .amount_arc(low.put(0.25).named("to"))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, pour);
    assert_eq!(net.level(vat).amount, 0.1, "0.7 less 0.6 is a step below");
    assert_eq!(net.level(low).amount, 0.5);
}

#[test]
fn a_change_of_the_number_marks_the_transitions_on_the_place() {
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 1);
    let tank = b.quantitative_place::<i64>("Tank");
    b.capacity(tank, 5);
    let pour = moves(&mut b, "Pour")
        .amount_arc(vat.take(2).named("syrup"))
        .amount_arc(tank.put(3).named("mix"))
        .id();
    let mut net = b.build().unwrap();
    assert!(!enabled(&net, pour));
    net.add_amount(vat, 1).unwrap();
    assert!(enabled(&net, pour));
    net.add_amount(tank, 3).unwrap();
    assert!(!enabled(&net, pour));
    net.set_amount(tank, 2).unwrap();
    assert!(enabled(&net, pour));
}

#[test]
fn what_a_firing_holds_marks_the_transitions_on_the_place_as_it_starts_and_as_it_ends() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 3);
    let tank = b.quantitative_place::<i64>("Tank");
    b.seed_amount(tank, 1);
    b.capacity(tank, 5);
    let pour = waits(&mut b, "Pour")
        .amount_arc(vat.take(2).named("syrup"))
        .amount_arc(tank.put(3).named("mix"))
        .id();
    let drain = moves(&mut b, "Drain")
        .amount_arc(vat.take(2).named("syrup"))
        .id();
    let fill = moves(&mut b, "Fill")
        .amount_arc(tank.put(2).named("mix"))
        .id();
    let mut net = b.build().unwrap();
    let both = |net: &Net| [enabled(net, drain), enabled(net, fill)];
    assert_eq!(both(&net), [true, true]);
    fire(&mut net, pour);
    assert_eq!(both(&net), [false, false]);
    net.cancel(pour).unwrap();
    assert_eq!(both(&net), [true, true]);
    fire(&mut net, pour);
    assert_eq!(both(&net), [false, false]);
    launch(&mut net, pour);
    assert_eq!(both(&net), [false, false], "1 and 4 are left");
}

#[test]
fn a_delay_counts_while_the_amounts_fit_and_starts_over_once_they_have_not() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    b.exposed();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 1);
    moves(&mut b, "Pour")
        .amount_arc(vat.take(2).named("syrup"))
        .timing(Timing::after(secs(9)));
    let mut net = b.build().unwrap();
    assert_eq!(net.next_due(), None);
    net.add_amount(vat, 1).unwrap();
    assert_eq!(net.next_due(), Some(nine() + secs(9)));
    net.advance_to(nine() + secs(5)).unwrap();
    net.remove_amount(vat, 1).unwrap();
    assert_eq!(net.next_due(), None);
    net.add_amount(vat, 1).unwrap();
    assert_eq!(net.next_due(), Some(nine() + secs(14)));
}

/// A subnet whose own `Leak` takes 2 from its port `Keg`, which holds `keg`.
fn cellar(keg: i64) -> (Net, QuantityRef<i64>, TransitionId) {
    let mut b = NetBuilder::new();
    let place = b.quantitative_place::<i64>("Keg");
    b.seed_amount(place, keg);
    b.port(place);
    let leak = moves(&mut b, "Leak")
        .amount_arc(place.take(2).named("beer"))
        .id();
    (b.build().unwrap(), place, leak)
}

/// The write is made by the net around, at its window on the port, and marks
/// what the subnet keeps.
#[test]
fn an_amount_put_through_a_port_enables_the_subnet_s_own_transition() {
    let (cellar, keg, leak) = cellar(1);
    let mut b = NetBuilder::new();
    b.exposed();
    let place = b.subnet_place("Cellar", cellar);
    let mut net = b.build().unwrap();
    let inside = |net: &Net| enabled(net.subnet(place.id()).unwrap(), leak);
    assert!(!inside(&net));
    // The net around has the port's window after its subnet place.
    let window = petritype::PlaceId::new(1);
    net.apply(petritype::Command::AddAmount {
        place: window,
        amount: petritype::AnyAmount::Whole(1),
        net: None,
    })
    .unwrap();
    assert_eq!(net.subnet(place.id()).unwrap().level(keg).amount, 2);
    assert!(inside(&net));
}

#[test]
fn an_amount_in_a_subnet_is_moved_by_the_subnet_s_own_transitions_also_at_a_port() {
    let (cellar, keg, _) = cellar(5);
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Cellar", cellar);
    let mut net = b.build().unwrap();
    let fired = (0..9).map_while(|_| net.fire_with(None, Launch::WAIT).unwrap());
    assert_eq!(fired.count(), 2);
    let inside = net.subnet(place.id()).unwrap();
    assert_eq!(figures!(inside, keg), (1, 0, 0));
}

#[test]
fn a_run_moves_all_that_fits() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 100);
        let tank = b.quantitative_place::<i64>("Tank");
        b.capacity(tank, 60);
        b.transition("Pour", (), (), || ())
            .amount_arc(vat.take(7).named("syrup"))
            .amount_arc(tank.put(7).named("mix"))
            .auto_concurrency(3);
        let mut net = b.build().unwrap();
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert!(summary.quiesced);
        assert_eq!(summary.counts.landed, 8);
        assert_eq!(figures!(net, vat), (44, 0, 0));
        assert_eq!(figures!(net, tank), (56, 0, 0));
    }
}

#[test]
fn a_binding_function_of_tokens_works_beside_a_fixed_amount() {
    fn two<'a>(parcels: Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> {
        let first: Vec<&u32> = parcels.iter().take(2).copied().collect();
        (!first.is_empty()).then_some((first,))
    }
    let mut b = NetBuilder::new();
    let parcels = b.place::<u32>("Parcels");
    b.seed(parcels, 1..=5);
    let sent = b.place::<u32>("Sent");
    let fuel = b.quantitative_place::<f64>("Fuel");
    b.seed_amount(fuel, 1.0);
    b.transition(
        "Send",
        (ResetArc::new(parcels).named("parcels"),),
        (sent.named("sent").passing_on("parcels"),),
        |parcels: Vec<Lent<u32>>| {
            (parcels
                .into_iter()
                .map(Lent::pass_on)
                .collect::<Vec<PassOn<u32>>>(),)
        },
    )
    .binding_function(BindingFunction::function(
        "two",
        ("parcels",),
        ("parcels",),
        two,
    ))
    .amount_arc(fuel.take(0.5).named("fuel"))
    .inline();
    let mut net = b.build().unwrap();
    drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    assert_eq!((net.count(parcels.id()), net.count(sent.id())), (1, 4));
    assert_eq!(figures!(net, fuel), (0.0, 0.0, 0.0));
}

/// A dropped or cancelled reservation, and one ended with its whole net, give
/// their amounts back as a failed firing does.
#[test]
fn every_way_a_firing_ends_unlanded_gives_the_amounts_back() {
    let Tank {
        mut net,
        tank,
        drain,
        ..
    } = tank();
    fire(&mut net, drain);
    assert_eq!(figures!(net, tank), (1.0, 5.0, 3.0));
    let ended = net.cancel_in_flight();
    assert_eq!(ended.len(), 3, "each reservation");
    assert_eq!(figures!(net, tank), (6.0, 0.0, 0.0));
}
