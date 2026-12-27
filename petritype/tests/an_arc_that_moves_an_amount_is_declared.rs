//! What an arc on a quantitative place may declare is judged as the net is
//! built, telling every reason at once: a fixed amount a firing could move,
//! asked for as what it is, and nothing that is not built yet. An amount of
//! another type, an arc without a name and a token's words on one do not
//! compile (`tests/ui`).

use petritype::{
    Amount, AmountArc, BindingFunction, BuildError, Candidates, Guard, Lent, Level, Net,
    NetBuilder, ResetArc, TakeArc,
};

/// What building the net is refused with.
fn refusal(built: Result<Net, BuildError>) -> String {
    built.expect_err("it is refused").to_string()
}

/// What one arc of `$amount`, made by `$way`, is refused with at a `Vat` that
/// holds 2, keeps 1 and has a capacity of 6; `None` where it is built.
macro_rules! at_vat {
    ($number:ty, $way:ident $amount:expr $(, $limit:ident: $value:expr)*) => {{
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount(vat, 2 as $number);
        b.minimum(vat, 1 as $number);
        b.capacity(vat, 6 as $number);
        $(b.$limit(vat, $value);)*
        b.transition("Pour", (), (), || ())
            .amount_arc(vat.$way($amount).named("syrup"));
        b.build().err().map(|refused| {
            let way = if stringify!($way) == "take" { "input" } else { "output" };
            let before = format!("{way} arc \"syrup\" of transition \"Pour\" on place \"Vat\": ");
            let said = refused.to_string();
            said.strip_prefix(&before).expect("it names the arc").to_owned()
        })
    }};
}

fn said(words: &str) -> Option<String> {
    Some(words.to_owned())
}

#[test]
fn an_amount_is_a_finite_number_above_0() {
    assert_eq!(
        at_vat!(i64, take 0),
        said("the amount is 0: an arc moves more than 0")
    );
    assert_eq!(
        at_vat!(i64, put - 2),
        said("the amount is -2: an arc moves more than 0")
    );
    assert_eq!(
        at_vat!(f64, put - 0.0),
        said("the amount is 0.0: an arc moves more than 0")
    );
    assert_eq!(
        at_vat!(f64, take f64::INFINITY),
        said("the amount is inf: a real number is finite")
    );
    assert_eq!(
        at_vat!(f64, put f64::NAN),
        said("the amount is nan: a real number is finite")
    );
}

#[test]
fn an_amount_is_no_more_than_lies_between_the_limits() {
    let between = "the amount is 6, more than the capacity 6 less the minimum 1";
    let never = format!("{between}: no firing could take it");
    assert_eq!(at_vat!(i64, take 6), Some(never));
    let below = format!("{between}: it would fit only while the place stands below its minimum");
    assert_eq!(at_vat!(i64, put 6), Some(below));
    for refused in [
        at_vat!(f64, take 5.000000000000001, tolerance: 0.1),
        at_vat!(f64, put 5.000000000000001, tolerance: 0.1),
    ] {
        let refused = refused.expect("compared exactly, whatever the tolerance");
        assert!(refused.contains("more than the capacity 6.0 less the minimum 1.0"));
    }
    assert_eq!((at_vat!(i64, take 5), at_vat!(i64, put 5)), (None, None));
    assert_eq!(
        (at_vat!(f64, take 5.0), at_vat!(f64, put 5.0)),
        (None, None)
    );

    // The difference of the limits may pass the range.
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.minimum(vat, i64::MIN);
    b.capacity(vat, i64::MAX);
    b.transition("Pour", (), (), || ())
        .amount_arc(vat.take(i64::MAX).named("syrup"));
    assert!(b.build().is_ok());
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.minimum(vat, 1);
    b.transition("Pour", (), (), || ())
        .amount_arc(vat.take(1 << 62).named("syrup"));
    assert!(b.build().is_ok(), "with no capacity nothing bounds it");
}

#[test]
fn an_amount_is_more_than_the_tolerance_of_the_place() {
    let nothing = said(
        "the amount 0.25 is no more than the tolerance 0.25 of quantitative place \"Vat\", and so \
         is nothing there",
    );
    assert_eq!(at_vat!(f64, take 0.25, tolerance: 0.25), nothing);
    assert_eq!(at_vat!(f64, put 0.25, tolerance: 0.25), nothing);
    assert_eq!(
        at_vat!(f64, take 0.25000000000000006, tolerance: 0.25),
        None
    );
}

