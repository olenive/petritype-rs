//! The `depot` conformance net (PROTOCOL.md §11), tested on its own, as
//! the shared transcripts over it do not need to be for these to hold:
//! one test per transition, the queries over its keys, the wire's shapes,
//! what is refused, at build, in a query and on the wire, and its binding
//! functions and the functions that fail.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use petritype::control::Value as LaunchValue;
use petritype::{
    BuildError, Candidates, Filter, FilterRefusal, InhibitorArc, KeyValue, Launch, Lent, Net,
    NetBuilder, NetError, Outcome, Param, Parameter, PlaceRef, Query, ResetArc, TakeArc,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, Outgoing, Owner};
use serde_json::{Value, json};

use crate::gate;

use gate::{Wakes, settle};

use crate::nets;

use nets::depot::{Pallet, Parcel};

fn parcel(id: &str, weight: f64, zone: i64, courier: Option<&str>) -> Parcel {
    Parcel {
        id: id.to_owned(),
        weight,
        zone,
        courier: courier.map(str::to_owned),
    }
}

fn depot() -> Net {
    nets::depot::depot(&petritype_runner::Params::new()).expect("depot builds")
}

fn place(net: &Net, name: &str) -> PlaceRef<Parcel> {
    net.place_ref::<Parcel>(name).expect("a place of parcels")
}

/// The ids of the parcels in a place, oldest first.
fn ids(net: &Net, name: &str) -> Vec<String> {
    let place = place(net, name);
    net.tokens(place.id())
        .map(|(token, _)| net.token::<Parcel>(place.id(), token).unwrap().id.clone())
        .collect()
}

/// Fires the transition of this name once and waits for it to land.
fn fire(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).expect("a transition");
    let firing = net
        .fire_with(transition, Launch::WAIT)
        .expect("it launches")
        .expect("named, so launched");
    assert!(
        firing.outcome().is_some_and(Outcome::landed),
        "it fires: {firing:?}"
    );
}

fn enabled(net: &Net, name: &str) -> bool {
    net.transition_status(net.transition_named(name).expect("a transition"))
        .unwrap()
        .enabled
}

/// `Dock` holding these parcels, put in from outside at its port.
fn docked(parcels: impl IntoIterator<Item = Parcel>) -> Net {
    let mut net = depot();
    let dock = place(&net, "Dock");
    for parcel in parcels {
        net.put(dock, parcel);
    }
    net
}

// ----- one test per transition ----------------------------------------------------

#[test]
fn weigh_heavy_takes_a_parcel_over_the_limit_and_not_one_at_it() {
    let mut net = docked([
        parcel("at", 20.0, 2, None),
        parcel("over", 20.5, 3, Some("Ben")),
    ]);
    assert!(enabled(&net, "weigh_heavy"));
    fire(&mut net, "weigh_heavy");
    assert_eq!(ids(&net, "Heavy"), ["over"]);
    assert!(!enabled(&net, "weigh_heavy"), "20.0 is not over 20.0");
}

#[test]
fn weigh_light_takes_a_parcel_within_the_limit_that_a_courier_has() {
    let mut net = docked([
        parcel("free", 12.5, 2, None),
        parcel("claimed", 20.0, 1, Some("Ada")),
    ]);
    fire(&mut net, "weigh_light");
    assert_eq!(
        ids(&net, "Light"),
        ["claimed"],
        "at the limit, with a courier"
    );
    assert!(!enabled(&net, "weigh_light"));
}

#[test]
fn hold_takes_a_parcel_within_the_limit_that_no_courier_has() {
    let mut net = docked([
        parcel("claimed", 12.5, 2, Some("Ada")),
        parcel("free", 20.0, 1, None),
        parcel("heavy", 30.0, 1, None),
    ]);
    fire(&mut net, "hold");
    assert_eq!(ids(&net, "Held"), ["free"]);
    assert!(!enabled(&net, "hold"), "the heavy one is over the limit");
}

/// `lift` is handed every parcel in `Heavy`, oldest first, takes the two
/// heaviest, the older first of two of one weight, and hands them on
/// oldest first; with one parcel it takes that one.
#[test]
fn lift_takes_the_two_heaviest_ties_to_the_older_handed_on_oldest_first() {
    let mut net = docked([
        parcel("a", 35.0, 4, None),
        parcel("b", 45.0, 5, Some("Cy")),
        parcel("c", 35.0, 6, None),
        parcel("d", 21.0, 3, None),
    ]);
    for _ in 0..4 {
        fire(&mut net, "weigh_heavy");
    }
    assert_eq!(ids(&net, "Heavy"), ["a", "b", "c", "d"]);
    fire(&mut net, "lift");
    assert_eq!(
        ids(&net, "Crane"),
        ["a", "b"],
        "b and a, the older of a and c, handed on oldest first"
    );
    assert_eq!(ids(&net, "Heavy"), ["c", "d"]);
    let mut net = docked([parcel("alone", 25.0, 4, None)]);
    fire(&mut net, "weigh_heavy");
    fire(&mut net, "lift");
    assert_eq!(ids(&net, "Crane"), ["alone"], "fewer than two: every one");
    assert!(!enabled(&net, "lift"), "at least one");
}

/// A weight of `-0.0` is one of `0.0`, so `lift` and `pick` take the two
/// oldest of three such parcels.
#[test]
fn two_forms_of_a_zero_weight_are_one_weight() {
    let weightless = || [("a", -0.0), ("b", 0.0), ("c", 0.0)].map(|(id, w)| parcel(id, w, 1, None));
    let mut net = depot();
    net.set_param("limit", -5.0_f64).expect("a limit");
    let dock = place(&net, "Dock");
    net.extend(dock, weightless());
    for _ in 0..3 {
        fire(&mut net, "weigh_heavy");
    }
    fire(&mut net, "lift");
    assert_eq!(ids(&net, "Crane"), ["a", "b"]);

    let mut net = depot();
    let (shelf, pallets) = (place(&net, "Shelf"), net.place_ref("Pallets").unwrap());
    net.extend(shelf, weightless());
    let pallet = Pallet {
        id: "A".to_owned(),
        zone: 1,
        carries: 1.0,
    };
    net.put(pallets, pallet);
    fire(&mut net, "pick");
    assert_eq!(ids(&net, "Picked"), ["a", "b"]);
}

