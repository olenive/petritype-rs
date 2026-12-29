//! At a place that one firing both takes from and puts into, its put is judged
//! by what it adds beyond its take, and one that puts back what it took leaves
//! the number as it stood. An amount too small to change the number a place
//! keeps does not fit there, and is nothing there. The arithmetic is held by the
//! tests of `src/quantity.rs`, and here what a net does with it.

use petritype::control::Value;
use petritype::{
    AmountArc, AnyAmount, BindingFunction, Firing, NamedArc, Net, NetBuilder, NetError,
    NotEnabledReason, Outcome, QuantityRef, TakeArc, TransitionId,
};

/// Less than half a step of 1000.0.
const HALF_A_STEP: f64 = 0.000_000_000_000_05;

/// A place `Vat`, which holds `number` with the limits `$limit`, and `Stir`,
/// which takes `take` from it and puts `put` into it.
macro_rules! vat {
    ($number:expr, $take:expr, $put:expr $(, $limit:ident: $value:expr)*) => {{
        let mut b = NetBuilder::new();
        b.exposed();
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, $number);
        $(b.$limit(vat, $value);)*
        let mut stir = b.transition_no_function("Stir");
        let (take, put): (Option<f64>, Option<f64>) = ($take, $put);
        if let Some(take) = take {
            stir.amount_arc(vat.take(take).named("out"));
        }
        if let Some(put) = put {
            stir.amount_arc(vat.put(put).named("back"));
        }
        let stir = stir.id();
        (b.build().unwrap(), vat, stir)
    }};
}

type Vat = (Net, QuantityRef<f64>, TransitionId);

fn enabled(net: &Net, transition: TransitionId) -> bool {
    net.transition_status(transition).unwrap().enabled
}

/// How many of `times` firings were done, and what `Vat` then holds.
fn fired((mut net, vat, stir): Vat, times: usize) -> (usize, f64) {
    let mut done = 0;
    while done < times && enabled(&net, stir) {
        net.fire(stir).unwrap();
        done += 1;
    }
    (done, net.level(vat).amount)
}

/// The limit, its arc, the amount asked and the figure had, of a transition that
/// is not enabled; `None` where no limit is said to hold it back.
fn held(net: &Net, transition: TransitionId) -> Option<(&'static str, String, f64, f64)> {
    let status = net.transition_status(transition).unwrap();
    assert!(!status.enabled && status.enabling_degree == 0);
    let (limit, arc, asked, had) = match status.held_back? {
        NotEnabledReason::AmountKeepsMinimum {
            arc, asked, had, ..
        } => ("minimum", arc, asked, had),
        NotEnabledReason::NoRoomForAmount {
            arc, asked, had, ..
        } => ("room", arc, asked, had),
        other => panic!("another reason: {other:?}"),
    };
    let (AnyAmount::Real(asked), AnyAmount::Real(had)) = (asked, had) else {
        panic!("a place of reals")
    };
    Some((limit, arc, asked, had))
}

fn by(
    limit: &'static str,
    arc: &str,
    asked: f64,
    had: f64,
) -> Option<(&'static str, String, f64, f64)> {
    Some((limit, arc.to_owned(), asked, had))
}

/// Why a fire of it is refused, in words.
fn refused(net: &mut Net, transition: TransitionId) -> String {
    match net.fire(transition).unwrap_err() {
        NetError::NotEnabled { reason, .. } => reason.to_string(),
        other => panic!("another refusal: {other}"),
    }
}

fn landed(firing: &Firing) -> bool {
    matches!(firing.outcome(), Some(Outcome::Landed { .. }))
}

// ----- a put is judged by what it adds beyond its firing's take --------------------

