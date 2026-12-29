//! The `at_least` and `at_most` of an output arc that leaves its amount to
//! the transition function may each be a net parameter: read as it stands from
//! the firing's first moment, for the room kept, and as the firing lands, for
//! what the function gave (`rules/quantitative-places.md` 36 to 38).

use petritype::control::Value;
use petritype::{
    AnyAmount, BuildError, Event, Firing, Net, NetBuilder, NetError, Outcome, Parameter,
    QuantityRef, TransitionId,
};
#[cfg(feature = "serde")]
use petritype::{AnyLevel, Params, PlaceId, Templates};

fn few() -> Parameter {
    Parameter::named("few")
}

fn load() -> Parameter {
    Parameter::named("load")
}

/// The net of `Dissolve`, which waits for its launch and puts what `$gives`
/// answers into `Water`, along an arc of these limits.
macro_rules! dissolving {
    (
        $number:ty, $gives:expr, .$($call:ident($($bound:expr)?)).+,
        {$($param:ident: $value:expr),*} $(, $limit:ident: $of_place:expr)*
    ) => {{
        let mut b = NetBuilder::new();
        b.exposed();
        let water = b.quantitative_place::<$number>("Water");
        $(b.$limit(water, $of_place);)*
        $(b.param(stringify!($param), $value);)*
        let gives: Option<$number> = $gives;
        let arc = water.put_by_function().$($call($($bound)?)).+.named("dissolved");
        let dissolve = b
            .transition("Dissolve", (), (arc,), move || (gives,))
            .waits_for_launch()
            .inline()
            .id();
        b.build().map(|mut net| {
            net.record_events(true);
            (net, water, dissolve)
        })
    }};
}

/// What building it is refused with, after the words that name the arc.
macro_rules! refusal {
    ($($net:tt)*) => {{
        let Err(refused) = dissolving!($($net)*) else {
            panic!("the net was built")
        };
        assert!(matches!(refused, BuildError::AmountArcsRefused { .. }), "{refused:?}");
        refused.to_string().replace(ARC, "")
    }};
}

const ARC: &str = "output arc \"dissolved\" of transition \"Dissolve\" on place \"Water\": ";
const NEVER: &str = "it would fit only while the place stands below its minimum";

fn fire(net: &mut Net, transition: TransitionId) {
    net.fire(transition).expect("it fits");
}

fn launch(net: &mut Net, transition: TransitionId) -> Firing {
    net.launch(transition, Value::None)
        .expect("one is reserved")
}

/// What the firing failed with; `None` where it landed.
fn wrong(firing: &Firing) -> Option<String> {
    match firing.outcome().expect("it ended") {
        Outcome::Landed { .. } => None,
        failed => Some(failed.failure().expect("it failed").error.to_string()),
    }
}

fn coming(net: &Net, water: QuantityRef<f64>) -> f64 {
    net.level(water).coming
}

// ----- what may be declared -------------------------------------------------------

#[test]
fn a_net_whose_parameters_give_no_such_limits_is_refused_telling_every_reason() {
    assert_eq!(
        refusal!(f64, None, .at_most(load()), {few: 0.0}, capacity: 3.0),
        "the at_most is read from parameter \"load\", which is no parameter of the net"
    );
    assert_eq!(
        refusal!(f64, None, .at_least(few()).at_most(load()), {load: 4.0, few: 0.0}, capacity: 3.0),
        format!(
            "the at_most from parameter \"load\" is 4.0, more than the capacity 3.0 less the \
             minimum 0.0: {NEVER}"
        )
    );
    assert_eq!(
        refusal!(f64, None, .at_least(few()).at_most(load()), {load: 0.0, few: -1.0}),
        "the at_least from parameter \"few\" is -1.0: an arc puts 0 or more; also, the at_most \
         from parameter \"load\" is 0.0: an arc's most is above 0"
    );
    assert_eq!(
        refusal!(f64, None, .at_least(few()).at_most(load()), {load: 1.0, few: 1.5}),
        "the at_least from parameter \"few\" is 1.5, above the at_most from parameter \"load\", 1.0"
    );
    assert_eq!(
        refusal!(f64, None, .at_least(few()).at_most(1.0), {few: 1.5}),
        "the at_least from parameter \"few\" is 1.5, above the at_most 1.0"
    );
    // With `serde` the parameter itself is refused, which no save could hold, and
    // no limit is judged by it.
    let Err(refused) = dissolving!(f64, None, .at_most(load()), {load: f64::NAN}) else {
        panic!("the net was built")
    };
    #[cfg(feature = "serde")]
    assert!(
        matches!(&refused, BuildError::ParamNotSerializable { also, .. } if also.is_empty()),
        "{refused:?}"
    );
    #[cfg(not(feature = "serde"))]
    assert_eq!(
        refused.to_string().replace(ARC, ""),
        "the at_most from parameter \"load\" is nan: a real number is finite"
    );
    assert_eq!(
        refusal!(f64, None, .at_most(load()), {load: 0.1}, absolute_tolerance: 0.1),
        "the at_most from parameter \"load\" 0.1 is no more than the absolute tolerance 0.1 of \
         quantitative place \"Water\", and so is nothing there"
    );
}