/// `load_van` takes every light parcel for the home zone once there are
/// two, and leaves the others.
#[test]
fn load_van_takes_every_parcel_for_the_home_zone_once_there_are_two() {
    let mut net = docked([
        parcel("home 1", 5.0, 1, Some("Ada")),
        parcel("away", 5.0, 3, Some("Ben")),
    ]);
    fire(&mut net, "weigh_light");
    fire(&mut net, "weigh_light");
    assert!(!enabled(&net, "load_van"), "one parcel for zone 1");
    let dock = place(&net, "Dock");
    net.put(dock, parcel("home 2", 8.0, 1, Some("Cy")));
    fire(&mut net, "weigh_light");
    fire(&mut net, "load_van");
    assert_eq!(ids(&net, "Van"), ["home 1", "home 2"]);
    assert_eq!(ids(&net, "Light"), ["away"]);
}

/// `load_truck` takes a light parcel for another zone than home, but not
/// while a rush parcel, zone 7 or 9, waits at the dock.
#[test]
fn load_truck_waits_while_a_rush_parcel_is_at_the_dock() {
    let mut net = docked([
        parcel("home", 5.0, 1, Some("Ada")),
        parcel("away", 5.0, 3, Some("Ben")),
    ]);
    fire(&mut net, "weigh_light");
    fire(&mut net, "weigh_light");
    let dock = place(&net, "Dock");
    net.put(dock, parcel("rush", 25.0, 7, None));
    assert!(!enabled(&net, "load_truck"), "a zone 7 parcel waits");
    fire(&mut net, "weigh_heavy");
    assert!(enabled(&net, "load_truck"), "it has gone");
    fire(&mut net, "load_truck");
    assert_eq!(ids(&net, "Truck"), ["away"], "home stays for the van");
    net.put(dock, parcel("not rush", 25.0, 8, None));
    assert_eq!(ids(&net, "Light"), ["home"]);
    assert!(!enabled(&net, "load_truck"), "nothing for another zone");
}

#[test]
fn claim_takes_a_held_parcel_of_an_even_zone() {
    let mut net = docked([parcel("odd", 5.0, 3, None), parcel("even", 6.0, 4, None)]);
    fire(&mut net, "hold");
    fire(&mut net, "hold");
    fire(&mut net, "claim");
    assert_eq!(ids(&net, "Claimed"), ["even"]);
    assert!(!enabled(&net, "claim"), "3 is odd");
}

/// A change of `limit` changes what the weighing filters keep at once.
#[test]
fn a_change_of_the_limit_moves_the_weighing() {
    let mut net = docked([parcel("p", 10.0, 2, None)]);
    assert!(enabled(&net, "hold") && !enabled(&net, "weigh_heavy"));
    net.set_param("limit", 4.0).unwrap();
    assert!(!enabled(&net, "hold") && enabled(&net, "weigh_heavy"));
    assert!(matches!(
        net.set_param("limit", 4_i64),
        Err(NetError::ParamTypeMismatch { .. })
    ));
}

// ----- the key that may be absent, and queries ---------------------------------

/// The six parcels the shared transcript injects.
fn six() -> Net {
    docked([
        parcel("p1", 12.5, 2, None),
        parcel("p2", 20.0, 1, Some("Ada")),
        parcel("p3", 20.5, 3, Some("Ben")),
        parcel("p4", 35.0, 4, None),
        parcel("p5", 45.0, 5, Some("Cy")),
        parcel("p6", 35.0, 6, None),
    ])
}

fn found(net: &Net, filter: Filter) -> Vec<String> {
    net.query(&Query::from(filter))
        .expect("the query is answered")
        .iter()
        .map(|found| {
            net.token::<Parcel>(found.place, found.token)
                .unwrap()
                .id
                .clone()
        })
        .collect()
}

#[test]
fn a_parcel_with_no_courier_lacks_the_key() {
    let net = six();
    let dock = place(&net, "Dock");
    let (p1, _) = net.tokens(dock.id()).next().unwrap();
    let keys = net.keys(dock.id(), p1).unwrap();
    assert_eq!(keys.names().collect::<Vec<_>>(), ["weight", "zone"]);
    assert_eq!(keys.get("courier"), None);
    let (_, info) = net.places().find(|(_, info)| info.name == "Dock").unwrap();
    let optional: Vec<(&str, bool)> = info.keys.iter().map(|k| (k.name, k.optional)).collect();
    assert_eq!(
        optional,
        [("weight", false), ("zone", false), ("courier", true)]
    );
    assert_eq!(
        net.distinct_values("courier", None),
        [
            KeyValue::from("Ada"),
            KeyValue::from("Ben"),
            KeyValue::from("Cy")
        ],
        "values only"
    );
}

