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
    least: u64,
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
    // Its binding function, that it takes nothing, and the amount it names.
    assert_eq!(of_a_batch.matches("; also, ").count(), 2, "{of_a_batch}");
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

// ----- past the range -------------------------------------------------------------

const END: f64 = f64::MAX;
const LOWEST: i64 = i64::MIN;
const TOP: i64 = i64::MAX;

/// Declares `Vat`, which keeps `minimum`, has `capacity` and holds what lies
/// nearest to 1.
macro_rules! vat {
    ($b:expr, $one:expr, $minimum:expr, $capacity:expr) => {{
        let vat = $b.quantitative_place("Vat");
        let capacity = $capacity;
        $b.minimum(vat, $minimum);
        $b.seed_amount(
            vat,
            capacity.map_or($one, |most| if most < $one { most } else { $one }),
        );
        if let Some(capacity) = capacity {
            $b.capacity(vat, capacity);
        }
        vat
    }};
}

/// What a net is refused with whose batch transition `Bottle` does `$least` times
/// or more the `$way`, `take` or `put`, of `$amount` at a `vat!`, beside an order
/// it takes; `None` where the net is built.
macro_rules! moving {
    ($way:ident, $amount:expr, $least:expr, $one:expr, $minimum:expr, $capacity:expr) => {{
        let mut b = NetBuilder::new();
        let vat = vat!(b, $one, $minimum, $capacity);
        let orders = b.place::<String>("Orders");
        let order = TakeArc::new(orders).list_of(1).named("order");
        b.transition("Bottle", (order,), (), |_: Vec<Lent<String>>| ())
            .amount_arc(vat.$way($amount).named("syrup"))
            .batch_at_least($least);
        b.build().err().map(|refused| refused.to_string())
    }};
}

/// No firing could move one, whatever its place holds: a place with room for
/// less, one whose limits are as far apart as the amount or further, one with no
/// capacity and one that spans the range.
#[test]
fn an_amount_past_the_range_at_the_least_of_the_batch_is_refused_at_any_place() {
    let real = |way: &str, rest: &str| {
        Some(format!(
            "{way} arc \"syrup\" of transition \"Bottle\" on place \"Vat\": the amount is 1e+300 each \
             time, past 1.7976931348623157e+308, the end of the range of a real number, at its \
             least of 1000000000 times{rest}"
        ))
    };
    let whole = |way: &str, least: u64, rest: &str| {
        Some(format!(
            "{way} arc \"syrup\" of transition \"Bottle\" on place \"Vat\": the amount is \
             4611686018427387904 each time, past 9223372036854775807, the end of the range of a \
             whole number, at its least of {least} times{rest}"
        ))
    };
    let (taken, put) = (": no firing could take it", ": no firing could put it");
    const LEAST: u64 = 1_000_000_000;
    for (minimum, capacity) in [
        (0.0, None),
        (-END, None),
        (-END, Some(END)),
        (-1e308, Some(END)),
    ] {
        let takes = moving!(take, 1e300, LEAST, 1.0, minimum, capacity);
        assert_eq!(takes, real("input", taken));
        let puts = moving!(put, 1e300, LEAST, 1.0, minimum, capacity);
        assert_eq!(puts, real("output", put));
    }
    for (minimum, capacity) in [
        (0, None),
        (LOWEST, None),
        (LOWEST, Some(TOP)),
        (LOWEST, Some(0)),
    ] {
        let takes = moving!(take, 1_i64 << 62, 2, 1, minimum, capacity);
        assert_eq!(takes, whole("input", 2, taken));
        let puts = moving!(put, 1_i64 << 62, 2, 1, minimum, capacity);
        assert_eq!(puts, whole("output", 2, put));
    }

    // And more than the limits leave.
    let more = ", more than the capacity 5e+300 less the minimum 0.0";
    let takes = moving!(take, 1e300, LEAST, 1.0, 0.0, Some(5e300));
    assert_eq!(takes, real("input", &format!("{more}{taken}")));
    let puts = moving!(put, 1e300, LEAST, 1.0, 0.0, Some(5e300));
    assert_eq!(puts, real("output", &format!("{more}{put}")));
    let more = ", more than the capacity 10 less the minimum 0";
    let takes = moving!(take, 1_i64 << 62, 4, 1, 0, Some(10));
    assert_eq!(takes, whole("input", 4, &format!("{more}{taken}")));
    let puts = moving!(put, 1_i64 << 62, 4, 1, 0, Some(10));
    assert_eq!(puts, whole("output", 4, &format!("{more}{put}")));
}