/// The parameters it lacks are told alone, both of them.
#[test]
fn every_parameter_the_net_lacks_is_told() {
    assert_eq!(
        refusal!(f64, None, .at_least(few()).at_most(load()), {}),
        "the at_least is read from parameter \"few\", which is no parameter of the net; also, the \
         at_most is read from parameter \"load\", which is no parameter of the net"
    );
    assert_eq!(
        refusal!(f64, None, .at_least(-1.0).at_most(load()), {}),
        "the at_most is read from parameter \"load\", which is no parameter of the net"
    );
}

#[test]
fn a_parameter_of_another_type_than_the_place_s_number_is_refused() {
    assert_eq!(
        refusal!(f64, None, .at_least(few()).at_most(load()), {few: -1.0, load: 2_u32}),
        "the at_least from parameter \"few\" is -1.0: an arc puts 0 or more; also, the at_most \
         from parameter \"load\" is of type `u32`, and the place holds a real number: a limit \
         there is an `f64`"
    );
    assert_eq!(
        refusal!(i64, None, .at_most(load()), {load: 2.0}),
        "the at_most from parameter \"load\" is of type `f64`, and the place holds a whole \
         number: a limit there is an `i64`"
    );
}

// ----- a set ----------------------------------------------------------------------

#[test]
fn a_set_that_would_break_the_limits_is_refused_and_changes_nothing() {
    let built = dissolving!(
        f64, None, .at_least(few()).at_most(load()), {load: 2.0, few: 1.0}, capacity: 3.0
    );
    let (mut net, water, dissolve) = built.unwrap();
    let most = format!(
        "at_most from parameter \"load\" is 3.5, more than the capacity 3.0 less the minimum 0.0: \
         {NEVER}"
    );
    for (name, value, why) in [
        (
            "few",
            2.5,
            "at_least from parameter \"few\" is 2.5, above the at_most from parameter \"load\", 2.0",
        ),
        (
            "load",
            0.5,
            "at_least from parameter \"few\" is 1.0, above the at_most from parameter \"load\", 0.5",
        ),
        ("load", 3.5, &*most),
    ] {
        let refused = net.set_param(name, value).unwrap_err();
        assert!(matches!(refused, NetError::ParamBreaksLimits { .. }));
        assert_eq!(
            refused.to_string(),
            format!("parameter {name:?} is refused: {ARC}the {why}")
        );
        let stand = (net.param::<f64>("load"), net.param::<f64>("few"));
        assert_eq!(stand, (Some(&2.0), Some(&1.0)));
    }
    net.set_param("load", 3.0).unwrap();
    net.set_param("few", 2.5).unwrap();
    fire(&mut net, dissolve);
    assert_eq!(coming(&net, water), 3.0);
}

/// A duplicate has the limits of its own parameters.
#[cfg(feature = "serde")]
#[test]
fn a_duplicate_reads_its_limits_from_its_own_parameters() {
    let mut templates = Templates::new();
    templates.register("a tank", |_: &Params| {
        let mut b = NetBuilder::new();
        let water = b.quantitative_place::<f64>("Water");
        b.capacity(water, 3.0);
        b.param("load", 2.0);
        let arc = water.put_by_function().at_most(load()).named("dissolved");
        b.transition("Dissolve", (), (arc,), || (None::<f64>,))
            .waits_for_launch();
        b.build()
    });
    let mut net = templates.build("a tank", &Params::new()).unwrap();
    net.set_param("load", 1.5).unwrap();
    let mut copy = net.duplicate().unwrap();
    net.set_param("load", 2.5).unwrap();
    let dissolve = copy.transition_named("Dissolve").unwrap();
    fire(&mut copy, dissolve);
    let Some(AnyLevel::Real(level)) = copy.any_level(PlaceId::new(0)) else {
        panic!("a real place")
    };
    assert_eq!(level.coming, 1.5);
}

// ----- the room kept, and the judging ---------------------------------------------