#[test]
fn queries_over_the_parcels() {
    let net = six();
    assert_eq!(
        found(&net, Filter::greater_than("weight", 20.0)),
        ["p3", "p4", "p5", "p6"]
    );
    assert_eq!(found(&net, Filter::absent("courier")), ["p1", "p4", "p6"]);
    assert_eq!(found(&net, Filter::present("courier")), ["p2", "p3", "p5"]);
    assert_eq!(
        found(&net, Filter::not_equal("courier", "Ada")),
        ["p1", "p3", "p4", "p5", "p6"],
        "a parcel with no courier is not Ada's"
    );
    assert_eq!(found(&net, Filter::equal("courier", "Ada")), ["p2"]);
    assert_eq!(
        found(&net, Filter::less_than("courier", "Z")),
        ["p2", "p3", "p5"],
        "a missing key has no order"
    );
    assert_eq!(found(&net, Filter::one_of("zone", [5, 6])), ["p5", "p6"]);
    assert_eq!(
        found(
            &net,
            Filter::all_of([
                Filter::at_most("weight", Parameter::named("limit")),
                Filter::present("courier"),
            ])
        ),
        ["p2"]
    );
    assert_eq!(
        found(&net, Filter::function("even_zone", nets::depot::even_zone)),
        ["p1", "p4", "p6"]
    );
    let crane = place(&net, "Crane");
    assert_eq!(
        net.query(&Query::from(Filter::absent("courier")).in_places([crane.id()]))
            .unwrap(),
        [],
        "Crane declares no courier key, and contributes nothing"
    );
}

/// A query asks each place it covers only what that place can answer: a
/// key no covered place declares is no error and matches nothing, whatever
/// the filter compares it with.
#[test]
fn a_query_is_checked_only_where_a_covered_place_declares_the_key() {
    let net = six();
    let crane = place(&net, "Crane");
    for filter in [
        Filter::equal("colour", Parameter::named("nowhere")),
        Filter::equal("colour", 2.5),
        Filter::less_than("colour", true),
    ] {
        assert_eq!(
            found(&net, filter.clone()),
            Vec::<String>::new(),
            "{filter:?}"
        );
    }
    assert_eq!(
        net.query(&Query::from(Filter::equal("weight", 20.0)).in_places([crane.id()]))
            .unwrap(),
        [],
        "Crane declares no weight, so the equality is not asked of it"
    );
}

/// Each standard filter that names a key, its key the empty string, which no
/// key may be named by (PROTOCOL.md §2), with its function's name.
fn empty_keys() -> Vec<(Filter, &'static str)> {
    vec![
        (Filter::equal("", 1), "equal"),
        (Filter::not_equal("", 1), "not_equal"),
        (Filter::less_than("", 1), "less_than"),
        (Filter::at_most("", 1), "at_most"),
        (Filter::greater_than("", 1), "greater_than"),
        (Filter::at_least("", Parameter::named("limit")), "at_least"),
        (Filter::one_of("", [1]), "one_of"),
        (Filter::absent(""), "absent"),
        (Filter::present(""), "present"),
    ]
}

fn empty_key(function: &str) -> FilterRefusal {
    FilterRefusal::EmptyKey {
        function: function.into(),
    }
}

#[test]
fn queries_that_are_refused() {
    let net = six();
    let refusal = |filter: Filter| match net.query(&Query::from(filter)) {
        Err(NetError::FilterRefused(refusal)) => *refusal,
        other => panic!("refused, not {other:?}"),
    };
    assert!(matches!(
        refusal(Filter::equal("weight", 20.0)),
        FilterRefusal::EqualityOnFraction { ref key, .. } if key == "weight"
    ));
    assert!(matches!(
        refusal(Filter::one_of("weight", [20.0])),
        FilterRefusal::EqualityOnFraction { .. }
    ));
    assert!(matches!(
        refusal(Filter::equal("zone", "two")),
        FilterRefusal::ValueOfAnotherKind { .. }
    ));
    assert!(matches!(
        refusal(Filter::greater_than("weight", Parameter::named("ceiling"))),
        FilterRefusal::NoSuchParameter { .. }
    ));
    assert!(matches!(
        refusal(Filter::one_of("zone", Vec::<i64>::new())),
        FilterRefusal::EmptyOneOf { .. }
    ));
    assert!(matches!(
        refusal(Filter::all_of([])),
        FilterRefusal::EmptyAllOf
    ));
    for (filter, function) in empty_keys() {
        let told = refusal(filter.clone());
        assert_eq!(told, empty_key(function));
        assert_eq!(
            told.to_string(),
            format!("the key of filter {function:?} is a name, a string of one character or more")
        );
        assert_eq!(
            refusal(Filter::all_of([Filter::present("zone"), filter])),
            empty_key(function),
            "inside all_of"
        );
    }
    let dock = place(&net, "Dock");
    let (p1, _) = net.tokens(dock.id()).next().unwrap();
    assert!(
        net.matches(&Query::from(Filter::equal("weight", 12.5)), dock.id(), p1)
            .is_err(),
        "refused, never a quiet no"
    );
    assert!(
        net.first_match(dock.id(), &Filter::equal("weight", 12.5))
            .is_err()
    );
}

// ----- what the build refuses --------------------------------------------------

/// A depot-like net with one arc on `Dock` whose filter is `filter`.
fn with_filter(filter: Filter) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let dock = b.place::<Parcel>("Dock");
    let out = b.place::<Parcel>("Out");
    b.key(dock, "weight", |p: &Parcel| p.weight);
    b.key(dock, "zone", |p: &Parcel| p.zone);
    b.key(dock, "courier", |p: &Parcel| p.courier.clone());
    b.key(dock, "rush", |p: &Parcel| p.zone == 7);
    b.param("limit", 20.0);
    b.param("label", "depot".to_owned());
    #[derive(Clone, serde::Serialize, serde::Deserialize)]
    struct Opaque;
    b.param("opaque", Opaque);
    b.transition(
        "move",
        (TakeArc::new(dock).filter(filter).named("parcel"),),
        (out.named("out").passing_on("parcel"),),
        |parcel: Lent<Parcel>| (parcel.pass_on(),),
    );
    b.build()
}

fn refused(filter: Filter) -> FilterRefusal {
    match with_filter(filter) {
        Err(BuildError::FilterRefused {
            transition,
            arc,
            refusal,
            ..
        }) => {
            assert_eq!((transition.as_str(), arc.as_str()), ("move", "parcel"));
            *refusal
        }
        other => panic!("refused at build, not {other:?}"),
    }
}