#[test]
fn a_full_place_has_no_room_for_a_little_more_than_a_firing_takes() {
    let of = || vat!(10.0, Some(1.0), Some(1.25), capacity: 10.0, absolute_tolerance: 0.25);
    assert_eq!(fired(of(), 1000), (0, 10.0));
    let (mut net, _, stir) = of();
    assert_eq!(held(&net, stir), by("room", "back", 0.25, 0.0));
    assert_eq!(
        refused(&mut net, stir),
        "place \"Vat\" has a capacity of 10.0 and holds 10.0, so it has room for 0.0 and not for \
         the 0.25 that output arc \"back\" puts beyond the 1.0 the firing takes there"
    );
    let (net, _, stir) = vat!(1000.0, Some(1.0), Some(1.000_000_5), capacity: 1000.0);
    assert_eq!(held(&net, stir), by("room", "back", 1.000_000_5 - 1.0, 0.0));
}

#[test]
fn a_little_less_put_back_than_a_firing_takes_leaves_a_full_place_that_much_lower() {
    let of = vat!(10.0, Some(1.25), Some(1.0), capacity: 10.0, absolute_tolerance: 0.25);
    assert_eq!(fired(of, 3), (3, 9.25));
    let of = vat!(1000.0, Some(1.000_000_5), Some(1.0), capacity: 1000.0);
    let (done, left) = fired(of, 1000);
    assert!(done == 1000 && (left - 999.9995).abs() < 1e-9, "{left}");
}

#[test]
fn what_a_firing_takes_and_puts_back_fits_a_full_place_and_leaves_its_number_to_the_bit() {
    for (amount, number) in [
        (0.000_000_1, 1000.0),
        (0.000_000_2, 1000.0),
        (0.1, 1000.0),
        (0.1, 0.4),
        (0.3, 0.7),
        (0.25, 10.0),
    ] {
        let of = vat!(number, Some(amount), Some(amount), capacity: number);
        assert_eq!(fired(of, 200), (200, number), "{amount}");
    }
    assert_ne!((0.9 - 0.2) + 0.2, 0.9);
    let of = vat!(0.9, Some(0.2), Some(0.2), capacity: 2.0);
    assert_eq!(fired(of, 5), (5, 0.9));
}

#[test]
fn a_fixed_take_and_put_and_given_ones_are_judged_alike() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 10.0);
    b.capacity(vat, 10.0);
    b.absolute_tolerance(vat, 0.25);
    let gives = |_: &AmountArc<f64>| Some((1.0,));
    let stir = b
        .transition_no_function("Stir")
        .amount_arc(vat.take_named("extent").named("out"))
        .amount_arc(vat.put(1.25).named("back"))
        .binding_function(BindingFunction::function(
            "gives",
            ("out",),
            ("extent",),
            gives,
        ))
        .id();
    let net = b.build().unwrap();
    assert_eq!(held(&net, stir), by("room", "back", 0.25, 0.0));
}

#[test]
fn a_place_is_filled_and_emptied_by_tenths_and_drips() {
    assert_eq!(
        fired(vat!(0.0, None, Some(0.1), capacity: 0.4), 9),
        (4, 0.4)
    );
    assert_eq!(fired(vat!(0.7, Some(0.1), None), 9), (7, 0.0));
    let small = 0.000_001;
    let (done, left) = fired(vat!(1000.0, Some(small), None, capacity: 1000.0), 3);
    assert!(done == 3 && (left - 999.999_997).abs() < 1e-12, "{left}");
    let (net, _, stir) = vat!(1000.0, None, Some(small), capacity: 1000.0);
    assert_eq!(held(&net, stir), by("room", "back", small, 0.0));
}

// ----- an amount too small to change the number -------------------------------------

/// `Stir` takes and puts at `Vat`, as `vat!` has it, and puts 1.0 into `Dish`.
fn beside_a_dish(take: Option<f64>, put: Option<f64>) -> Vat {
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1000.0);
    b.capacity(vat, 1000.0);
    let dish = b.quantitative_place::<f64>("Dish");
    let mut stir = b.transition_no_function("Stir");
    stir.amount_arc(dish.put(1.0).named("into"));
    if let Some(take) = take {
        stir.amount_arc(vat.take(take).named("out"));
    }
    if let Some(put) = put {
        stir.amount_arc(vat.put(put).named("back"));
    }
    let stir = stir.id();
    (b.build().unwrap(), vat, stir)
}

