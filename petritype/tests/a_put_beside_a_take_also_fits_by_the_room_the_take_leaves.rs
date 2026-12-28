//! At a place that one firing both takes from and puts into, a put that is no
//! more than the room its take leaves, the room a binding function is told, fits
//! too, compared exactly. What it adds beyond the take may then be too small to
//! change the number, which stays as it stood.

use petritype::{
    AmountArc, AnyAmount, BindingFunction, Net, NetBuilder, NotEnabledReason, QuantityRef,
    TransitionId,
};

type Vat = (Net, QuantityRef<f64>, TransitionId);

/// `Vat`, which holds `number` of its `capacity`, and `Stir`, which takes `take`
/// from it and puts back what `gives` answers for the output arc it is handed.
fn stirred(
    (number, capacity): (f64, f64),
    take: f64,
    gives: impl Fn(&AmountArc<f64>) -> f64 + Send + Sync + 'static,
) -> Vat {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, number);
    b.capacity(vat, capacity);
    let gives = move |back: &AmountArc<f64>| Some((gives(back),));
    let stir = b
        .transition_no_function("Stir")
        .amount_arc(vat.take(take).named("out"))
        .amount_arc(vat.put_named("extent").named("back"))
        .binding_function(BindingFunction::function(
            "gives",
            ("back",),
            ("extent",),
            gives,
        ))
        .id();
    (b.build().unwrap(), vat, stir)
}

fn room_told(back: &AmountArc<f64>) -> f64 {
    back.level.room.expect("a capacity")
}

fn room_worked_out(back: &AmountArc<f64>) -> f64 {
    let level = back.level;
    level.capacity.expect("one") - level.amount - level.out - level.coming
}

fn half_the_room(back: &AmountArc<f64>) -> f64 {
    room_told(back) / 2.0
}

fn enabled(net: &Net, transition: TransitionId) -> bool {
    net.transition_status(transition).unwrap().enabled
}

fn fired((mut net, vat, stir): Vat, times: usize) -> (usize, f64) {
    let mut done = 0;
    while done < times && enabled(&net, stir) {
        net.fire(stir).unwrap();
        done += 1;
    }
    (done, net.level(vat).amount)
}

/// The tenths from 0.1 to 9.9.
fn takes() -> impl Iterator<Item = f64> {
    (1..100).map(|tenths| f64::from(tenths) / 10.0)
}

/// 1000.0 less 0.1 leaves a room of 0.10000000000002274, a sliver more than was
/// taken.
#[test]
fn a_function_that_puts_the_room_it_is_told_is_never_held_back() {
    for number in [1000.0, 999.999_999_9] {
        for take in takes() {
            for gives in [room_told, room_worked_out] {
                let of = stirred((number, 1000.0), take, gives);
                assert_eq!(fired(of, 3), (3, 1000.0), "{take} of {number}");
            }
            let (net, _, stir) = stirred((number, 1000.0), take, half_the_room);
            assert!(enabled(&net, stir), "{take} of {number}");
        }
    }
    let of = stirred((1000.0, 1000.0), 0.1, room_told);
    assert_eq!(fired(of, 300), (300, 1000.0));
}

#[test]
fn a_step_more_than_the_room_told_is_held_back() {
    let more = |back: &AmountArc<f64>| room_told(back).next_up();
    let (net, _, stir) = stirred((1000.0, 1000.0), 0.1, more);
    let room = 1000.0 - (1000.0 - 0.1);
    assert_eq!(room, 0.100_000_000_000_022_74);
    let held = net.transition_status(stir).unwrap().held_back;
    let Some(NotEnabledReason::NoRoomForAmount { asked, had, .. }) = held else {
        panic!("{held:?}")
    };
    let beyond = f64::next_up(room) - 0.1;
    let figures = [AnyAmount::Real(beyond), AnyAmount::Real(1000.0)];
    assert_eq!([asked, had], figures, "too small to change the number");
}

