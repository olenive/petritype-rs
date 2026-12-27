//! What an arc that reads, surveys or is inhibited by an amount may declare is
//! judged as the net is built, telling every reason at once: `read(5)`,
//! `survey()` and `inhibit_from(5)` on the place's handle. An amount of
//! another type, a survey's least on another arc and a token's words on one do
//! not compile (`tests/ui`).

use petritype::{
    Amount, AmountArc, BindingFunction, BuildError, Guard, Lent, Level, Net, NetBuilder, Priority,
    TakeArc, TransitionBuilder,
};

/// What building the net is refused with.
fn refusal(built: Result<Net, BuildError>) -> String {
    built.expect_err("it is refused").to_string()
}

/// What building `Look` is refused with, `None` where it is built: its arcs
/// `$name` are `$arc`, at a `Vat` that holds 2, keeps 1 and has a capacity of
/// 6, but for what `$limit` declares.
macro_rules! look {
    ($number:ty, |$vat:ident| [$($arc:expr => $name:literal),*] $(, $limit:ident: $value:expr)*) => {{
        let mut b = NetBuilder::new();
        let $vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount($vat, 2 as $number);
        b.minimum($vat, 1 as $number);
        b.capacity($vat, 6 as $number);
        $(b.$limit($vat, $value);)*
        b.transition("Look", (), (), || ())$(.amount_arc($arc.named($name)))*;
        b.build().err().map(|refused| refused.to_string())
    }};
}

/// [`look`] of one arc, `gauge`, without the words before the reason.
macro_rules! alone {
    ($number:ty, |$vat:ident| $arc:expr $(, $limit:ident: $value:expr)*) => {{
        look!($number, |$vat| [$arc => "gauge"] $(, $limit: $value)*).map(|said| {
            let before = "input arc \"gauge\" of transition \"Look\" on place \"Vat\": ";
            said.strip_prefix(before).expect("it names the arc").to_owned()
        })
    }};
}

fn said(words: &str) -> Option<String> {
    Some(words.to_owned())
}

#[test]
fn an_amount_read_is_a_finite_number_above_0() {
    let above_0 = |shown: &str| said(&format!("the amount is {shown}: an arc reads more than 0"));
    assert_eq!(alone!(i64, |vat| vat.read(0)), above_0("0"));
    assert_eq!(alone!(i64, |vat| vat.read(-2)), above_0("-2"));
    assert_eq!(alone!(f64, |vat| vat.read(-0.0)), above_0("0.0"));
    assert_eq!(
        alone!(f64, |vat| vat.read(f64::INFINITY)),
        said("the amount is inf: a real number is finite")
    );
}

#[test]
fn an_inhibitor_s_amount_is_a_finite_number_above_0() {
    let above_0 = |shown: &str| {
        said(&format!(
            "the amount is {shown}: an inhibitor arc's amount is above 0"
        ))
    };
    assert_eq!(alone!(i64, |vat| vat.inhibit_from(0)), above_0("0"));
    assert_eq!(alone!(i64, |vat| vat.inhibit_from(-2)), above_0("-2"));
    assert_eq!(alone!(f64, |vat| vat.inhibit_from(-0.0)), above_0("0.0"));
    assert_eq!(
        alone!(f64, |vat| vat.inhibit_from(f64::NAN)),
        said("the amount is nan: a real number is finite")
    );
}

#[test]
fn an_amount_read_is_no_more_than_the_capacity_whatever_the_minimum() {
    assert_eq!(alone!(i64, |vat| vat.read(6)), None);
    assert_eq!(
        alone!(i64, |vat| vat.read(7)),
        said("the amount is 7, more than the capacity 6: no firing could read it")
    );
    assert_eq!(
        alone!(f64, |vat| vat.read(6.000_000_000_000_001), tolerance: 0.1),
        said(
            "the amount is 6.000000000000001, more than the capacity 6.0: no firing could read it"
        ),
        "compared exactly, whatever the tolerance"
    );
    assert_eq!(
        alone!(i64, |vat| vat.inhibit_from(7)),
        None,
        "an inhibitor arc is not judged against the limits"
    );

    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.transition("Look", (), (), || ())
        .amount_arc(vat.take(1 << 40).named("syrup"))
        .amount_arc(vat.read(1 << 62).named("gauge"));
    assert!(b.build().is_ok(), "with no capacity nothing bounds it");
}