#[test]
fn what_a_standard_filter_is_refused_for_at_build() {
    assert!(with_filter(Filter::greater_than("weight", Parameter::named("limit"))).is_ok());
    assert!(
        with_filter(Filter::at_least("weight", 20)).is_ok(),
        "a whole number stands for a fraction"
    );
    assert!(
        with_filter(Filter::absent("zone")).is_ok(),
        "absent on a key that always has one"
    );
    assert!(with_filter(Filter::present("zone")).is_ok());
    assert!(with_filter(Filter::equal("label", Parameter::named("label"))).is_err());
    assert_eq!(
        refused(Filter::equal("colour", "red")),
        FilterRefusal::KeyNotDeclared {
            place: "Dock".into(),
            key: "colour".into()
        }
    );
    for filter in [
        Filter::equal("weight", 20.0),
        Filter::not_equal("weight", 20.0),
        Filter::one_of("weight", [20.0]),
    ] {
        assert!(
            matches!(
                refused(filter.clone()),
                FilterRefusal::EqualityOnFraction { .. }
            ),
            "{filter:?}"
        );
    }
    for filter in [
        Filter::less_than("rush", true),
        Filter::at_most("rush", true),
        Filter::greater_than("rush", false),
        Filter::at_least("rush", false),
    ] {
        assert!(
            matches!(
                refused(filter.clone()),
                FilterRefusal::OrderOnBoolean { .. }
            ),
            "{filter:?}"
        );
    }
    for filter in [
        Filter::equal("zone", "seven"),
        Filter::equal("zone", true),
        Filter::greater_than("zone", 2.5),
        Filter::one_of("courier", [KeyValue::from("Ada"), KeyValue::Int(3)]),
    ] {
        assert!(
            matches!(
                refused(filter.clone()),
                FilterRefusal::ValueOfAnotherKind { .. }
            ),
            "{filter:?}"
        );
    }
    assert!(matches!(
        refused(Filter::equal("zone", Parameter::named("home"))),
        FilterRefusal::NoSuchParameter { .. }
    ));
    assert!(matches!(
        refused(Filter::equal("zone", Parameter::named("limit"))),
        FilterRefusal::ParameterOfAnotherKind { .. }
    ));
    assert!(matches!(
        refused(Filter::equal("courier", Parameter::named("opaque"))),
        FilterRefusal::ParameterOfAnotherType { .. }
    ));
    for (filter, function) in empty_keys() {
        assert_eq!(refused(filter), empty_key(function));
    }
    assert!(matches!(
        refused(Filter::one_of("zone", Vec::<i64>::new())),
        FilterRefusal::EmptyOneOf { .. }
    ));
    assert!(matches!(
        refused(Filter::all_of([])),
        FilterRefusal::EmptyAllOf
    ));
    assert!(matches!(
        refused(Filter::function("short", |name: &String| name.len() < 4)),
        FilterRefusal::FunctionOfAnotherType { .. }
    ));
}

/// A filter over all is written only on a reset or a survey arc (the
/// others have no `filter_all`); one taken from such an arc and put on
/// another arc, or inside `all_of`, is refused at build.
#[test]
fn a_filter_over_all_anywhere_but_alone_on_an_arc_of_all_is_refused() {
    let net = depot();
    let lift = net
        .transitions()
        .find(|(_, info)| info.name == "lift")
        .map(|(_, info)| info.filters[0].clone().expect("lift's filter"))
        .unwrap();
    assert_eq!(lift.name(), "two_heaviest");
    for filter in [lift.clone(), Filter::all_of([lift.clone()])] {
        assert!(
            matches!(refused(filter), FilterRefusal::OverAllMisplaced { .. }),
            "on a take arc"
        );
    }
    let mut b = NetBuilder::new();
    let dock = b.place::<Parcel>("Dock");
    let out = b.place::<Parcel>("Out");
    b.transition("hold", (), (out.named("out").at_most(1),), || {
        (None::<Parcel>,)
    })
    .inhibitor(InhibitorArc::new(dock).filter(lift).named("rush"));
    assert!(matches!(
        b.build(),
        Err(BuildError::FilterRefused { refusal, .. })
            if matches!(*refusal, FilterRefusal::OverAllMisplaced { .. })
    ));
}

/// A filter over all that returns a token it was not handed fails as a
/// guard that panics does: the panic goes on to the caller, and the net
/// is left as it was.
#[test]
fn a_filter_over_all_that_returns_a_stranger_panics_and_moves_nothing() {
    static STRANGER: Parcel = Parcel {
        id: String::new(),
        weight: 0.0,
        zone: 0,
        courier: None,
    };
    let mut b = NetBuilder::new();
    let heap = b.place::<Parcel>("Heap");
    let out = b.place::<Parcel>("Out");
    b.seed(heap, [parcel("a", 1.0, 1, None)]);
    b.transition(
        "take",
        (ResetArc::new(heap)
            .at_least(1)
            .filter_all("stranger", |_: &[&Parcel]| vec![&STRANGER])
            .named("parcels"),),
        (out.named("out").passing_on("parcels"),),
        |parcels: Vec<Lent<Parcel>>| (parcels.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    );
    let mut net = b.build().unwrap();
    let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| net.step()));
    let message = step.expect_err("the filter's error is a panic");
    let message = message
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(
        message.contains("filter over all \"stranger\" returned a token it was not handed"),
        "{message}"
    );
    assert_eq!(net.count(heap.id()), 1, "nothing moved");
    assert!(net.in_flight().is_empty());
}