#[test]
fn an_amount_too_small_to_change_the_number_holds_its_transition_back_while_that_is_so() {
    let more = 1.000_000_000_000_05;
    let of_in = "the 5e-14 of input arc \"out\"";
    for (take, put, limit, arc, asked, amount) in [
        (
            Some(HALF_A_STEP),
            None,
            "minimum",
            "out",
            HALF_A_STEP,
            of_in,
        ),
        (
            Some(HALF_A_STEP),
            Some(1.0),
            "minimum",
            "out",
            HALF_A_STEP,
            of_in,
        ),
        (
            None,
            Some(HALF_A_STEP),
            "room",
            "back",
            HALF_A_STEP,
            "the 5e-14 of output arc \"back\"",
        ),
        (
            Some(1.0),
            Some(more),
            "room",
            "back",
            more - 1.0,
            "the 4.9960036108132044e-14 that output arc \"back\" puts beyond the 1.0 the firing \
             takes there",
        ),
    ] {
        let (mut net, vat, stir) = beside_a_dish(take, put);
        assert_eq!(held(&net, stir), by(limit, arc, asked, 1000.0));
        assert_eq!(
            refused(&mut net, stir),
            format!(
                "{amount} is too small to change the number 1000.0 of place \"Vat\", and so is \
                 nothing there"
            )
        );
        net.set_amount(vat, 2.0).unwrap();
        assert!(enabled(&net, stir));
    }
}

#[test]
fn a_firing_that_moves_nothing_but_amounts_too_small_is_no_binding() {
    for (take, put) in [
        (Some(HALF_A_STEP), None),
        (Some(HALF_A_STEP), Some(HALF_A_STEP)),
    ] {
        let (mut net, _, stir) = vat!(1000.0, take, put);
        assert_eq!(held(&net, stir), None);
        assert_eq!(refused(&mut net, stir), "no binding");
    }
}

/// Of `Vat`, which holds 1000.0, `Stir` takes too little: beside an output left
/// to its function, a token that goes round, and one that it takes alone.
#[test]
fn one_that_moves_something_else_too_is_held_back_by_an_amount_too_small() {
    for beside in 0..3 {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, 1000.0);
        let dish = b.quantitative_place::<f64>("Dish");
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let taken = || -> NamedArc<_> { vat.take(HALF_A_STEP).named("out") };
        let job = || TakeArc::new(jobs).named("job");
        let stir = match beside {
            0 => {
                let left = dish.put_by_function().at_most(1.0).named("back");
                let mut stir = b.transition("Stir", (), (left,), || (0.0,));
                stir.amount_arc(taken()).id()
            }
            1 => {
                let done = (jobs.named("done"),);
                let mut stir =
                    b.transition("Stir", (job(),), done, |job: petritype::Lent<u32>| (*job,));
                stir.amount_arc(taken()).id()
            }
            _ => {
                let mut stir = b.transition_no_function("Stir");
                stir.input_arc(job()).amount_arc(taken()).id()
            }
        };
        let net = b.build().unwrap();
        assert_eq!(
            held(&net, stir),
            by("minimum", "out", HALF_A_STEP, 1000.0),
            "{beside}"
        );
    }
}

#[test]
fn a_given_amount_too_small_is_judged_alike() {
    for (well, told) in [
        (1000.0, None),
        (0.0, by("minimum", "out", HALF_A_STEP, 1000.0)),
    ] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, 1000.0);
        let into = b.quantitative_place::<f64>("Well");
        b.seed_amount(into, well);
        let gives = |_: &AmountArc<f64>| Some((HALF_A_STEP,));
        let gives = BindingFunction::function("gives", ("out",), ("extent",), gives);
        let stir = b
            .transition_no_function("Stir")
            .amount_arc(vat.take_named("extent").named("out"))
            .amount_arc(into.put_named("extent").named("into"))
            .binding_function(gives)
            .id();
        assert_eq!(held(&b.build().unwrap(), stir), told);
    }
}

