//! An output arc that leaves its amount to the transition function may require
//! its limits to be checked again as the firing lands
//! (`recheck_limits_when_landing`): the amount is then within the limits the
//! firing began with and within those as it lands, or the firing fails. The
//! option is refused where neither limit is a net parameter
//! (`rules/quantitative-places.md` 38).

use petritype::control::Value;
use petritype::{
    BuildError, MostDeclared, Net, NetBuilder, Outcome, Parameter, PutByFunctionArc, QuantityRef,
    TransitionId,
};

fn few() -> Parameter {
    Parameter::named("few")
}

fn load() -> Parameter {
    Parameter::named("load")
}

type Arc = PutByFunctionArc<f64, MostDeclared>;

/// The net of `Dissolve`, which waits for its launch and puts `gives` into
/// `Water` along `arc`.
fn dissolving(
    arc: impl FnOnce(QuantityRef<f64>) -> Arc,
    few: f64,
    capacity: Option<f64>,
    gives: Option<f64>,
) -> Result<(Net, QuantityRef<f64>, TransitionId), BuildError> {
    let mut b = NetBuilder::new();
    b.exposed();
    let water = b.quantitative_place::<f64>("Water");
    if let Some(capacity) = capacity {
        b.capacity(water, capacity);
    }
    b.param("load", 2.0);
    b.param("few", few);
    let arc = arc(water).named("dissolved");
    let dissolve = b
        .transition("Dissolve", (), (arc,), move || (gives,))
        .waits_for_launch()
        .inline()
        .id();
    b.build().map(|net| (net, water, dissolve))
}

fn rechecked(water: QuantityRef<f64>) -> Arc {
    let arc = water.put_by_function().recheck_limits_when_landing();
    arc.at_least(few()).at_most(load())
}

const ARC: &str = "output arc \"dissolved\" to place \"Water\" ";

/// Reserves a firing, sets `limits`, and launches it: `None` once it has
/// landed, or why it failed, after the words that name its arc.
fn launched_after(
    (mut net, water, dissolve): (Net, QuantityRef<f64>, TransitionId),
    limits: &[(&str, f64)],
) -> Option<String> {
    let before = net.level(water).amount;
    net.fire(dissolve).expect("it fits");
    for &(name, value) in limits {
        net.set_param(name, value).expect("the arc can have it");
    }
    let firing = net.launch(dissolve, Value::None).expect("one is reserved");
    assert_eq!(net.level(water).coming, 0.0);
    match firing.outcome().expect("it ended") {
        Outcome::Landed { .. } => None,
        failed => {
            assert_eq!(net.level(water).amount, before);
            let said = failed.failure().expect("it failed").error.to_string();
            let words = said.strip_prefix("transition \"Dissolve\": ");
            Some(
                words
                    .and_then(|said| said.strip_prefix(ARC))
                    .unwrap_or(&said)
                    .to_owned(),
            )
        }
    }
}

// ----- a firing -------------------------------------------------------------------

#[test]
fn an_amount_outside_either_limits_fails_the_firing_which_says_which_it_passed() {
    #[allow(clippy::type_complexity)]
    let cases: [(f64, Option<f64>, &[(&str, f64)], &str, &str, &str); 8] = [
        (
            0.0,
            Some(1.5),
            &[("load", 1.0)],
            "0.0..2.0",
            "0.0..1.0",
            "above the at_most 1.0 set meanwhile",
        ),
        (
            0.0,
            Some(0.5),
            &[("few", 1.0)],
            "0.0..2.0",
            "1.0..2.0",
            "below the at_least 1.0 set meanwhile",
        ),
        (
            0.0,
            Some(2.5),
            &[("load", 3.0)],
            "0.0..2.0",
            "0.0..3.0",
            "above the at_most 2.0 it began with",
        ),
        (
            1.0,
            Some(0.5),
            &[("few", 0.0)],
            "1.0..2.0",
            "0.0..2.0",
            "below the at_least 1.0 it began with",
        ),
        (
            0.0,
            Some(2.5),
            &[("load", 1.0)],
            "0.0..2.0",
            "0.0..1.0",
            "above the at_most 2.0 it began with and above the at_most 1.0 set meanwhile",
        ),
        (
            1.0,
            Some(0.5),
            &[("few", 0.0), ("load", 0.25)],
            "1.0..2.0",
            "0.0..0.25",
            "below the at_least 1.0 it began with and above the at_most 0.25 set meanwhile",
        ),
        // The limit it passed is as it was.
        (
            0.0,
            Some(2.5),
            &[("few", 1.0)],
            "0.0..2.0",
            "1.0..2.0",
            "above the at_most 2.0",
        ),
        (
            0.0,
            None,
            &[("few", 1.0)],
            "0.0..2.0",
            "1.0..2.0",
            "below the at_least 1.0 set meanwhile",
        ),
    ];
    for (few, gives, limits, began, lands, passed) in cases {
        let gave = gives.map_or("nothing".to_owned(), |gives| format!("{gives:?}"));
        let net = dissolving(rechecked, few, Some(5.0), gives).unwrap();
        assert_eq!(
            launched_after(net, limits),
            Some(format!(
                "declared {began} as this firing began and declares {lands} as it lands, and this \
                 firing gave {gave} along it, {passed}: with recheck_limits_when_landing an amount \
                 is within both"
            ))
        );
    }
}