#[test]
fn an_amount_the_tolerance_covers_is_nothing_and_a_least_is_only_a_threshold() {
    let nothing = said(
        "the amount 0.25 is no more than the tolerance 0.25 of quantitative place \"Vat\", and so \
         is nothing there",
    );
    assert_eq!(alone!(f64, |vat| vat.read(0.25), tolerance: 0.25), nothing);
    assert_eq!(
        alone!(f64, |vat| vat.inhibit_from(0.25), tolerance: 0.25),
        nothing
    );
    assert_eq!(
        alone!(f64, |vat| vat.survey().at_least(0.25), tolerance: 0.25),
        None
    );
}

#[test]
fn a_survey_may_declare_a_least_no_more_than_the_capacity() {
    assert_eq!(alone!(i64, |vat| vat.survey()), None);
    for at_least in [0, 6, -3] {
        assert_eq!(alone!(i64, |vat| vat.survey().at_least(at_least)), None);
    }
    assert_eq!(alone!(f64, |vat| vat.survey().at_least(1.5)), None);
    assert_eq!(
        alone!(i64, |vat| vat.survey().at_least(7)),
        said("the at_least is 7, more than the capacity 6: no firing could survey it")
    );
    assert_eq!(
        alone!(f64, |vat| vat.survey().at_least(f64::NAN)),
        said("the at_least is nan: a real number is finite")
    );
}

#[test]
fn what_one_transition_s_arcs_need_together_fits_the_capacity() {
    let fits = look!(i64, |vat| [vat.take(3) => "syrup", vat.read(3) => "gauge"]);
    assert_eq!(fits, None);
    assert_eq!(
        look!(i64, |vat| [vat.take(4) => "syrup", vat.read(3) => "gauge"]),
        said(
            "transition \"Look\" takes 4 and reads 3 at place \"Vat\", along arcs \"syrup\" and \
             \"gauge\", more than the capacity 6 in all: no firing could do both"
        )
    );
    let fits = look!(i64, |vat| [vat.take(3) => "syrup", vat.survey().at_least(3) => "rest"]);
    assert_eq!(fits, None);
    assert_eq!(
        look!(i64, |vat| [vat.survey().at_least(4) => "rest", vat.take(3) => "syrup"]),
        said(
            "transition \"Look\" surveys at least 4 at place \"Vat\", along arc \"rest\", where \
             its other arcs there leave no more than 3 of the capacity 6: no firing could do both"
        )
    );
    let all = |at_least| {
        look!(i64, |vat| [
            vat.take(2) => "syrup", vat.read(3) => "gauge", vat.survey().at_least(at_least) => "rest"
        ])
    };
    assert_eq!(all(1), None);
    let refused = all(2).expect("one more than they leave");
    assert!(refused.contains("leave no more than 1 of the capacity 6"));
    // Subtracted as a firing is judged, and compared exactly.
    let syrup = |amount: f64| {
        look!(f64, |vat| [vat.take(amount) => "syrup", vat.read(0.3) => "gauge"],
            minimum: 0.0, tolerance: 0.1)
    };
    assert_eq!(syrup(5.7), None);
    let refused = syrup(5.700_000_000_000_001).expect("a step past it");
    assert!(
        refused.contains("in all: no firing could do both"),
        "{refused}"
    );
}