#[test]
fn room_is_kept_for_the_most_as_it_stands_at_the_first_moment() {
    let built = dissolving!(f64, Some(0.5), .at_most(load()), {load: 2.0}, capacity: 3.0);
    let (mut net, water, dissolve) = built.unwrap();
    fire(&mut net, dissolve);
    assert_eq!(coming(&net, water), 2.0);
    let last = net.drain_events().next_back();
    let Some(Event::Reserved { amounts, .. }) = last else {
        panic!("{last:?}")
    };
    assert_eq!(amounts[0].amount, AnyAmount::Real(2.0));
    net.set_param("load", 1.0).unwrap();
    assert_eq!(
        coming(&net, water),
        2.0,
        "what a firing holds it holds until it ends"
    );
    launch(&mut net, dissolve);
    fire(&mut net, dissolve);
    assert_eq!(coming(&net, water), 1.0);
}

#[test]
fn whether_it_fits_follows_the_parameter() {
    let mut b = NetBuilder::new();
    b.exposed();
    let water = b.quantitative_place::<f64>("Water");
    b.capacity(water, 3.0);
    b.seed_amount(water, 1.5);
    b.param("load", 2.0);
    let arc = water.put_by_function().at_most(load()).named("dissolved");
    let dissolve = b.transition("Dissolve", (), (arc,), || (1.0,)).id();
    let mut net = b.build().unwrap();
    let enabled = |net: &Net| net.transition_status(dissolve).unwrap().enabled;
    assert!(!enabled(&net));
    net.set_param("load", 1.5).unwrap();
    assert!(enabled(&net));
}

#[test]
fn what_the_function_gave_is_judged_by_the_limits_as_it_lands() {
    let more = "0.0..1.0 for each firing, and this firing gave 1.5 along it: to let it put more, \
                declare a higher at_most on the arc";
    let less = "1.0..2.0 for each firing, and this firing gave 0.5 along it: to let it put less, \
                declare a lower at_least on the arc, 0 for nothing";
    for (name, then, gives, why) in [
        ("load", 1.0, 1.5, Some(more)),
        ("few", 1.0, 0.5, Some(less)),
        ("load", 1.0, 1.0, None),
        ("few", 1.0, 1.0, None),
    ] {
        let built = dissolving!(
            f64, Some(gives), .at_least(few()).at_most(load()), {load: 2.0, few: 0.0}, capacity: 3.0
        );
        let (mut net, water, dissolve) = built.unwrap();
        fire(&mut net, dissolve);
        net.set_param(name, then).unwrap();
        let said = wrong(&launch(&mut net, dissolve));
        let before =
            "transition \"Dissolve\": output arc \"dissolved\" to place \"Water\" declares ";
        assert_eq!(said, why.map(|why| format!("{before}{why}")));
        let lands = if why.is_none() { gives } else { 0.0 };
        assert_eq!((net.level(water).amount, coming(&net, water)), (lands, 0.0));
    }
}

/// A firing is judged by the limits as
/// it lands, and by the room it kept.
#[test]
fn a_most_set_higher_meanwhile_gives_a_firing_under_way_no_more_room_than_it_kept() {
    let built = dissolving!(f64, Some(2.5), .at_most(load()), {load: 2.0}, capacity: 3.0);
    let (mut net, water, dissolve) = built.unwrap();
    fire(&mut net, dissolve);
    net.set_param("load", 3.0).unwrap();
    assert_eq!(
        wrong(&launch(&mut net, dissolve)).as_deref(),
        Some(
            "transition \"Dissolve\": output arc \"dissolved\" to place \"Water\" declares \
             0.0..3.0 for each firing, and this firing gave 2.5 along it: it keeps room for 2.0, \
             the at_most as its first moment had it"
        )
    );
    assert_eq!((net.level(water).amount, coming(&net, water)), (0.0, 0.0));
    // The next one keeps room for the most as it stands, and lands.
    fire(&mut net, dissolve);
    assert_eq!(coming(&net, water), 3.0);
    assert_eq!(wrong(&launch(&mut net, dissolve)), None);
    assert_eq!(net.level(water).amount, 2.5);
}

/// A firing fails with what it kept told, whatever the parameter is by then.
#[test]
fn a_firing_that_is_cancelled_gives_back_the_room_it_kept() {
    let built = dissolving!(f64, None, .at_most(load()), {load: 2.0}, capacity: 3.0);
    let (mut net, water, dissolve) = built.unwrap();
    let firing = net.fire(dissolve).unwrap().expect("it is reserved");
    net.set_param("load", 1.0).unwrap();
    net.cancel(firing.id()).unwrap();
    assert_eq!(coming(&net, water), 0.0);
    let last = net.drain_events().next_back();
    let Some(Event::Failed { amounts, .. }) = last else {
        panic!("{last:?}")
    };
    assert_eq!(amounts[0].amount, AnyAmount::Real(2.0));
}