#[test]
fn an_amount_that_is_the_end_of_the_range_at_the_least_of_the_batch_is_built() {
    for (minimum, capacity) in [(0.0, None), (0.0, Some(END)), (-END, Some(END))] {
        assert_eq!(moving!(take, END, 1, 1.0, minimum, capacity), None);
        assert_eq!(moving!(put, END, 1, 1.0, minimum, capacity), None);
        assert_eq!(moving!(put, END / 2.0, 2, 1.0, minimum, capacity), None);
    }
    for (minimum, capacity) in [(0, None), (0, Some(TOP)), (LOWEST, Some(TOP))] {
        assert_eq!(moving!(take, TOP, 1, 1, minimum, capacity), None);
        assert_eq!(moving!(put, TOP, 1, 1, minimum, capacity), None);
        assert_eq!(moving!(take, TOP / 7, 7, 1, minimum, capacity), None);
    }
    // Where it is more than the limits leave, it is written as the number it is.
    assert_eq!(
        moving!(take, TOP / 7, 7, 1, 0, Some(10)).expect("it is refused"),
        "input arc \"syrup\" of transition \"Bottle\" on place \"Vat\": the amount is \
         1317624576693539401 each time, 9223372036854775807 at its least of 7 times, more than \
         the capacity 10 less the minimum 0: no firing could take it"
    );
}

#[test]
fn every_amount_past_the_range_is_told_at_once() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let tank = b.quantitative_place::<f64>("Tank");
    b.transition("Bottle", (), (), || ())
        .amount_arc(vat.take(1 << 62).named("syrup"))
        .amount_arc(tank.put(1e308).named("crate"))
        .batch_at_least(2);
    assert_eq!(
        said(b.build().err()),
        "input arc \"syrup\" of transition \"Bottle\" on place \"Vat\": the amount is \
         4611686018427387904 each time, past 9223372036854775807, the end of the range of a whole \
         number, at its least of 2 times: no firing could take it; also, output arc \"crate\" of \
         transition \"Bottle\" on place \"Tank\": the amount is 1e+308 each time, past \
         1.7976931348623157e+308, the end of the range of a real number, at its least of 2 times: \
         no firing could put it"
    );
}

/// By the whole put, whatever it adds beyond the take, and from the first number
/// of times that is past the range.
#[test]
fn a_put_past_the_range_beside_a_take_there_is_refused() {
    let real = |put: f64, least: u64| {
        let mut b = NetBuilder::new();
        let vat = vat!(b, 1.0, 0.0, None);
        b.transition("Bottle", (), (), || ())
            .amount_arc(vat.take(1.0).named("syrup"))
            .amount_arc(vat.put(put).named("back"))
            .batch_at_least(least);
        b.build().err().map(|refused| refused.to_string())
    };
    assert_eq!(real(1e300, 179_769_313), None);
    assert_eq!(
        real(1e300, 179_769_314).expect("it is refused"),
        "output arc \"back\" of transition \"Bottle\" on place \"Vat\": the amount is 1e+300 each \
         time, past 1.7976931348623157e+308, the end of the range of a real number, at its least of \
         179769314 times: no firing could put it"
    );
    let whole = |take: i64| {
        let mut b = NetBuilder::new();
        let vat = vat!(b, 1, LOWEST, None);
        b.transition("Bottle", (), (), || ())
            .amount_arc(vat.take(take).named("syrup"))
            .amount_arc(vat.put(1 << 62).named("back"))
            .batch_at_least(2);
        said(b.build().err())
    };
    let past = |arc: &str| {
        format!(
            "{arc} of transition \"Bottle\" on place \"Vat\": the amount is 4611686018427387904 \
             each time, past 9223372036854775807, the end of the range of a whole number, at its \
             least of 2 times: no firing could "
        )
    };
    let put = past("output arc \"back\"") + "put it";
    assert_eq!(whole(1 << 61), put);
    let take = past("input arc \"syrup\"") + "take it";
    assert_eq!(whole(1 << 62), format!("{take}; also, {put}"));
}

/// The take is refused by itself, so what it leaves for the read is not told.
#[test]
fn a_take_past_the_range_beside_a_read_is_refused_at_a_place_that_spans_the_range() {
    let beside_a_read = |read: bool| {
        let mut b = NetBuilder::new();
        let vat = vat!(b, 1.0, -END, Some(END));
        let mut bottle = b.transition("Bottle", (), (), || ());
        bottle.amount_arc(vat.take(1e300).named("syrup"));
        if read {
            bottle.amount_arc(vat.read(1.0).named("gauge"));
        }
        bottle.batch_at_least(1_000_000_000);
        said(b.build().err())
    };
    assert_eq!(beside_a_read(true), beside_a_read(false));
    assert!(beside_a_read(true).ends_with("times: no firing could take it"));
}