#[test]
fn every_reason_is_told_at_once_in_the_order_of_the_arcs() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 2);
    let tank = b.quantitative_place::<f64>("Tank");
    b.capacity(tank, 1.0);
    b.transition("Pour", (), (), || ())
        .amount_arc(tank.put(2.0).named("mix"))
        .amount_arc(vat.take(0).named("syrup"))
        .amount_arc(vat.take(-1).named("more"));
    b.transition("Fill", (), (), || ())
        .amount_arc(vat.put(-3).named("back"));
    let refused = b.build().unwrap_err();
    assert!(matches!(&refused, BuildError::AmountArcsRefused { reasons } if reasons.len() == 5));
    assert_eq!(
        refused.to_string().split("; also, ").collect::<Vec<_>>(),
        [
            "input arc \"syrup\" of transition \"Pour\" on place \"Vat\": the amount is 0: an arc \
             moves more than 0",
            "input arc \"more\" of transition \"Pour\" on place \"Vat\": the amount is -1: an arc \
             moves more than 0",
            "output arc \"mix\" of transition \"Pour\" on place \"Tank\": the amount is 2.0, more \
             than the capacity 1.0 less the minimum 0.0: it would fit only while the place stands \
             below its minimum",
            "transition \"Pour\" has 2 arcs that take from place \"Vat\", \"syrup\", \"more\": one \
             transition has one such arc there, of the whole amount",
            "output arc \"back\" of transition \"Fill\" on place \"Vat\": the amount is -3: an arc \
             moves more than 0",
        ]
    );
}

#[test]
fn one_transition_has_one_arc_of_each_way_at_one_place() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.transition("Pour", (), (), || ())
        .amount_arc(vat.take(1).named("a"))
        .amount_arc(vat.take(2).named("b"))
        .amount_arc(vat.put(1).named("c"))
        .amount_arc(vat.put(2).named("d"));
    assert_eq!(
        refusal(b.build()),
        "transition \"Pour\" has 2 arcs that take from place \"Vat\", \"a\", \"b\": one transition \
         has one such arc there, of the whole amount; also, transition \"Pour\" has 2 arcs that put \
         into place \"Vat\", \"c\", \"d\": one transition has one such arc there, of the whole amount"
    );
}

#[test]
fn an_input_arc_and_an_output_arc_of_one_name_share_the_place() {
    let words = |put: &str| {
        format!(
            "transition \"Pour\" names \"water\" an input arc on place \"Vat\" and an output arc on \
             place {put:?}: where an arc moves an amount, two arcs of one name share their place"
        )
    };
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let tank = b.quantitative_place::<i64>("Tank");
    b.transition("Pour", (), (), || ())
        .amount_arc(vat.take(1).named("water"))
        .amount_arc(tank.put(1).named("water"));
    assert_eq!(refusal(b.build()), words("Tank"));

    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let slips = b.place::<u32>("Slips");
    b.transition("Pour", (), (slips.named("water"),), || (1,))
        .amount_arc(vat.take(1).named("water"));
    assert_eq!(refusal(b.build()), words("Slips"));

    let mut b = NetBuilder::new();
    let slips = b.place::<u32>("Slips");
    let vat = b.quantitative_place::<i64>("Vat");
    let slip = (TakeArc::new(slips).named("water"),);
    b.transition("Pour", slip, (), |_: Lent<u32>| ())
        .amount_arc(vat.put(1).named("water"));
    let words =
        "names \"water\" an input arc on place \"Slips\" and an output arc on place \"Vat\"";
    assert!(refusal(b.build()).contains(words));

    // One of tokens and one of tokens may, and so may two at one place.
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let slips = b.place::<u32>("Slips");
    let done = b.place::<u32>("Done");
    let slip = (TakeArc::new(slips).named("slip"),);
    b.transition("Pour", slip, (done.named("slip"),), |slip: Lent<u32>| {
        (*slip,)
    })
    .amount_arc(vat.take(1).named("water"))
    .amount_arc(vat.put(1).named("water"));
    assert!(b.build().is_ok());
}

