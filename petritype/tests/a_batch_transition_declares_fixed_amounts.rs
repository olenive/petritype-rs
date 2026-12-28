//! What a batch transition may declare on quantitative places is judged as the
//! net is built: arcs of fixed amounts alone, each judged at the least of the
//! batch.

use petritype::{
    AmountArc, BindingFunction, BuildError, FixedAmountArc, Guard, Lent, NamedArc, NetBuilder,
    QuantityRef, ReadArc, TakeArc,
};

type Arc = NamedArc<FixedAmountArc<i64>>;

/// What building the batch transition `Bottle` with `arcs` is refused with,
/// `None` where it is built: at `Vat`, which holds 5 and has `capacity`. It takes
/// an order from `Orders` too where `orders`, and does itself `least` times or
/// more.
fn bottle(
    capacity: Option<i64>,
    orders: bool,
    least: u32,
    arcs: impl FnOnce(QuantityRef<i64>) -> Vec<Arc>,
) -> Option<BuildError> {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 5);
    if let Some(capacity) = capacity {
        b.capacity(vat, capacity);
    }
    let waiting = b.place::<String>("Orders");
    let arcs = arcs(vat);
    if orders {
        let order = TakeArc::new(waiting).list_of(1).named("order");
        let mut bottle = b.transition("Bottle", (order,), (), |_: Vec<Lent<String>>| ());
        bottle.batch_at_least(least);
        for arc in arcs {
            bottle.amount_arc(arc);
        }
    } else {
        let mut bottle = b.transition("Bottle", (), (), || ());
        bottle.batch_at_least(least);
        for arc in arcs {
            bottle.amount_arc(arc);
        }
    }
    b.build().err()
}

/// The words of a refusal.
fn said(refused: Option<BuildError>) -> String {
    refused.expect("it is refused").to_string()
}

// ----- accepted -------------------------------------------------------------------

#[test]
fn an_arc_of_a_fixed_amount_stands_beside_one_that_takes_an_amount_or_tokens() {
    let arcs: [fn(QuantityRef<i64>) -> Arc; 5] = [
        |vat| vat.put(2).named("crate"),
        |vat| vat.read(1).named("gauge"),
        |vat| vat.survey().named("rest"),
        |vat| vat.survey().at_least(2).named("rest"),
        |vat| vat.inhibit_from(8).named("full"),
    ];
    for arc in arcs {
        let beside = bottle(None, false, 1, |vat| {
            vec![vat.take(3).named("syrup"), arc(vat)]
        });
        assert!(beside.is_none(), "{beside:?}");
        let beside = bottle(None, true, 1, |vat| vec![arc(vat)]);
        assert!(beside.is_none(), "{beside:?}");
    }
}

#[test]
fn a_batch_transition_may_have_no_transition_function() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.transition_no_function("Pump")
        .amount_arc(vat.take(3).named("syrup"))
        .batch();
    assert!(b.build().is_ok());
}

// ----- refused --------------------------------------------------------------------

#[test]
fn an_arc_that_takes_a_number_of_tokens_or_an_amount_is_asked_for() {
    let arcs: [fn(QuantityRef<i64>) -> Arc; 2] = [
        |vat| vat.read(1).named("gauge"),
        |vat| vat.put(1).named("crate"),
    ];
    for arc in arcs {
        assert_eq!(
            said(bottle(None, false, 1, |vat| vec![arc(vat)])),
            "transition \"Bottle\" fires in batches, and takes no number of tokens and no amount: \
             its times are counted in the tokens or the amounts each time takes, so declare an arc \
             that takes a number, a TakeArc with list_of, or a fixed amount, take(n) on the \
             place's handle"
        );
    }
}