#[test]
fn one_transition_has_one_arc_of_each_kind_at_one_place() {
    let one_of_each = look!(i64, |vat| [
        vat.take(1) => "a", vat.read(1) => "b", vat.survey() => "c", vat.inhibit_from(5) => "d",
        vat.put(1) => "e"
    ]);
    assert_eq!(one_of_each, None);
    let refused = look!(i64, |vat| [
        vat.read(1) => "a", vat.read(2) => "b", vat.survey() => "c", vat.survey() => "d",
        vat.inhibit_from(1) => "e", vat.inhibit_from(4) => "f"
    ])
    .expect("two of each");
    assert_eq!(
        refused.split("; also, ").collect::<Vec<_>>(),
        [
            "transition \"Look\" has 2 arcs that read a number at place \"Vat\", \"a\", \"b\": one \
             transition has one such arc there, of the largest amount",
            "transition \"Look\" has 2 arcs that survey place \"Vat\", \"c\", \"d\": one \
             transition has one such arc there",
            "transition \"Look\" has 2 arcs that are inhibited by place \"Vat\", \"e\", \"f\": one \
             transition has one such arc there, of the smallest amount",
        ]
    );
}

#[test]
fn what_arcs_need_together_is_judged_only_of_arcs_that_may_stand_there() {
    let refused = look!(i64, |vat| [
        vat.take(5) => "syrup", vat.read(6) => "a", vat.read(6) => "b"
    ])
    .expect("two that read");
    assert!(
        refused.starts_with("transition \"Look\" has 2 arcs that read a number"),
        "{refused}"
    );
    assert!(!refused.contains("; also, "), "{refused}");
    let refused = look!(i64, |vat| [vat.take(5) => "syrup", vat.read(7) => "gauge"]);
    let refused = refused.expect("it reads more than the capacity");
    assert!(!refused.contains("; also, "), "{refused}");
}

/// Each arc in the order declared, then its places together, and then the
/// next transition's.
#[test]
fn every_reason_is_told_at_once() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.capacity(vat, 6);
    let keg = b.quantitative_place::<i64>("Keg");
    b.capacity(keg, 6);
    b.transition("Look", (), (), || ())
        .amount_arc(keg.put(7).named("back"))
        .amount_arc(vat.read(0).named("low"))
        .amount_arc(keg.read(4).named("gauge"))
        .amount_arc(keg.take(3).named("beer"))
        .amount_arc(vat.inhibit_from(-1).named("full"))
        .amount_arc(vat.read(1).named("high"));
    b.transition("Taste", (), (), || ())
        .amount_arc(keg.read(4).named("gauge"))
        .amount_arc(keg.survey().at_least(3).named("rest"));
    assert_eq!(
        refusal(b.build()).split("; also, ").collect::<Vec<_>>(),
        [
            "input arc \"low\" of transition \"Look\" on place \"Vat\": the amount is 0: an arc \
             reads more than 0",
            "input arc \"full\" of transition \"Look\" on place \"Vat\": the amount is -1: an \
             inhibitor arc's amount is above 0",
            "output arc \"back\" of transition \"Look\" on place \"Keg\": the amount is 7, more \
             than the capacity 6 less the minimum 0: it would fit only while the place stands \
             below its minimum",
            "transition \"Look\" has 2 arcs that read a number at place \"Vat\", \"low\", \
             \"high\": one transition has one such arc there, of the largest amount",
            "transition \"Taste\" surveys at least 3 at place \"Keg\", along arc \"rest\", where \
             its other arcs there leave no more than 2 of the capacity 6: no firing could do both",
        ]
    );
}

#[test]
fn an_arc_that_reads_and_an_output_arc_of_one_name_share_the_place() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let tank = b.quantitative_place::<i64>("Tank");
    b.transition("Look", (), (), || ())
        .amount_arc(vat.read(1).named("water"))
        .amount_arc(tank.put(1).named("water"));
    let refused = refusal(b.build());
    let words = "where an arc moves an amount, two arcs of one name share their place";
    assert!(refused.contains(words), "{refused}");
}