/// A name is one arc's among the inputs, and no parameter's, whichever kind of
/// place each arc is on.
#[test]
fn the_names_of_a_transition_s_inputs_are_all_its_arcs() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let slips = b.place::<u32>("Slips");
    let slip = (TakeArc::new(slips).named("syrup"),);
    b.transition("Pour", slip, (), |_: Lent<u32>| ())
        .amount_arc(vat.take(1).named("syrup"));
    let refused = b.build().unwrap_err();
    assert!(matches!(
        &refused,
        BuildError::DuplicateArcName { direction: "input", name, .. } if name == "syrup"
    ));

    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let slips = b.place::<u32>("Slips");
    b.transition("Pour", (), (slips.named("mix"),), || (1,))
        .amount_arc(vat.put(1).named("mix"));
    assert!(matches!(
        b.build().unwrap_err(),
        BuildError::DuplicateArcName {
            direction: "output",
            ..
        }
    ));

    let mut b = NetBuilder::new();
    b.param("syrup", 1_u32);
    let vat = b.quantitative_place::<i64>("Vat");
    b.transition("Pour", (), (), || ())
        .amount_arc(vat.take(1).named("syrup"));
    assert!(matches!(
        b.build().unwrap_err(),
        BuildError::InputNamedAsParam { name, .. } if name == "syrup"
    ));

    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.transition("Pour", (), (), || ())
        .amount_arc(vat.take(1).named(""));
    assert!(matches!(
        b.build().unwrap_err(),
        BuildError::EmptyName { .. }
    ));
}

#[test]
fn no_number_of_tokens_follows_an_amount() {
    for passes_on in [false, true] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let out = b.place::<u32>("Out");
        let arc = out.named("out");
        let arc = if passes_on {
            arc.passing_on("syrup")
        } else {
            arc.as_many_as("syrup")
        };
        b.transition("Pour", (), (arc,), || (vec![1_u32],))
            .amount_arc(vat.take(1).named("syrup"));
        let refused = refusal(b.build());
        let words = "takes an amount and no tokens: a number of tokens follows no amount";
        assert!(refused.contains(words), "{refused}");
    }
}

#[test]
fn an_amount_on_a_batch_transition_is_not_built_yet() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let crates = b.quantitative_place::<i64>("Crates");
    b.transition("Bottle", (), (), || ())
        .amount_arc(crates.put(1).named("crate"))
        .amount_arc(vat.take(1).named("syrup"))
        .batch();
    assert_eq!(
        refusal(b.build()),
        "transition \"Bottle\" fires in batches, but input arc \"syrup\", output arc \"crate\" move \
         an amount; an amount on a batch transition is not built yet"
    );
}

#[test]
fn a_binding_function_that_asks_for_the_arc_and_a_key_of_it_are_refused() {
    let refused = |declare: &dyn Fn(&mut petritype::TransitionBuilder<'_>)| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let orders = b.place::<String>("Orders");
        b.key(orders, "size", |order: &String| order.len() as i64);
        let order = (TakeArc::new(orders).named("order"),);
        let mut pour = b.transition("Pour", order, (), |_: Lent<String>| ());
        declare(pour.amount_arc(vat.take(1).named("syrup")));
        refusal(b.build())
    };
    let before = "input arc \"syrup\" of transition \"Pour\" on place \"Vat\": the";
    let standard = refused(&|pour| {
        pour.binding_function(BindingFunction::as_much_as_fits("syrup"));
    });
    let words = "binding function \"as_much_as_fits\" of its transition names it, and decides arcs \
                 that take all tokens, or an amount by the amount's own name";
    assert_eq!(standard, format!("{before} {words}"));
    let own = refused(&|pour| {
        pour.binding_function(BindingFunction::function(
            "share",
            ("syrup",),
            (),
            |_: &Level<i64>| Some(()),
        ));
    });
    let words = "binding function \"share\" of its transition asks for it as `&Level<i64>`, and the \
                 place holds a whole number: take it as `&AmountArc<i64>`";
    assert_eq!(own, format!("{before} {words}"));
    let key = refused(&|pour| {
        pour.guard(Guard::same_key(("order", "size"), ("syrup", "size")));
    });
    assert_eq!(
        key,
        format!(
            "{before} guard of its transition pairs it by key \"size\", and an amount has no key"
        )
    );
}