#[test]
fn an_amount_within_both_lands() {
    for (gives, limits) in [
        (1.0, &[("load", 1.0)][..]),
        (0.5, &[("load", 3.0)]),
        (1.5, &[("few", 1.0)]),
        (2.0, &[]),
    ] {
        let net = dissolving(rechecked, 0.0, Some(5.0), Some(gives)).unwrap();
        assert_eq!(launched_after(net, limits), None);
    }
}

#[test]
fn a_firing_whose_limits_stand_as_they_were_fails_in_the_same_words_with_the_option_or_without() {
    let without = |water: QuantityRef<f64>| water.put_by_function().at_least(few()).at_most(load());
    let of = |arc: fn(QuantityRef<f64>) -> Arc| {
        launched_after(dissolving(arc, 0.0, Some(5.0), Some(2.5)).unwrap(), &[])
    };
    let said = of(rechecked).expect("it failed");
    assert!(
        said.starts_with("declares 0.0..2.0 for each firing"),
        "{said}"
    );
    assert_eq!(Some(said), of(without));
}

/// Where the most is any, no room is kept; what the limits say is told first.
#[test]
fn the_limits_are_told_before_a_place_that_has_no_room() {
    for (then, words, of_the_room) in [
        (1.5e308, "below the at_least 1.5e+308 set meanwhile", false),
        (
            1.0,
            "declared 0.0..any as this firing began, and this firing gave 1e+308 along it: ",
            true,
        ),
    ] {
        let arc = |water: QuantityRef<f64>| {
            let arc = water.put_by_function().at_least(few()).at_most_any();
            arc.recheck_limits_when_landing()
        };
        let mut net = dissolving(arc, 0.0, None, Some(1e308)).unwrap();
        net.0.add_amount(net.1, 1.7e308).unwrap();
        let said = launched_after(net, &[("few", then)]).expect("it failed");
        assert!(said.contains(words), "{said}");
        assert_eq!(said.contains("has room for"), of_the_room, "{said}");
    }
}

// ----- what may be declared -------------------------------------------------------

const NEITHER: &str = "it declares recheck_limits_when_landing, and neither of its limits is a \
                       net parameter, so none can change while a firing is under way: read one \
                       from a net parameter, .at_most(Parameter::named(\"load\")), or leave the \
                       option out";

/// Why the net is refused, without the words that name the arc.
fn refusal(arc: impl FnOnce(QuantityRef<f64>) -> Arc) -> String {
    let refused = dissolving(arc, 0.0, None, None)
        .map(|_| ())
        .expect_err("refused");
    let named = "output arc \"dissolved\" of transition \"Dissolve\" on place \"Water\": ";
    refused.to_string().replace(named, "")
}

#[test]
fn it_is_refused_where_neither_limit_is_a_net_parameter() {
    let arcs: [fn(QuantityRef<f64>) -> Arc; 3] = [
        |water| water.put_by_function().at_most(2.0),
        |water| water.put_by_function().at_least(0.5).at_most(2.0),
        |water| water.put_by_function().at_least(0.0).at_most_any(),
    ];
    for arc in arcs {
        assert_eq!(
            refusal(|water| arc(water).recheck_limits_when_landing()),
            NEITHER
        );
    }
}

/// Beside the reason that a batch transition leaves no amount to its function.
#[test]
fn it_is_refused_on_a_batch_transition_too() {
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<f64>("Water");
    let arc = water.put_by_function().at_most(2.0);
    let arc = arc.recheck_limits_when_landing().named("dissolved");
    b.transition("Dissolve", (), (arc,), || (1.0,)).batch();
    let said = b.build().expect_err("refused").to_string();
    assert!(
        said.contains("moves fixed amounts") && said.contains(NEITHER),
        "{said}"
    );
}

#[test]
fn it_may_be_declared_where_one_limit_is_a_net_parameter() {
    let arcs: [fn(QuantityRef<f64>) -> Arc; 4] = [
        |water| water.put_by_function().at_most(load()),
        |water| water.put_by_function().at_least(few()).at_most(2.0),
        |water| water.put_by_function().at_least(few()).at_most_any(),
        rechecked,
    ];
    for arc in arcs {
        let (net, ..) = dissolving(
            |water| arc(water).recheck_limits_when_landing(),
            0.0,
            None,
            None,
        )
        .expect("it is declared well");
        let told = net.amount_arcs().next().expect("the arc");
        assert!(told.recheck_limits_when_landing);
    }
}

#[test]
fn it_is_told_after_the_arc_s_limits_and_with_the_net_s_other_faults_in_their_order() {
    let arc = |water: QuantityRef<f64>| {
        let arc = water.put_by_function().recheck_limits_when_landing();
        arc.at_least(3.0).at_most(2.0)
    };
    assert_eq!(
        refusal(arc),
        format!("the at_least is 3.0, above the at_most 2.0; also, {NEITHER}")
    );

    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<f64>("Water");
    let air = b.quantitative_place::<i64>("Air");
    let first = water.put_by_function().at_most(2.0);
    b.transition(
        "Dissolve",
        (),
        (
            first.recheck_limits_when_landing().named("dissolved"),
            air.put_by_function().at_most(0).named("gas"),
        ),
        || (1.0, 1),
    );
    b.transition("Dissolve", (), (), || ());
    let said = b.build().expect_err("refused").to_string();
    let told = [
        NEITHER,
        "output arc \"gas\" of transition \"Dissolve\"",
        "duplicate transition name: \"Dissolve\"",
    ]
    .map(|words| {
        said.find(words)
            .unwrap_or_else(|| panic!("{words}: {said}"))
    });
    assert!(told.is_sorted(), "{said}");
}