/// A name is one arc's among the inputs, and no parameter's, whatever the arc
/// does.
#[test]
fn the_names_of_a_transition_s_inputs_are_all_its_arcs() {
    type Declare = fn(&mut TransitionBuilder<'_>, petritype::QuantityRef<i64>);
    let arcs: [Declare; 3] = [
        |look, vat| {
            look.amount_arc(vat.read(1).named("gauge"));
        },
        |look, vat| {
            look.amount_arc(vat.survey().named("gauge"));
        },
        |look, vat| {
            look.amount_arc(vat.inhibit_from(1).named("gauge"));
        },
    ];
    for declare in arcs {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        declare(
            b.transition("Look", (), (), || ())
                .amount_arc(vat.take(1).named("gauge")),
            vat,
        );
        assert!(matches!(
            b.build().unwrap_err(),
            BuildError::DuplicateArcName { direction: "input", name, .. } if name == "gauge"
        ));
        let mut b = NetBuilder::new();
        b.param("gauge", 1_u32);
        let vat = b.quantitative_place::<i64>("Vat");
        declare(&mut b.transition("Look", (), (), || ()), vat);
        assert!(matches!(
            b.build().unwrap_err(),
            BuildError::InputNamedAsParam { name, .. } if name == "gauge"
        ));
    }
}

#[test]
fn the_transition_function_asks_for_a_read_and_a_survey_of_the_place_s_type() {
    let asks = |survey: bool| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, 2.0);
        let mut look = b.transition(
            "Look",
            (Amount::<f64>::named("gauge"),),
            (),
            |_: AmountArc<f64>| (),
        );
        if survey {
            look.amount_arc(vat.survey().named("gauge"));
        } else {
            look.amount_arc(vat.read(1.0).named("gauge"));
        }
        b.build()
    };
    assert!(asks(false).is_ok() && asks(true).is_ok());

    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    let asks = (Amount::<i64>::named("gauge"), Amount::<i64>::named("rest"));
    b.transition("Look", asks, (), |_: AmountArc<i64>, _: AmountArc<i64>| ())
        .amount_arc(vat.read(1.0).named("gauge"))
        .amount_arc(vat.survey().named("rest"));
    let refused = refusal(b.build());
    for arc in ["gauge", "rest"] {
        let words = format!(
            "input arc {arc:?} of transition \"Look\" on place \"Vat\": the transition function \
             asks for it as Amount::<i64>, and the place holds a real number: ask with \
             Amount::<f64>"
        );
        assert!(refused.contains(&words), "{refused}");
    }
}

#[test]
fn an_inhibitor_arc_hands_nothing() {
    let refused = |declare: &dyn Fn(&mut TransitionBuilder<'_>)| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let mut look = b.transition("Look", (), (), || ());
        declare(look.amount_arc(vat.inhibit_from(2).named("full")));
        refusal(b.build())
    };
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let asks = (Amount::<i64>::named("full"),);
    b.transition("Look", asks, (), |_: AmountArc<i64>| ())
        .amount_arc(vat.inhibit_from(2).named("full"));
    assert_eq!(
        refusal(b.build()),
        "the transition function of transition \"Look\" asks for the amount of input arc \"full\", \
         an inhibitor arc, which hands nothing"
    );
    let guard = refused(&|look| {
        look.guard(Guard::function("asks", ("full",), |_: &AmountArc<i64>| {
            true
        }));
    });
    let words = "asks for inhibitor arc \"full\", which hands nothing";
    assert!(guard.contains(words), "{guard}");
    let priority = refused(&|look| {
        look.priority(Priority::function(
            "asks",
            ("full",),
            |_: &AmountArc<i64>| 1.0,
        ));
    });
    assert!(priority.contains(words), "{priority}");
    let binding = refused(&|look| {
        look.binding_function(BindingFunction::function(
            "binds",
            ("full",),
            (),
            |_: &Level<i64>| Some(()),
        ));
    });
    assert!(
        binding.contains("an inhibitor arc, which hands nothing"),
        "{binding}"
    );
}