/// A designer's filter that panics fails as a guard that panics does.
#[test]
fn a_designer_s_filter_that_panics_goes_on_to_the_caller() {
    let mut b = NetBuilder::new();
    let held = b.place::<Parcel>("Held");
    let out = b.place::<Parcel>("Out");
    b.seed(held, [parcel("a", 1.0, 1, None)]);
    b.transition(
        "claim",
        (TakeArc::new(held)
            .filter(Filter::function("broken", |_: &Parcel| -> bool {
                panic!("the filter broke")
            }))
            .named("parcel"),),
        (out.named("out").passing_on("parcel"),),
        |parcel: Lent<Parcel>| (parcel.pass_on(),),
    );
    let mut net = b.build().unwrap();
    let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| net.step()));
    assert!(step.is_err());
    assert_eq!(net.count(held.id()), 1, "nothing moved");
}

/// A transition asks for a parameter by name and type; the net refuses a
/// name it lacks, a name at another type, an arc named as a parameter, and
/// a name given twice.
#[test]
fn named_parameters_are_checked_at_build() {
    fn net(asked: impl FnOnce(&mut NetBuilder, PlaceRef<Parcel>, PlaceRef<Parcel>)) -> BuildError {
        let mut b = NetBuilder::new();
        let dock = b.place::<Parcel>("Dock");
        let out = b.place::<Parcel>("Out");
        b.param("limit", 20.0);
        asked(&mut b, dock, out);
        b.build().expect_err("refused")
    }
    let missing = net(|b, dock, out| {
        b.transition(
            "weigh",
            (
                TakeArc::new(dock).named("parcel"),
                Param::<f64>::named("ceiling"),
            ),
            (out.named("out").passing_on("parcel"),),
            |parcel: Lent<Parcel>, _: f64| (parcel.pass_on(),),
        );
    });
    assert!(matches!(missing, BuildError::MissingParam { ref name, .. } if name == "ceiling"));
    let mismatch = net(|b, dock, out| {
        b.transition(
            "weigh",
            (
                TakeArc::new(dock).named("parcel"),
                Param::<i64>::named("limit"),
            ),
            (out.named("out").passing_on("parcel"),),
            |parcel: Lent<Parcel>, _: i64| (parcel.pass_on(),),
        );
    });
    assert!(matches!(mismatch, BuildError::ParamTypeMismatch { ref name, .. } if name == "limit"));
    let clash = net(|b, dock, out| {
        b.transition(
            "weigh",
            (TakeArc::new(dock).named("limit"),),
            (out.named("out").passing_on("limit"),),
            |parcel: Lent<Parcel>| (parcel.pass_on(),),
        );
    });
    assert!(matches!(clash, BuildError::InputNamedAsParam { ref name, .. } if name == "limit"));
    let twice = net(|b, _, _| b.param("limit", 30.0));
    assert!(matches!(twice, BuildError::DuplicateParamName { ref name, .. } if name == "limit"));
}

// ----- binding functions, and functions that fail ------------------------------

/// Parcels with no courier, each by its id, weight and zone.
fn parcels(given: &[(&str, f64, i64)]) -> Vec<Parcel> {
    given
        .iter()
        .map(|&(id, weight, zone)| parcel(id, weight, zone, None))
        .collect()
}

fn pallet(id: &str, zone: i64, carries: f64) -> Pallet {
    Pallet {
        id: id.to_owned(),
        zone,
        carries,
    }
}

/// `net` with these parcels put in at `name`, a port, oldest first.
fn put(net: &mut Net, name: &str, parcels: Vec<Parcel>) {
    let place = place(net, name);
    for parcel in parcels {
        net.put(place, parcel);
    }
}

fn put_pallets(net: &mut Net, pallets: Vec<Pallet>) {
    let place = net
        .place_ref::<Pallet>("Pallets")
        .expect("a place of pallets");
    for pallet in pallets {
        net.put(place, pallet);
    }
}

/// The ids of the pallets in `Pallets`, oldest first.
fn pallet_ids(net: &Net) -> Vec<String> {
    let place = net
        .place_ref::<Pallet>("Pallets")
        .expect("a place of pallets");
    net.tokens(place.id())
        .map(|(token, _)| net.token::<Pallet>(place.id(), token).unwrap().id.clone())
        .collect()
}

/// One call of `pick`'s binding function or guard: its name, the ids of
/// the parcels it was handed, in the order handed, and of the pallet.
type Call = (&'static str, Vec<String>, String);

/// Every call recorded, in the order made.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<Call>>>);

impl Asked {
    fn record(&self, name: &'static str, parcels: &[&Parcel], pallet: &Pallet) {
        let ids = parcels.iter().map(|parcel| parcel.id.clone()).collect();
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((name, ids, pallet.id.clone()));
    }

    /// The calls recorded since the last take, which forgets them.
    fn take(&self) -> Vec<Call> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn call(name: &'static str, parcels: &[&str], pallet: &str) -> Call {
    (
        name,
        parcels.iter().map(|&id| id.to_owned()).collect(),
        pallet.to_owned(),
    )
}

/// A closure shaped as `pick`'s binding function, its answer borrowing what
/// it was handed.
fn choosing<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, Parcel>, &'a Pallet) -> Option<(Vec<&'a Parcel>,)>,
{
    f
}

/// The depot, its `pick` asking the twin's `heaviest_pair` and
/// `light_enough` and recording each call in `asked`.
fn asking(asked: &Asked) -> Net {
    let (chose, weighed) = (asked.clone(), asked.clone());
    let choose = choosing(move |parcels: Candidates<'_, Parcel>, pallet: &Pallet| {
        chose.record("heaviest_pair", &parcels, pallet);
        nets::depot::heaviest_pair(parcels, pallet)
    });
    let weigh = move |parcels: &[&Parcel], pallet: &Pallet| {
        weighed.record("light_enough", parcels, pallet);
        nets::depot::light_enough(parcels, pallet)
    };
    let mut net = nets::depot::depot_with(choose, weigh).expect("depot builds");
    // Recorded, so not checked: the check asks every function again.
    net.check_kept_answers(false);
    net
}