#[test]
fn a_named_amount_is_refused_telling_every_arc() {
    let rest = "a batch firing moves what each arc declares, multiplied by its times, and no \
                binding function gives it an amount. Declare a number, take(n) or put(n)";
    let named = |vat: QuantityRef<i64>| vat.take_named("x").named("syrup");
    assert_eq!(
        said(bottle(None, true, 1, |vat| vec![
            named(vat),
            vat.put_named("x").named("crate")
        ])),
        format!(
            "transition \"Bottle\" fires in batches, and input arc \"syrup\" and output arc \
             \"crate\" name their amount: {rest}"
        )
    );
    assert_eq!(
        said(bottle(None, false, 1, |vat| vec![named(vat)])),
        format!(
            "transition \"Bottle\" fires in batches, and input arc \"syrup\" names its amount: \
             {rest}"
        )
    );
}

#[test]
fn a_binding_function_is_refused_with_the_amount_it_would_give() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.transition("Bottle", (), (), || ())
        .amount_arc(vat.take_named("x").named("syrup"))
        .binding_function(BindingFunction::as_much_as_fits("x"))
        .batch();
    let told = said(b.build().err());
    assert!(told.contains("a batch transition declares none"), "{told}");
    let named = "; also, transition \"Bottle\" fires in batches, and input arc \"syrup\" names its \
                 amount: a batch firing moves what each arc declares, multiplied by its times, and no binding function gives it an amount. \
                 Declare a number, take(n) or put(n)";
    assert!(told.ends_with(named), "{told}");
}

/// What its binding function gives is not asked about: a batch firing is given
/// no amount. On any other transition this one is refused, since nothing bounds
/// what is put.
#[test]
fn a_binding_function_that_could_give_no_amount_is_told_of_the_batch_alone() {
    let told = |batch: bool| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let mut fill = b.transition("Fill", (), (), || ());
        fill.amount_arc(vat.put_named("x").named("crate"))
            .binding_function(BindingFunction::as_much_as_fits("x"));
        if batch {
            fill.batch();
        }
        said(b.build().err())
    };
    let alone = told(false);
    let of_a_batch = told(true);
    assert!(!of_a_batch.contains(&alone), "{of_a_batch}");
    assert_eq!(of_a_batch.matches("; also, ").count(), 1, "{of_a_batch}");
}

#[test]
fn an_amount_left_to_the_transition_function_is_refused() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let tank = b.quantitative_place::<f64>("Tank");
    let orders = b.place::<String>("Orders");
    let order = TakeArc::new(orders).list_of(1).named("order");
    let mix = vat.put_by_function().at_most(1).named("mix");
    let rest = tank.put_by_function().at_most(1.0).named("rest");
    b.transition("Bottle", (order,), (mix, rest), |_: Vec<Lent<String>>| {
        (1_i64, 1.0_f64)
    })
    .batch();
    let why = "it leaves its amount to the transition function, and a batch transition moves fixed \
               amounts, each multiplied by its times: declare a number, put";
    assert_eq!(
        said(b.build().err()),
        format!(
            "output arc \"mix\" of transition \"Bottle\" on place \"Vat\": {why}(2); also, output \
             arc \"rest\" of transition \"Bottle\" on place \"Tank\": {why}(2.0)"
        )
    );
}

#[test]
fn a_guard_that_names_an_amount_is_refused() {
    let built = |guard: Guard| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let orders = b.place::<String>("Orders");
        let order = TakeArc::new(orders).list_of(1).named("order");
        b.transition("Bottle", (order,), (), |_: Vec<Lent<String>>| ())
            .amount_arc(vat.take(3).named("syrup"))
            .guard(guard)
            .batch();
        b.build().err()
    };
    let plenty = || Guard::function("plenty", ("syrup",), |_: &AmountArc<i64>| true);
    let every = || Guard::function("every", ("order",), |_: &[&String]| true);
    for guard in [plenty(), Guard::all_of([every(), plenty()])] {
        assert_eq!(
            said(built(guard)),
            "transition \"Bottle\" fires in batches, and its guard \"plenty\" names input arc \
             \"syrup\", of an amount: a guard is asked of each time of a batch firing on its own, \
             and what it would be handed of an amount there is not settled. Declare at_least on an \
             arc that surveys the place, or a minimum on the place"
        );
    }
    assert!(built(every()).is_none(), "one that names tokens alone");
}