#[test]
fn a_fixed_amount_too_small_beside_a_given_one_that_moves_is_told() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1000.0);
    let well = b.quantitative_place::<f64>("Well");
    b.seed_amount(well, 5.0);
    let gives = |_: &AmountArc<f64>| Some((1.0,));
    let gives = BindingFunction::function("gives", ("well",), ("extent",), gives);
    let stir = b
        .transition_no_function("Stir")
        .amount_arc(vat.take(HALF_A_STEP).named("out"))
        .amount_arc(well.take_named("extent").named("well"))
        .binding_function(gives)
        .id();
    let net = b.build().unwrap();
    assert_eq!(held(&net, stir), by("minimum", "out", HALF_A_STEP, 1000.0));
}

#[test]
fn a_little_less_put_back_always_fits_though_the_difference_is_too_small_to_tell() {
    let taken = 1.000_000_000_000_05;
    let of = vat!(1000.0, Some(taken), Some(1.0), capacity: 1000.0);
    assert_eq!(fired(of, 5), (5, 1000.0));
}

#[test]
fn a_transition_function_may_give_an_amount_too_small_as_it_may_give_none() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1000.0);
    b.capacity(vat, 2000.0);
    let well = b.quantitative_place::<f64>("Well");
    b.seed_amount(well, 2.0);
    let left = vat.put_by_function().at_most(1.0).named("back");
    let stir = b
        .transition("Stir", (), (left,), || (HALF_A_STEP,))
        .amount_arc(well.take(1.0).named("water"))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(stir).unwrap().unwrap();
    assert!(landed(&firing));
    assert_eq!(
        (net.level(vat).amount, net.level(well).amount),
        (1000.0, 1.0)
    );
}

/// So at a least above 0 that the amount meets: it is judged by its arc's
/// limits alone, never by whether it changes the number
/// (`rules/quantitative-places.md` 8, 38). Below the least it fails.
#[test]
fn an_amount_too_small_to_change_the_number_lands_at_a_least_it_meets() {
    for (least, lands) in [(HALF_A_STEP, true), (2.0 * HALF_A_STEP, false)] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, 1000.0);
        let left = vat.put_by_function().at_least(least).at_most(1.0);
        let stir = b
            .transition("Stir", (), (left.named("back"),), || (HALF_A_STEP,))
            .inline()
            .waits_for_launch()
            .id();
        let mut net = b.build().unwrap();
        net.fire(stir).unwrap();
        let firing = net.launch(stir, Value::None).unwrap();
        assert_eq!(landed(&firing), lands, "{least:e}");
        assert_eq!(net.level(vat).amount, 1000.0);
    }
}

// ----- a most of any ---------------------------------------------------------------

/// `Stir` takes `take` of a `Vat` that holds all an `f64` can, and its function
/// puts back `gives`, any amount: the firing, and what the place then holds.
fn turned(take: f64, gives: f64) -> (Firing, f64) {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, f64::MAX);
    let left = vat.put_by_function().at_most_any().named("back");
    let stir = b
        .transition("Stir", (), (left,), move || (gives,))
        .amount_arc(vat.take(take).named("out"))
        .inline()
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.fire(stir).unwrap();
    let firing = net.launch(stir, Value::None).unwrap();
    (firing, net.level(vat).amount)
}

/// The end of the range bounds the place, and a firing may put back all that it
/// took of a full one, or all the room its take leaves.
#[test]
fn with_any_for_its_most_an_amount_is_judged_by_what_it_adds_or_by_the_room_the_take_leaves() {
    let third = f64::MAX / 3.0;
    let (firing, holds) = turned(third, third);
    assert!(landed(&firing) && holds == f64::MAX);
    let (firing, holds) = turned(third, third + 1e299);
    assert!(!landed(&firing) && holds == f64::MAX);
    let failure = firing.outcome().and_then(Outcome::failure).unwrap();
    let said = failure.error.to_string();
    let took = petritype::text_of_a_real(third);
    let ends = format!("and has room for 0.0 beyond the {took} the firing took there");
    assert!(said.ends_with(&ends), "{said}");

    let take = 1e299;
    let left = f64::MAX - (f64::MAX - take);
    assert!(left > take);
    for (gives, lands) in [(left, true), (left.next_up(), false)] {
        let (firing, holds) = turned(take, gives);
        assert_eq!((landed(&firing), holds), (lands, f64::MAX));
    }
}