/// `pick` hands `heaviest_pair` every free parcel of `Shelf` and the
/// pallet the engine picked, and `light_enough` the pair it answered,
/// oldest first, each once a pallet: the heaviest two of the pallet's
/// zone, not the oldest two. A parcel `scan` reads is no candidate, and
/// `pick` does not wait for it. Where `light_enough` turns a pair down,
/// the search goes on to the next pallet, for which `heaviest_pair` is
/// asked again.
#[test]
fn pick_asks_for_each_pallet_the_search_tries_and_hands_over_free_parcels() {
    let asked = Asked::default();
    let mut net = asking(&asked);
    put(
        &mut net,
        "Shelf",
        parcels(&[
            ("p1", 3.0, 1),
            ("p2", 9.0, 1),
            ("p3", 4.0, 1),
            ("p4", 8.0, 1),
        ]),
    );
    put_pallets(&mut net, vec![pallet("A", 1, 30.0)]);
    fire(&mut net, "pick");
    assert_eq!(
        asked.take(),
        [
            call("heaviest_pair", &["p1", "p2", "p3", "p4"], "A"),
            call("light_enough", &["p2", "p4"], "A"),
        ]
    );
    assert_eq!(
        ids(&net, "Picked"),
        ["p2", "p4"],
        "the heaviest two, not the oldest two"
    );

    put(&mut net, "Shelf", parcels(&[("p5", 2.0, 1)]));
    put_pallets(&mut net, vec![pallet("B", 1, 30.0)]);
    let scan = net.transition_named("scan").expect("scan");
    let scanning = net
        .fire(scan)
        .expect("it is reserved")
        .expect("named, so reserved");
    assert!(scanning.is_reserved(), "it reads p1 until it is launched");
    asked.take();
    fire(&mut net, "pick");
    assert_eq!(
        asked.take(),
        [
            call("heaviest_pair", &["p3", "p5"], "B"),
            call("light_enough", &["p3", "p5"], "B"),
        ],
        "p1, being read, is no candidate, and pick does not wait for it"
    );
    let scanned = net
        .launch_with(scan, LaunchValue::None, Launch::WAIT)
        .expect("it launches");
    assert!(scanned.outcome().is_some_and(Outcome::landed));

    put(
        &mut net,
        "Shelf",
        parcels(&[
            ("p6", 12.0, 2),
            ("p7", 15.0, 3),
            ("p8", 10.0, 2),
            ("p9", 20.0, 3),
        ]),
    );
    put_pallets(&mut net, vec![pallet("C", 2, 20.0), pallet("D", 3, 40.0)]);
    asked.take();
    fire(&mut net, "pick");
    let shelf = ["p1", "p6", "p7", "p8", "p9"];
    assert_eq!(
        asked.take(),
        [
            call("heaviest_pair", &shelf, "C"),
            call("light_enough", &["p6", "p8"], "C"),
            call("heaviest_pair", &shelf, "D"),
            call("light_enough", &["p7", "p9"], "D"),
        ],
        "the guard turns C down, and the function is asked again for D"
    );
    assert_eq!(ids(&net, "Picked"), ["p2", "p4", "p3", "p5", "p7", "p9"]);
    assert_eq!(pallet_ids(&net), ["C"]);
}

/// `consolidate` shares the trailer's four places evenly between the two
/// bays, two from each, where declaration order would take three and one.
#[test]
fn consolidate_shares_the_trailer_evenly_between_the_bays() {
    let mut net = depot();
    put(
        &mut net,
        "North Bay",
        parcels(&[("n1", 5.0, 4), ("n2", 6.0, 4), ("n3", 7.0, 4)]),
    );
    put(
        &mut net,
        "South Bay",
        parcels(&[("s1", 5.0, 5), ("s2", 6.0, 5)]),
    );
    let bookings = net
        .place_ref::<String>("Bookings")
        .expect("a place of bookings");
    net.put(bookings, "evening".to_owned());
    fire(&mut net, "consolidate");
    assert_eq!(ids(&net, "Trailer"), ["n1", "n2", "s1", "s2"]);
    assert_eq!(ids(&net, "North Bay"), ["n3"]);
    assert_eq!(net.count(bookings.id()), 0);
}

/// The message of the panic a named fire of `name` goes on with, which
/// takes nothing.
fn fire_panics(net: &mut Net, name: &str) -> String {
    let transition = net.transition_named(name).expect("a transition");
    let fired = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        net.fire_with(transition, Launch::WAIT)
    }));
    let payload = fired.expect_err("the function's failure is a panic");
    payload
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default()
}

/// A parcel of zone 0 on the shelf, a label never read, fails
/// `heaviest_pair`: `pick` is told `binding_failed`, and a fire of it
/// panics with the function's message and takes nothing.
#[test]
fn a_label_never_read_fails_heaviest_pair() {
    let mut net = depot();
    put(
        &mut net,
        "Shelf",
        parcels(&[("p1", 3.0, 1), ("p10", 6.0, 0)]),
    );
    put_pallets(&mut net, vec![pallet("C", 2, 20.0)]);
    let pick = net
        .transition_status(net.transition_named("pick").unwrap())
        .unwrap();
    assert_eq!(
        (pick.enabled, pick.binding_failed, pick.enabling_failed),
        (false, true, false)
    );
    assert_eq!(
        fire_panics(&mut net, "pick"),
        "the label of parcel p10 was never read"
    );
    assert_eq!(ids(&net, "Shelf"), ["p1", "p10"], "nothing taken");
    assert_eq!(pallet_ids(&net), ["C"]);
    assert!(net.in_flight().is_empty());
}