#[test]
fn what_the_least_of_the_batch_could_never_move_is_refused() {
    type Case = (bool, fn(QuantityRef<i64>) -> Vec<Arc>, &'static str);
    let cases: [Case; 4] = [
        (
            false,
            |vat| vec![vat.take(3).named("syrup")],
            "input arc \"syrup\" of transition \"Bottle\" on place \"Vat\": the amount is 3 each \
             time, 12 at its least of 4 times, more than the capacity 10 less the minimum 0: no \
             firing could take it",
        ),
        (
            true,
            |vat| vec![vat.put(3).named("back")],
            "output arc \"back\" of transition \"Bottle\" on place \"Vat\": the amount is 3 each \
             time, 12 at its least of 4 times, more than the capacity 10 less the minimum 0: it \
             would fit only while the place stands below its minimum",
        ),
        (
            false,
            |vat| vec![vat.take(2).named("syrup"), vat.read(3).named("gauge")],
            "transition \"Bottle\" takes 2 each time, 8 at its least of 4 times, and reads 3 at \
             place \"Vat\", along arcs \"syrup\" and \"gauge\", more than the capacity 10 in all: \
             no firing could do both",
        ),
        (
            false,
            |vat| {
                vec![
                    vat.take(2).named("syrup"),
                    vat.survey().at_least(3).named("rest"),
                ]
            },
            "transition \"Bottle\" surveys at least 3 at place \"Vat\", along arc \"rest\", where \
             its other arcs there leave no more than 2 of the capacity 10 at its least of 4 times: \
             no firing could do both",
        ),
    ];
    for (orders, arcs, words) in cases {
        assert_eq!(said(bottle(Some(10), orders, 4, arcs)), words);
        let fewer = bottle(Some(10), orders, 3, arcs);
        assert!(fewer.is_none(), "{fewer:?}");
    }
}

#[test]
fn a_read_acts_once_and_is_not_multiplied() {
    let read = bottle(Some(10), true, 4, |vat| vec![vat.read(9).named("gauge")]);
    assert!(read.is_none(), "{read:?}");
}

#[test]
fn one_time_s_amount_is_what_the_tolerance_is_compared_with() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1.0);
    b.absolute_tolerance(vat, 0.1);
    b.transition("Bottle", (), (), || ())
        .amount_arc(vat.take(0.1).named("syrup"))
        .batch_at_least(5);
    let told = said(b.build().err());
    let words =
        "the amount 0.1 is no more than the absolute tolerance 0.1 of quantitative place \"Vat\"";
    assert!(told.contains(words), "{told}");
}

/// The amounts of a read arc of tokens beside an amount are counted by the
/// amount.
#[test]
fn a_read_arc_of_tokens_beside_an_arc_that_takes_an_amount_is_accepted() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let recipes = b.place::<String>("Recipes");
    let recipe = ReadArc::new(recipes).named("recipe");
    b.transition("Bottle", (recipe,), (), |_: &String| ())
        .amount_arc(vat.take(3).named("syrup"))
        .batch();
    assert!(b.build().is_ok());
}

/// A refusal writes numbers of the place's kind, and an infinity is none.
#[test]
fn a_real_amount_past_the_range_at_the_least_of_the_batch_is_told_as_its_end() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.capacity(vat, 5e300);
    b.transition("Bottle", (), (), || ())
        .amount_arc(vat.take(1e300).named("syrup"))
        .batch_at_least(1_000_000_000);
    assert_eq!(
        said(b.build().err()),
        "input arc \"syrup\" of transition \"Bottle\" on place \"Vat\": the amount is 1e+300 each \
         time, 1.7976931348623157e+308 at its least of 1000000000 times, more than the capacity \
         5e+300 less the minimum 0.0: no firing could take it"
    );
}