#[test]
fn a_key_of_an_amount_read_and_a_binding_function_that_asks_for_it_are_refused() {
    for survey in [false, true] {
        let refused = |declare: &dyn Fn(&mut TransitionBuilder<'_>)| {
            let mut b = NetBuilder::new();
            let vat = b.quantitative_place::<i64>("Vat");
            let orders = b.place::<String>("Orders");
            b.key(orders, "size", |order: &String| order.len() as i64);
            let order = (TakeArc::new(orders).named("order"),);
            let mut look = b.transition("Look", order, (), |_: Lent<String>| ());
            if survey {
                look.amount_arc(vat.survey().named("gauge"));
            } else {
                look.amount_arc(vat.read(1).named("gauge"));
            }
            declare(&mut look);
            refusal(b.build())
        };
        let before = "input arc \"gauge\" of transition \"Look\" on place \"Vat\": the";
        let own = refused(&|look| {
            look.binding_function(BindingFunction::function(
                "share",
                ("gauge",),
                (),
                |_: &Level<i64>| Some(()),
            ));
        });
        assert_eq!(
            own,
            format!(
                "{before} binding function \"share\" of its transition asks for it as `&Level<i64>`, \
                 and the place holds a whole number: take it as `&AmountArc<i64>`"
            )
        );
        let key = refused(&|look| {
            look.guard(Guard::same_key(("order", "size"), ("gauge", "size")));
        });
        assert_eq!(
            key,
            format!(
                "{before} guard of its transition pairs it by key \"size\", and an amount has no \
                 key"
            )
        );
    }
}

/// The arcs of a transition that read, survey and are inhibited, one each.
fn each_kind(look: &mut TransitionBuilder<'_>, vat: petritype::QuantityRef<i64>, kind: usize) {
    match kind {
        0 => look.amount_arc(vat.read(1).named("gauge")),
        1 => look.amount_arc(vat.survey().named("gauge")),
        _ => look.amount_arc(vat.inhibit_from(1).named("gauge")),
    };
}

#[test]
fn no_number_of_tokens_follows_an_amount_that_is_read() {
    for kind in 0..3 {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let out = b.place::<u32>("Out");
        let arc = (out.named("out").as_many_as("gauge"),);
        each_kind(
            &mut b.transition("Look", (), arc, || (vec![1_u32],)),
            vat,
            kind,
        );
        let refused = refusal(b.build());
        let words = "\"gauge\", which is of an amount and of no tokens: a number of tokens follows \
                     no amount";
        assert!(refused.contains(words), "{refused}");
    }
}

#[test]
fn on_a_batch_transition_none_is_built_yet() {
    for kind in 0..3 {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let slips = b.place::<u32>("Slips");
        let slip = (TakeArc::new(slips).list_of(1).named("slip"),);
        let mut look = b.transition("Look", slip, (), |_: Vec<Lent<u32>>| ());
        look.batch();
        each_kind(&mut look, vat, kind);
        assert_eq!(
            refusal(b.build()),
            "transition \"Look\" fires in batches, but input arc \"gauge\" declares an amount; an \
             amount on a batch transition is not built yet"
        );
    }
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.transition("Bottle", (), (), || ())
        .amount_arc(vat.put(1).named("back"))
        .amount_arc(vat.survey().named("rest"))
        .batch();
    assert_eq!(
        refusal(b.build()),
        "transition \"Bottle\" fires in batches, but input arc \"rest\", output arc \"back\" \
         declare an amount; an amount on a batch transition is not built yet"
    );
}

/// Only an arc that takes makes a firing pay for itself, and only that is
/// token flow.
#[test]
fn an_arc_that_takes_nothing_does_not_count_as_one_that_takes() {
    let stage = |kind| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let mut look = b.transition("Look", (), (), || ());
        look.amount_arc(vat.put(1).named("back"));
        each_kind(&mut look, vat, kind);
        b
    };
    for kind in 0..3 {
        let mut b = stage(kind);
        b.assert_acyclic();
        assert!(b.build().is_ok());
        let mut b = stage(kind);
        b.assert_no_source_transitions();
        assert!(matches!(
            b.build().unwrap_err(),
            BuildError::SourceTransition { .. }
        ));
    }
}