/// A returned parcel of zone 0 fails the guard `labelled`: `send_back` is
/// told `enabling_failed`, and a fire of it panics with the guard's
/// message and takes nothing.
#[test]
fn a_label_never_read_fails_labelled() {
    let mut net = depot();
    put(&mut net, "Returns", parcels(&[("r1", 7.0, 0)]));
    let send_back = net
        .transition_status(net.transition_named("send_back").unwrap())
        .unwrap();
    assert_eq!(
        (
            send_back.enabled,
            send_back.enabling_failed,
            send_back.binding_failed
        ),
        (false, true, false)
    );
    assert_eq!(
        fire_panics(&mut net, "send_back"),
        "the label of parcel r1 was never read"
    );
    assert_eq!(ids(&net, "Returns"), ["r1"], "nothing taken");
    assert!(net.in_flight().is_empty());
}

// ----- the wire ----------------------------------------------------------------

/// The depot behind an `Owner`, loaded, and the returns of its functions.
struct Wire {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl Wire {
    fn loaded() -> Wire {
        let mut owner = Owner::new(
            nets::depot_registry(),
            Default::default(),
            Duration::from_secs(30),
        );
        let wakes = Wakes::of(&mut owner);
        let mut wire = Wire {
            owner,
            wakes,
            next: 0,
        };
        wire.send("load", json!({"net": "depot", "threads": 4}));
        wire
    }

    /// The lines of a request, and those of each transition function's
    /// return while a firing is in flight.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, request, true)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().cloned().expect("a response");
        assert!(last.get("result").is_some(), "{last}");
        last["result"].clone()
    }