/// A place without a capacity has all the room its range leaves.
#[test]
fn a_fixed_put_a_sliver_more_than_the_take_fits_where_there_is_room_and_changes_nothing() {
    for (capacity, batch) in [(Some(1000.0), false), (None, false), (Some(1000.0), true)] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, 500.0);
        if let Some(capacity) = capacity {
            b.capacity(vat, capacity);
        }
        let mut stir = b.transition_no_function("Stir");
        stir.amount_arc(vat.take(1.0).named("out"))
            .amount_arc(vat.put(1.0_f64.next_up()).named("back"));
        if batch {
            stir.batch_at_most(5);
        }
        let stir = stir.id();
        assert_eq!(fired((b.build().unwrap(), vat, stir), 100), (100, 500.0));
    }
}

/// `Sip` has taken `sip` of `Vat`, which holds `number` of its capacity of 1.0;
/// `Stir` takes 0.1 there and puts back as much as fits, from `Well`.
fn sipped(number: f64, sip: f64, holds: f64) -> (Net, [QuantityRef<f64>; 2], TransitionId) {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, number);
    b.capacity(vat, 1.0);
    let well = b.quantitative_place::<f64>("Well");
    b.seed_amount(well, holds);
    let sips = b
        .transition_no_function("Sip")
        .amount_arc(vat.take(sip).named("sip"))
        .waits_for_launch()
        .id();
    let stir = b
        .transition_no_function("Stir")
        .amount_arc(vat.take(0.1).named("out"))
        .amount_arc(well.take_named("much").named("water"))
        .amount_arc(vat.put_named("much").named("back"))
        .binding_function(BindingFunction::as_much_as_fits("much"))
        .id();
    let mut net = b.build().unwrap();
    net.fire(sips).unwrap();
    (net, [vat, well], stir)
}

/// 1.0 less 0.98 less 0.02 is a room of 1.7e-17, too small to change 1.0:
/// beside a take of 0.1, 0.1 is what fits.
#[test]
fn as_much_as_fits_beside_a_fixed_take_is_not_held_back_while_another_firing_has_taken() {
    for out in [0.02, 0.05, 0.15] {
        let (mut net, [vat, well], stir) = sipped(1.0, out, 5000.0);
        let room = net.level(vat).room.unwrap();
        assert!(0.0 < room && room < 1e-16);
        assert!(enabled(&net, stir), "{out}");
        net.fire(stir).unwrap();
        let level = net.level(vat);
        assert_eq!((level.out, level.amount), (out, 1.0 - out));
        assert_eq!(net.level(well).amount, 5000.0 - 0.1);
    }
}

/// The well holds 0.10000000000000005, which adds too little to
/// 0.9999999999999999 beyond a take of 0.1.
#[test]
fn as_much_as_fits_is_not_held_back_where_another_place_bounds_it_a_sliver_above_the_take() {
    let number = 0.999_999_999_999_999_9;
    let (mut net, [vat, well], stir) = sipped(number, 0.07, 0.100_000_000_000_000_05);
    assert!(enabled(&net, stir));
    net.fire(stir).unwrap();
    assert_eq!(net.level(vat).amount, number - 0.07);
    assert_eq!(
        net.level(well).amount,
        0.0,
        "the sliver left is the same as 0"
    );
}

#[test]
fn as_much_as_fits_beside_a_fixed_take_fills_the_place() {
    for (number, capacity, take) in [
        (1000.0, 1000.0, 0.1),
        (1000.0, 1000.0, 0.3),
        (0.7, 0.7, 0.2),
        (999.999_999_9, 1000.0, 0.1),
        (0.0001, 0.7, 0.0001),
    ] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, number);
        b.capacity(vat, capacity);
        let well = b.quantitative_place::<f64>("Well");
        b.seed_amount(well, 5000.0);
        let stir = b
            .transition_no_function("Stir")
            .amount_arc(vat.take(take).named("out"))
            .amount_arc(well.take_named("much").named("water"))
            .amount_arc(vat.put_named("much").named("back"))
            .binding_function(BindingFunction::as_much_as_fits("much"))
            .id();
        let mut net = b.build().unwrap();
        net.fire(stir).unwrap();
        assert_eq!(net.level(vat).amount, capacity);
    }
}
