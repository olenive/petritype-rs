//! At a place of real numbers a figure is cut to the range and no step of its
//! reckoning is, so that firings, functions and a save go by what is there
//! (`rules/quantitative-places.md` 6).

use std::sync::{Arc, Mutex};

use petritype::control::Value;
use petritype::{AmountArc, BindingFunction, Net, NetBuilder, Outcome, QuantityRef, TransitionId};

/// Whether `told` is `right` but for rounding.
fn about(told: f64, right: f64) -> bool {
    (told - right).abs() <= 1e-13 * right.abs()
}

/// `Vat`, of reals, and what `declare` adds.
fn vat<T>(
    [amount, minimum]: [f64; 2],
    capacity: Option<f64>,
    declare: impl FnOnce(&mut NetBuilder, QuantityRef<f64>) -> T,
) -> (Net, QuantityRef<f64>, T) {
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = b.quantitative_place("Vat");
    b.seed_amount(vat, amount);
    b.minimum(vat, minimum);
    if let Some(capacity) = capacity {
        b.capacity(vat, capacity);
    }
    let declared = declare(&mut b, vat);
    (b.build().expect("it is declared well"), vat, declared)
}

/// A transition that takes `amount` and waits to be launched, so that a
/// firing reserved holds it.
fn draw(b: &mut NetBuilder, vat: QuantityRef<f64>, name: &str, amount: f64) -> TransitionId {
    b.transition_no_function(name)
        .amount_arc(vat.take(amount).named("drawn"))
        .waits_for_launch()
        .auto_concurrency(9)
        .id()
}

/// The like, that puts.
fn pour(b: &mut NetBuilder, vat: QuantityRef<f64>, amount: f64) -> TransitionId {
    b.transition_no_function("Pour")
        .amount_arc(vat.put(amount).named("poured"))
        .waits_for_launch()
        .id()
}

fn fire(net: &mut Net, transition: TransitionId) {
    net.fire(transition).expect("it can launch");
}

#[test]
fn a_third_firing_takes_what_two_have_left_far_below_0() {
    let (mut net, vat, [first, second]) = vat([f64::MAX, -f64::MAX], None, |b, vat| {
        [("Draw", 1e308), ("Sip", 1.5e308)].map(|(name, amount)| draw(b, vat, name, amount))
    });
    fire(&mut net, first);
    fire(&mut net, first);
    let amount = net.level(vat).amount;
    assert!(about(amount, -2.023_068_651_376_843e307), "{amount}");
    fire(&mut net, second);
    let amount = net.level(vat).amount;
    assert!(about(amount, -1.702_306_865_137_684_3e308), "{amount}");
}

#[test]
fn a_binding_function_is_told_the_room_there_is_and_may_use_it() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let told = Arc::clone(&seen);
    let as_told = move |poured: &AmountArc<f64>| {
        let room = poured.level.room.expect("a capacity");
        told.lock().unwrap().push(room);
        Some((room,))
    };
    let (mut net, vat, [pour, fill]) = vat([-1e308, -1e308], Some(1e308), |b, vat| {
        let pour = pour(b, vat, 9e307);
        let fill = b
            .transition_no_function("Fill")
            .amount_arc(vat.put_named("much").named("poured"))
            .binding_function(BindingFunction::function(
                "as_told",
                ("poured",),
                ("much",),
                as_told,
            ))
            .waits_for_launch()
            .id();
        [pour, fill]
    });
    fire(&mut net, pour);
    fire(&mut net, fill);
    let told = *seen.lock().unwrap().last().expect("it was asked");
    assert!(about(told, 1.1e308), "{told}");
    assert_eq!(net.level(vat).room, Some(0.0));
}

#[test]
fn a_transition_function_may_give_any_amount_there_is_room_for() {
    let (mut net, vat, [pour, fill]) = vat([-1e308, -1e308], None, |b, vat| {
        let pour = pour(b, vat, 9e307);
        let gives = vat.put_by_function().at_most_any().named("poured");
        let mut fill = b.transition("Fill", (), (gives,), || (1.5e308,));
        fill.waits_for_launch().inline();
        [pour, fill.id()]
    });
    fire(&mut net, pour);
    fire(&mut net, fill);
    let firing = net.launch(fill, Value::None).expect("one is reserved");
    let outcome = firing.outcome().expect("it ended");
    assert!(matches!(outcome, Outcome::Landed { .. }), "{outcome:?}");
    let amount = net.level(vat).amount;
    assert!(about(amount, 5e307), "{amount}");
}

#[cfg(feature = "serde")]
#[test]
fn a_saved_marking_has_what_was_taken_before_a_set() {
    let (mut net, vat, first) = vat([f64::MAX, -f64::MAX], None, |b, vat| {
        draw(b, vat, "Draw", 1e308)
    });
    fire(&mut net, first);
    fire(&mut net, first);
    net.set_amount(vat, -1e308).expect("1e308 in all");
    let saved = petritype::serde_json::to_value(net.export_marking().unwrap()).unwrap();
    let saved = saved["Vat"].as_f64().expect("a number");
    assert!(about(saved, 1e308), "{saved}");
}