#[test]
fn a_binding_function_that_asks_for_an_output_arc_of_an_amount_is_refused_as_for_an_input_arc() {
    fn share<'a>(
        orders: Candidates<'a, String>,
        _: &Level<i64>,
        _: &Level<i64>,
    ) -> Option<(Vec<&'a String>,)> {
        Some((orders.to_vec(),))
    }
    let refused = |takes_syrup: bool| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 3);
        let tank = b.quantitative_place::<i64>("Tank");
        let orders = b.place::<String>("Orders");
        let mut pour = b.transition(
            "Pour",
            (ResetArc::new(orders).named("orders"),),
            (),
            |_: Vec<Lent<String>>| (),
        );
        if takes_syrup {
            pour.amount_arc(vat.take(1).named("syrup"));
        }
        pour.amount_arc(vat.put(1).named("syrup"))
            .amount_arc(tank.put(1).named("mix"))
            .binding_function(BindingFunction::function(
                "share",
                ("orders", "syrup", "mix"),
                ("orders",),
                share,
            ));
        refusal(b.build())
    };
    let said = "the binding function \"share\" of its transition asks for it as `&Level<i64>`, and \
                the place holds a whole number: take it as `&AmountArc<i64>`";
    let mix = format!("output arc \"mix\" of transition \"Pour\" on place \"Tank\": {said}");
    let syrup = |way| {
        format!("{way} arc \"syrup\" of transition \"Pour\" on place \"Vat\": {said}; also, {mix}")
    };
    assert_eq!(refused(false), syrup("output"));
    // An input arc of the same name shares the place: the name is told once.
    assert_eq!(refused(true), syrup("input"));
}

#[test]
fn the_transition_function_asks_for_an_arc_that_takes_a_number_of_the_place_s_type() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    let tank = b.quantitative_place::<f64>("Tank");
    let asks = (Amount::<i64>::named("syrup"), Amount::<f64>::named("mix"));
    b.transition("Pour", asks, (), |_: AmountArc<i64>, _: AmountArc<f64>| ())
        .amount_arc(vat.take(1.0).named("syrup"))
        .amount_arc(tank.put(1.0).named("mix"));
    assert_eq!(
        refusal(b.build()),
        "input arc \"syrup\" of transition \"Pour\" on place \"Vat\": the transition function asks \
         for it as Amount::<i64>, and the place holds a real number: ask with Amount::<f64>; also, \
         the transition function of transition \"Pour\" asks for the amount of input arc \"mix\", \
         and no arc of that name takes, reads or surveys an amount"
    );
}

/// A guard and a priority function are checked as they are for tokens.
#[test]
fn a_guard_asks_for_an_amount_arc_of_the_place_s_type() {
    let refused = |guard: Guard| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        let tank = b.quantitative_place::<f64>("Tank");
        b.transition("Pour", (), (), || ())
            .amount_arc(vat.take(1.0).named("syrup"))
            .amount_arc(tank.put(1.0).named("mix"))
            .guard(guard);
        refusal(b.build())
    };
    let whole = refused(Guard::function("deep", ("syrup",), |_: &AmountArc<i64>| {
        true
    }));
    assert!(whole.contains("AmountArc<f64>"), "{whole}");
    let number = refused(Guard::function("deep", ("syrup",), |_: &f64| true));
    assert!(number.contains("AmountArc<f64>"), "{number}");
    let put = refused(Guard::function("deep", ("mix",), |_: &AmountArc<f64>| true));
    assert!(put.contains("\"mix\""), "{put}");
}

/// The checks that a net's tokens cannot go round, and that no transition
/// fires for nothing, count an amount as they do a token.
#[test]
fn an_arc_that_takes_an_amount_counts_as_one_that_takes_for_sure() {
    let stage = |back: bool| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let tank = b.quantitative_place::<i64>("Tank");
        b.transition("Pour", (), (), || ())
            .amount_arc(vat.take(1).named("in"))
            .amount_arc(tank.put(1).named("out"));
        if back {
            b.transition("Back", (), (), || ())
                .amount_arc(tank.take(1).named("in"))
                .amount_arc(vat.put(1).named("out"));
        }
        b.assert_acyclic();
        b.assert_no_source_transitions();
        b.build()
    };
    assert!(stage(false).is_ok());
    let cycle = stage(true).unwrap_err();
    assert!(matches!(cycle, BuildError::Cycle { .. }), "{cycle}");

    let mut b = NetBuilder::new();
    let tank = b.quantitative_place::<i64>("Tank");
    b.transition("Fill", (), (), || ())
        .amount_arc(tank.put(1).named("out"));
    b.assert_no_source_transitions();
    assert!(matches!(
        b.build().unwrap_err(),
        BuildError::SourceTransition { .. }
    ));
}

#[test]
#[should_panic(expected = "amount_arc")]
fn an_arc_on_a_place_of_another_net_panics_as_every_arc_does() {
    let mut other = NetBuilder::new();
    let vat = other.quantitative_place::<i64>("Vat");
    let mut b = NetBuilder::new();
    b.quantitative_place::<i64>("Tank");
    b.transition("Pour", (), (), || ())
        .amount_arc(vat.take(1).named("syrup"));
}