    fn error(&mut self, method: &str, params: Value) -> String {
        let lines = self.send(method, params);
        lines.last().unwrap()["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("an error, not {lines:?}"))
            .to_owned()
    }
}

/// Every arc's filter goes out in the shape the brief gives, `function`
/// first, and a key that may be absent says so.
#[test]
fn the_topology_says_every_filter_and_the_optional_key() {
    let mut wire = Wire::loaded();
    let state = wire.result("get_state", json!({}));
    let topology = &state["topology"];
    assert_eq!(
        topology["places"][0]["keys"],
        json!([{"name": "weight", "kind": "real"}, {"name": "zone", "kind": "whole"},
               {"name": "courier", "kind": "string", "optional": true}])
    );
    assert!(
        topology["places"][4].get("keys").is_none(),
        "Crane declares none"
    );
    let filters: Vec<(String, String, Value)> = topology["arcs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|arc| arc.get("filter").is_some())
        .map(|arc| {
            (
                arc["transition"].as_str().unwrap().to_owned(),
                arc["name"].as_str().unwrap().to_owned(),
                arc["filter"].clone(),
            )
        })
        .collect();
    let limit = json!({"function": "at_most", "key": "weight", "parameter": "limit"});
    assert_eq!(
        filters,
        [
            (
                "weigh_heavy".into(),
                "parcel".into(),
                json!({"function": "greater_than", "key": "weight", "parameter": "limit"})
            ),
            (
                "weigh_light".into(),
                "parcel".into(),
                json!({"function": "all_of", "filters": [limit, {"function": "present", "key": "courier"}]})
            ),
            (
                "hold".into(),
                "parcel".into(),
                json!({"function": "all_of", "filters": [limit, {"function": "absent", "key": "courier"}]})
            ),
            (
                "lift".into(),
                "parcels".into(),
                json!({"function": "two_heaviest", "over": "all"})
            ),
            (
                "load_van".into(),
                "parcels".into(),
                json!({"function": "equal", "key": "zone", "parameter": "home"})
            ),
            (
                "load_truck".into(),
                "parcel".into(),
                json!({"function": "not_equal", "key": "zone", "parameter": "home"})
            ),
            (
                "load_truck".into(),
                "rush".into(),
                json!({"function": "one_of", "key": "zone", "values": [7, 9]})
            ),
            (
                "claim".into(),
                "parcel".into(),
                json!({"function": "even_zone"})
            ),
        ]
    );
}

#[test]
fn a_parcel_with_no_courier_has_the_key_left_off_on_the_wire() {
    let mut wire = Wire::loaded();
    let lines = wire.send(
        "inject",
        json!({"place": "Dock", "token": {"id": "p1", "weight": 12.5, "zone": 2}}),
    );
    let added = lines
        .iter()
        .find(|line| line["method"] == "added")
        .expect("added");
    assert_eq!(added["params"]["keys"], json!({"weight": 12.5, "zone": 2}));
    wire.send(
        "inject",
        json!({"place": "Dock", "token": {"id": "p2", "weight": 20.0, "zone": 1, "courier": "Ada"}}),
    );
    let values = wire.result("distinct", json!({"key": "courier"}));
    assert_eq!(values["values"], json!(["Ada"]));
    let none = wire.result(
        "query",
        json!({"filter": {"function": "not_equal", "key": "courier", "value": "Ada"}}),
    );
    assert_eq!(none["count"], 1);
    assert_eq!(
        none["matches"][0]["token"]["keys"],
        json!({"weight": 12.5, "zone": 2})
    );
    let over = wire.result(
        "query",
        json!({"filter": {"function": "greater_than", "key": "weight", "value": 20}}),
    );
    assert_eq!(over["count"], 0, "20.0 is not over 20");
}

/// A filter refused for a value of another kind than its key writes the
/// value as it is, a string in quotes and a number as a number.
#[test]
fn a_filter_refused_for_its_value_writes_the_value_as_it_is() {
    let mut wire = Wire::loaded();
    for (key, value, written) in [
        ("zone", json!("north"), "\"north\""),
        ("zone", json!(true), "true"),
        ("courier", json!(3), "3"),
        ("courier", json!(2.5), "2.5"),
    ] {
        let filter = json!({"function": "equal", "key": key, "value": value});
        let lines = wire.send("query", json!({ "filter": filter }));
        let message = lines.last().expect("an answer")["error"]["message"]
            .as_str()
            .expect("words");
        assert!(
            message.ends_with(&format!(", and is compared with {written}")),
            "{message}"
        );
    }
}

/// A request's filter is the standard ones alone, in their shape: a
/// function the runner does not have, a filter over all, equality on the
/// fraction key, and a value beside a parameter are each `invalid_params`.
#[test]
fn a_request_s_filter_that_is_refused_is_invalid_params() {
    let mut wire = Wire::loaded();
    for filter in [
        json!({"function": "equal", "key": "weight", "value": 20.0}),
        json!({"function": "even_zone"}),
        json!({"function": "two_heaviest", "over": "all"}),
        json!({"function": "greater_than", "key": "weight", "value": 20.0, "parameter": "limit"}),
        json!({"function": "less_than", "key": "zone", "value": "north"}),
        json!({"key": "zone", "values": [7]}),
    ] {
        assert_eq!(
            wire.error("query", json!({ "filter": filter })),
            "invalid_params",
            "{filter}"
        );
        assert_eq!(
            wire.error("set_filter", json!({ "filter": filter })),
            "invalid_params",
            "{filter}"
        );
    }
    let set = wire.result(
        "set_filter",
        json!({"filter": {"function": "present", "key": "courier"}, "places": ["Dock"]}),
    );
    assert!(set.get("marking_stamp").is_some());
}

/// So is one that names its key by the empty string (PROTOCOL.md §2), with
/// what is wrong, also inside `all_of`, whichever places it covers, one the net
/// does not have among them, as for any filter of the wrong shape.
#[test]
fn a_request_s_filter_with_an_empty_key_is_invalid_params() {
    let mut wire = Wire::loaded();
    for (function, filter) in [
        (
            "at_most",
            json!({"function": "at_most", "key": "", "value": 1}),
        ),
        (
            "equal",
            json!({"function": "equal", "key": "", "parameter": "limit"}),
        ),
        (
            "one_of",
            json!({"function": "one_of", "key": "", "values": [1]}),
        ),
        ("absent", json!({"function": "absent", "key": ""})),
        ("present", json!({"function": "present", "key": ""})),
        (
            "present",
            json!({"function": "all_of", "filters": [{"function": "present", "key": ""}]}),
        ),
    ] {
        for method in ["query", "set_filter"] {
            for places in [json!(null), json!([]), json!(["Dock"]), json!(["Nowhere"])] {
                let asked = json!({"filter": filter, "places": places});
                let lines = wire.send(method, asked);
                let words = format!(
                    "the key of filter {function:?} is a name, a string of one character or more"
                );
                assert_eq!(
                    lines.last().expect("an answer")["error"],
                    json!({"code": "invalid_params", "message": words}),
                    "{method} {filter}, {places}"
                );
            }
        }
    }
}

#[test]
fn set_param_changes_the_limit_a_filter_reads() {
    let mut wire = Wire::loaded();
    wire.send(
        "inject",
        json!({"place": "Dock", "token": {"id": "p", "weight": 10.0, "zone": 2}}),
    );
    let within = json!({"filter": {"function": "at_most", "key": "weight", "parameter": "limit"}});
    assert_eq!(wire.result("query", within.clone())["count"], 1);
    let lines = wire.send("set_param", json!({"param": "limit", "value": 4.0}));
    assert_eq!(lines[0]["method"], "param_changed");
    assert_eq!(lines[0]["params"]["param"], "limit");
    assert_eq!(wire.result("query", within.clone())["count"], 0);
    wire.send("set_param", json!({"param": "limit", "value": 12}));
    assert_eq!(
        wire.result("query", within)["count"],
        1,
        "a whole number is taken for a parameter with a fraction"
    );
    assert_eq!(
        wire.error("set_param", json!({"param": "limit", "value": "heavy"})),
        "invalid_params"
    );
}

/// A transition's constants are fixed when the net is built, so a
/// `set_param` that names a transition is refused and changes nothing; a
/// `null` there is an absent field.
#[test]
fn set_param_refuses_a_transition() {
    let mut wire = Wire::loaded();
    // All of it but the real clock's reading, which moves by itself.
    let state = |wire: &mut Wire| {
        let mut state = wire.result("get_state", json!({}));
        state.as_object_mut().expect("a state").remove("clock");
        state
    };
    let before = state(&mut wire);
    assert_eq!(
        wire.error(
            "set_param",
            json!({"param": "limit", "value": 4.0, "transition": "Load"})
        ),
        "invalid_params"
    );
    assert_eq!(state(&mut wire), before);
    let lines = wire.send(
        "set_param",
        json!({"param": "limit", "value": 4.0, "transition": null}),
    );
    assert_eq!(lines[0]["method"], "param_changed");
}

/// One name stands for one designer's filter in a net: the same function
/// on two arcs is allowed, two functions under one name are refused.
#[test]
fn two_functions_under_one_filter_name_are_refused() {
    fn net(second: Filter) -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let held = b.place::<Parcel>("Held");
        let out = b.place::<Parcel>("Out");
        let even = Filter::function("even_zone", nets::depot::even_zone);
        for (name, filter) in [("first", even), ("second", second)] {
            b.transition(
                name,
                (TakeArc::new(held).filter(filter).named("parcel"),),
                (out.named("out").passing_on("parcel"),),
                |parcel: Lent<Parcel>| (parcel.pass_on(),),
            );
        }
        b.build()
    }
    assert!(net(Filter::function("even_zone", nets::depot::even_zone)).is_ok());
    for other in [
        Filter::function("even_zone", |p: &Parcel| p.zone % 2 == 1),
        Filter::all_of([Filter::function("even_zone", |p: &Parcel| p.zone == 2)]),
    ] {
        assert!(matches!(
            net(other),
            Err(BuildError::DuplicateFunctionName { ref name, .. }) if name == "even_zone"
        ));
    }
}
