//! Input arcs with a filter (DESIGN §8.3, "An arc with a filter").
//!
//! A `TakeArc` with a filter takes, and a `ReadArc` with a filter lends, the first
//! token in queue order whose keys a filter accepts, leaving every other
//! token where it is with its id. What is tested here is that promise
//! (whether the transition is enabled, the token chosen, the events, the restore, the index kept
//! right) and the arcs' place in everything else that reads arcs: the
//! build checks, the read API and its serialised form, detachability, the
//! two opt-in checks and the drivers. The wildlife example
//! (`examples/wildlife.rs`) holds the proposal's own acceptance test.

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    ArcInfo, ArcKind, BuildError, Count, Does, Event, FailureKind, Filter, FilterRefusal, FiringId,
    Guard, InhibitorArc, InputToken, KeyKind, Lent, Net, NetBuilder, NetError, NotEnabledReason,
    OutputCount, Parameter, PlaceId, PlaceRef, PlacedToken, Query, ReadArc, TakeArc, TokenId,
    TransitionId,
};

use crate::support;
use support::{UNTIMED, Waiting, timeless};

fn take(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Take,
    }
}

fn placed(arc: usize, place: PlaceId, id: TokenId) -> PlacedToken {
    PlacedToken { arc, place, id }
}

/// A read arc of one token, lent where it lies.
const READ: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::One,
};
/// A take arc of one token.
const TAKE: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::One,
};

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Animal {
    name: String,
    class: String,
    legs: i64,
}

fn animal(name: &str, class: &str, legs: i64) -> Animal {
    Animal {
        name: name.to_owned(),
        class: class.to_owned(),
        legs,
    }
}

#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("dropped it")
    }
}

impl std::error::Error for Broken {}

/// `name`, `class` and `legs`: a key of each kind of value but booleans.
fn declare_keys(b: &mut NetBuilder, place: PlaceRef<Animal>) {
    b.key(place, "name", |a: &Animal| a.name.clone());
    b.key(place, "class", |a: &Animal| a.class.clone());
    b.key(place, "legs", |a: &Animal| a.legs);
}

fn birds() -> Filter {
    Filter::equal("class", "Bird")
}

fn mammals() -> Filter {
    Filter::equal("class", "Mammal")
}

/// A barn with keys and a yard without, the barn seeded with these animals.
/// Animals arrive at the barn, its port.
struct Farm {
    b: NetBuilder,
    barn: PlaceRef<Animal>,
    yard: PlaceRef<Animal>,
}

fn farm(seed: &[(&str, &str, i64)]) -> Farm {
    let mut b = NetBuilder::new();
    let barn = b.place::<Animal>("Barn");
    let yard = b.place::<Animal>("Yard");
    declare_keys(&mut b, barn);
    b.port(barn);
    b.seed(
        barn,
        seed.iter()
            .map(|&(name, class, legs)| animal(name, class, legs)),
    );
    Farm { b, barn, yard }
}

/// The ids of a place's tokens, in queue order.
fn ids(net: &Net, place: PlaceRef<Animal>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

/// The names of a place's animals, in queue order.
fn names(net: &Net, place: PlaceRef<Animal>) -> Vec<String> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<Animal>(place.id(), id).unwrap().name.clone())
        .collect()
}

/// The id of the animal of this name in a place.
fn id_of(net: &Net, place: PlaceRef<Animal>, name: &str) -> TokenId {
    net.tokens(place.id())
        .find(|(id, _)| net.token::<Animal>(place.id(), *id).unwrap().name == name)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no {name} in {place:?}"))
}

/// The net's indexed answers against a snapshot's scanned ones, for the
/// questions a keyed arc asks and a few more.
fn index_agrees(net: &Net) {
    let snapshot = net.snapshot().expect("every place clones");
    let mut queries = vec![Query::from(birds()), Query::from(mammals()), Query::new()];
    for key in ["name", "class", "legs"] {
        for value in net.distinct_values(key, None) {
            queries.push(Query::from(Filter::equal(key, value)));
        }
    }
    for query in &queries {
        assert_eq!(
            net.query(query).unwrap(),
            snapshot.query(query).unwrap(),
            "{query:?}"
        );
    }
    for key in ["name", "class", "legs"] {
        assert_eq!(
            net.distinct_values(key, None),
            snapshot.distinct_values(key, None),
            "{key}"
        );
    }
}

// ----- enabled transitions -------------------------------------------------

#[test]
fn a_keyed_arc_is_enabled_only_while_its_place_holds_a_match() {
    let Farm { mut b, barn, yard } = farm(&[("Cow", "Mammal", 4)]);
    let pick = b
        .transition(
            "Pick",
            (TakeArc::new(barn).filter(birds()).named("barn"),),
            (yard.named("yard").passing_on("barn"),),
            |a: Lent<Animal>| (a.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();

    assert_eq!(net.count(barn.id()), 1, "not empty");
    assert!(!net.transition_status(pick).unwrap().enabled, "but no bird");
    assert!(net.enabled().is_empty());
    assert!(matches!(
        net.fire_and_wait(pick),
        Err(NetError::NotEnabled { transition, .. }) if transition == pick
    ));
    assert!(matches!(
        net.fire(pick),
        Err(NetError::NotEnabled {
            reason,
            ..
        }) if *reason == NotEnabledReason::NoBinding
    ));
    assert_eq!(net.step_one().unwrap(), None);

    net.put(barn, animal("Hen", "Bird", 2));
    assert_eq!(net.enabled(), [pick]);
    assert_eq!(net.step_one().unwrap(), Some(pick));
    assert!(
        !net.transition_status(pick).unwrap().enabled,
        "the one bird is gone"
    );
    assert_eq!(names(&net, barn), ["Cow"]);
    assert_eq!(names(&net, yard), ["Hen"]);
}

/// The guard is handed only what the filter accepts, and the search goes
/// past a token the guard refuses to the next the filter accepts.
#[test]
fn the_guard_is_handed_what_the_filter_accepts_and_the_search_goes_past_a_refusal() {
    let Farm { mut b, barn, yard } = farm(&[("Cow", "Mammal", 4), ("Emu", "Bird", 2)]);
    let pick = b
        .transition(
            "Pick",
            (TakeArc::new(barn).filter(birds()).named("barn"),),
            (yard.named("yard").passing_on("barn"),),
            |a: Lent<Animal>| (a.pass_on(),),
        )
        // Only a bird with a short name may go.
        .guard(Guard::function("short_name", ("barn",), |a: &Animal| {
            assert_eq!(a.class, "Bird", "handed only a bird");
            a.name.len() <= 3
        }))
        .id();
    let mut net = b.build().unwrap();

    assert!(net.transition_status(pick).unwrap().enabled);
    net.fire_and_wait(pick).unwrap();
    assert_eq!(names(&net, yard), ["Emu"]);
    assert!(!net.transition_status(pick).unwrap().enabled, "no bird");

    net.put(barn, animal("Ostrich", "Bird", 2));
    assert!(
        !net.transition_status(pick).unwrap().enabled,
        "a bird, but the guard says no"
    );
    net.put(barn, animal("Hen", "Bird", 2));
    net.fire_and_wait(pick).unwrap();
    assert_eq!(names(&net, yard), ["Emu", "Hen"], "past the ostrich");
    assert_eq!(names(&net, barn), ["Cow", "Ostrich"]);
}

// ----- the token chosen, and the events -------------------------------------

#[test]
fn the_oldest_match_is_taken_not_the_front_and_nothing_else_moves() {
    let Farm { mut b, barn, yard } = farm(&[
        ("Cow", "Mammal", 4),
        ("Hen", "Bird", 2),
        ("Pig", "Mammal", 4),
        ("Duck", "Bird", 2),
    ]);
    let pick = b
        .transition(
            "Pick",
            (TakeArc::new(barn).filter(birds()).named("barn"),),
            (yard.named("yard").passing_on("barn"),),
            |a: Lent<Animal>| (a.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let [cow, hen, pig, duck] = ids(&net, barn)[..] else {
        panic!("four animals")
    };
    assert_eq!(net.first_match(barn.id(), &birds()).unwrap(), Some(hen));

    net.fire_and_wait(pick).unwrap();
    let events: Vec<Event> = net.drain_events().collect();
    let [
        Event::Launched {
            tokens: Some(tokens),
            ..
        },
        Event::Landed { produced, .. },
    ] = &events[..]
    else {
        panic!("one firing and nothing else, no Removed or Added: {events:?}")
    };
    assert_eq!(tokens, &[take(0, barn.id(), hen)]);
    assert_eq!(produced.len(), 1);
    assert_eq!(
        ids(&net, barn),
        [cow, pig, duck],
        "the rest keep ids and order"
    );
    index_agrees(&net);

    // A fire that returns at launch names the same one token at launch.
    let firing = net.fire(pick).unwrap().expect("named");
    assert_eq!(
        timeless(net.drain_events()),
        [Event::Launched {
            firing: FiringId::new(2),
            transition: pick,
            launched_at: UNTIMED,
            tokens: Some(vec![take(0, barn.id(), duck)]),
            launch_value: petritype::control::Value::None,
            due_at: None,
            deadline_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: vec![],
        }]
    );
    let outcomes = net.wait(&[firing]).unwrap();
    assert!(outcomes[0].landed(), "{outcomes:?}");
    assert_eq!(ids(&net, barn), [cow, pig]);
    assert_eq!(names(&net, yard), ["Hen", "Duck"]);
    assert!(!net.transition_status(pick).unwrap().enabled);
    index_agrees(&net);
}

/// A filter every token passes (`present` on a key every token has) takes
/// the front token, as a plain `TakeArc` would; a filter on a key the place
/// does not declare is refused when the net is built, though the place has
/// other keys.
#[test]
fn a_filter_every_token_passes_takes_the_front_and_an_unknown_key_is_refused() {
    let farm_with = |unknown: bool| {
        let Farm { mut b, barn, yard } = farm(&[("Cow", "Mammal", 4), ("Hen", "Bird", 2)]);
        let any = b
            .transition(
                "Any",
                (TakeArc::new(barn)
                    .filter(Filter::present("name"))
                    .named("barn"),),
                (yard.named("yard").passing_on("barn"),),
                |a: Lent<Animal>| (a.pass_on(),),
            )
            .id();
        if unknown {
            b.transition(
                "Brown",
                (TakeArc::new(barn)
                    .filter(Filter::equal("colour", "Brown"))
                    .named("barn"),),
                (yard.named("yard").passing_on("barn"),),
                |a: Lent<Animal>| (a.pass_on(),),
            );
        }
        (b.build(), any, yard)
    };
    let (built, ..) = farm_with(true);
    assert_eq!(
        built.expect_err("the barn declares no colour"),
        key_not_declared("Brown", "barn", "Barn", "colour")
    );

    let (built, any, yard) = farm_with(false);
    let mut net = built.unwrap();
    net.fire_and_wait(any).unwrap();
    assert_eq!(names(&net, yard), ["Cow"]);
}

// ----- changing the chosen token ---------------------------------------------

/// A keyed take and an output arc back to its place change the token the
/// filter chose: the changed animal is a new token, under a new id, the
/// newest in the barn, and the index follows it.
#[test]
fn a_keyed_take_puts_the_chosen_token_back_changed_as_the_newest() {
    let Farm { mut b, barn, .. } = farm(&[
        ("Hen", "Bird", 2),
        ("Cow", "Mammal", 4),
        ("Pig", "Mammal", 4),
    ]);
    let four_legged = Filter::all_of([mammals(), Filter::equal("legs", 4)]);
    let trip = b
        .transition(
            "Trip",
            (TakeArc::new(barn).filter(four_legged.clone()).named("barn"),),
            (barn.named("barn"),),
            |a: Lent<Animal>| {
                (Animal {
                    legs: a.legs - 1,
                    ..(*a).clone()
                },)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let [hen, cow, pig] = ids(&net, barn)[..] else {
        panic!("three animals")
    };
    net.fire_and_wait(trip).unwrap();
    let tripped = id_of(&net, barn, "Cow");
    assert_ne!(tripped, cow, "a new token");
    let events: Vec<Event> = timeless(net.drain_events());
    let firing = FiringId::new(1);
    assert_eq!(
        events,
        [
            Event::Launched {
                firing,
                transition: trip,
                launched_at: UNTIMED,
                tokens: Some(vec![take(0, barn.id(), cow)]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Landed {
                firing,
                transition: trip,
                produced: vec![placed(0, barn.id(), tripped)],
                note: None,
                amounts: vec![],
            },
        ]
    );
    assert_eq!(
        ids(&net, barn),
        [hen, pig, tripped],
        "the others keep their ids and order, and the cow is the newest"
    );
    assert_eq!(net.token::<Animal>(barn.id(), tripped).unwrap().legs, 3);
    assert_eq!(net.token::<Animal>(barn.id(), pig).unwrap().legs, 4);

    // Re-indexed: the cow has three legs now, so it is no longer a match,
    // and the pig is.
    let three: Vec<TokenId> = net
        .query(&Query::from(Filter::equal("legs", 3)))
        .unwrap()
        .iter()
        .map(|found| found.token)
        .collect();
    assert_eq!(three, [tripped]);
    assert_eq!(net.first_match(barn.id(), &four_legged).unwrap(), Some(pig));
    index_agrees(&net);

    net.fire_and_wait(trip).unwrap();
    assert_eq!(names(&net, barn), ["Hen", "Cow", "Pig"]);
    let pig = id_of(&net, barn, "Pig");
    assert_eq!(net.token::<Animal>(barn.id(), pig).unwrap().legs, 3);
    assert!(
        !net.transition_status(trip).unwrap().enabled,
        "no four-legged mammal left"
    );
    index_agrees(&net);
}

/// A keyed arc and a plain one in one transition, with a parameter between
/// them: each argument goes where the tuple put it.
#[test]
fn keyed_and_plain_arcs_mix_in_one_transition() {
    #[derive(Clone)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    struct Bonus(i64);

    let Farm { mut b, barn, yard } = farm(&[("Cow", "Mammal", 4), ("Hen", "Bird", 2)]);
    let feed = b.place::<i64>("Feed");
    b.seed(feed, [10, 20]);
    b.param("bonus", Bonus(1));
    b.transition(
        "Feed the bird",
        (
            TakeArc::new(feed).named("feed"),
            petritype::Param::<Bonus>::named("bonus"),
            TakeArc::new(barn).filter(birds()).named("barn"),
        ),
        (yard.named("yard"), barn.named("barn")),
        |grain: Lent<i64>, bonus: Bonus, bird: Lent<Animal>| {
            let fed = Animal {
                legs: bird.legs + *grain + bonus.0,
                ..(*bird).clone()
            };
            (fed.clone(), fed)
        },
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap();
    let hen = id_of(&net, barn, "Hen");
    assert_eq!(net.token::<Animal>(barn.id(), hen).unwrap().legs, 13);
    let copy = id_of(&net, yard, "Hen");
    assert_eq!(net.token::<Animal>(yard.id(), copy).unwrap().legs, 13);
    assert_eq!(
        net.token::<Animal>(barn.id(), ids(&net, barn)[0])
            .unwrap()
            .legs,
        4
    );
    assert_eq!(net.count(feed.id()), 1);
    index_agrees(&net);
}

// ----- failure ------------------------------------------------------------------

/// A token a failed firing took from the middle of its place goes back
/// where it was, with its id, and the index follows it.
#[test]
fn a_token_a_failed_firing_took_goes_back_where_it_was_with_its_id() {
    let Farm { mut b, barn, yard } = farm(&[("Cow", "Mammal", 4), ("Hen", "Bird", 2)]);
    let drop = b
        .transition(
            "Drop",
            (TakeArc::new(barn).filter(birds()).named("barn"),),
            (yard.named("yard"),),
            |_: Lent<Animal>| -> Result<(Animal,), Broken> { Err(Broken) },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let [cow, hen] = ids(&net, barn)[..] else {
        panic!("two animals")
    };

    let failure = net.fire_and_wait(drop).expect_err("the function fails");
    assert!(matches!(failure, NetError::FiringFailed(_)));
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: drop,
                launched_at: UNTIMED,
                tokens: Some(vec![take(0, barn.id(), hen)]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Failed {
                firing,
                transition: drop,
                kind: FailureKind::TransitionFunction,
                error: String::from("dropped it"),
                put_back: vec![placed(0, barn.id(), hen)],
                abandoned: false,
                amounts: vec![],
            },
        ]
    );
    assert_eq!(
        ids(&net, barn),
        [cow, hen],
        "the id and the position are kept"
    );
    let all: Vec<TokenId> = net
        .query(&Query::new())
        .unwrap()
        .iter()
        .map(|found| found.token)
        .collect();
    assert_eq!(all, [cow, hen], "a query reads the place in order");
    index_agrees(&net);

    // The next firing takes the same token again.
    net.fire_and_wait(drop).expect_err("still failing");
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&events[..], [
            Event::Launched { tokens: Some(tokens), .. },
            Event::Failed { kind: FailureKind::TransitionFunction, put_back, .. },
        ] if tokens == &[take(0, barn.id(), hen)] && put_back == &[placed(0, barn.id(), hen)]),
        "{events:?}"
    );
    assert_eq!(ids(&net, barn), [cow, hen]);
    index_agrees(&net);
}

// ----- parameters ---------------------------------------------------------------

/// A filter on an arc that compares with a parameter reads the net's
/// parameter each time the enabling check runs.
#[test]
fn a_filter_on_a_parameter_on_an_arc_follows_set_param() {
    let Farm { mut b, barn, yard } = farm(&[
        ("Cow", "Mammal", 4),
        ("Hen", "Bird", 2),
        ("Pig", "Mammal", 4),
    ]);
    b.param("wanted", "Bird".to_owned());
    let fetch = b
        .transition(
            "Fetch",
            (TakeArc::new(barn)
                .filter(Filter::equal("class", Parameter::named("wanted")))
                .named("barn"),),
            (yard.named("yard").passing_on("barn"),),
            |a: Lent<Animal>| (a.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();

    net.fire_and_wait(fetch).unwrap();
    assert_eq!(names(&net, yard), ["Hen"]);
    assert!(
        !net.transition_status(fetch).unwrap().enabled,
        "no bird left"
    );

    net.set_param("wanted", "Mammal".to_owned()).unwrap();
    assert!(net.transition_status(fetch).unwrap().enabled);
    net.fire_and_wait(fetch).unwrap();
    assert_eq!(names(&net, yard), ["Hen", "Cow"]);

    net.set_param("wanted", "Fish".to_owned()).unwrap();
    assert!(!net.transition_status(fetch).unwrap().enabled);
}

/// A filter on an arc names a parameter the net has, of a key type or an
/// `Option` of one, of its key's kind, or the net is refused: a parameter of
/// another type, and one of another kind than the key, the kind read off
/// its type, so that an `Option` of another kind is refused while it holds
/// `None`. A whole number fits a key with a fraction, and not the other way
/// round. The same with or without the `serde` feature.
#[test]
fn a_filter_on_a_parameter_of_another_type_or_kind_is_refused() {
    #[derive(Clone)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    struct Wanted;

    let fetch_by = |filter: Filter, param: Option<fn(&mut NetBuilder)>| {
        let Farm { mut b, barn, yard } = farm(&[("Hen", "Bird", 2)]);
        b.key(barn, "stride", |a: &Animal| a.legs as f64 * 0.5);
        if let Some(param) = param {
            param(&mut b);
        }
        let fetch = b
            .transition(
                "Fetch",
                (TakeArc::new(barn).filter(filter).named("barn"),),
                (yard.named("yard").passing_on("barn"),),
                |a: Lent<Animal>| (a.pass_on(),),
            )
            .id();
        (b.build(), fetch, yard)
    };
    let class = || Filter::equal("class", Parameter::named("wanted"));
    let legs = || Filter::equal("legs", Parameter::named("wanted"));
    let stride = || Filter::at_most("stride", Parameter::named("wanted"));
    let refused = |built: Result<Net, BuildError>| -> FilterRefusal {
        match built {
            Err(BuildError::FilterRefused {
                transition,
                arc,
                refusal,
                ..
            }) if transition == "Fetch" && arc == "barn" => *refusal,
            other => panic!("a refused filter, not {other:?}"),
        }
    };
    let of_another_kind = |key: &str, kind, parameter_kind| FilterRefusal::ParameterOfAnotherKind {
        place: "Barn".to_owned(),
        key: key.to_owned(),
        kind,
        parameter: "wanted".to_owned(),
        parameter_kind,
    };

    let (built, ..) = fetch_by(class(), None);
    assert_eq!(
        refused(built),
        FilterRefusal::NoSuchParameter {
            name: "wanted".to_owned()
        }
    );
    let (built, ..) = fetch_by(class(), Some(|b| b.param("wanted", Wanted)));
    let refusal = refused(built);
    assert_eq!(
        refusal,
        FilterRefusal::ParameterOfAnotherType {
            name: "wanted".to_owned(),
            type_name: std::any::type_name::<Wanted>(),
        }
    );
    assert_eq!(
        refusal.to_string(),
        format!(
            "parameter \"wanted\" is of type {}, and a filter compares a key only with a \
             parameter of a key type: String or &'static str; i64, i32, i16, i8, u32, u16 or u8; \
             bool; or f64; or an Option of one of these",
            std::any::type_name::<Wanted>()
        )
    );
    let (built, ..) = fetch_by(class(), Some(|b| b.param("wanted", 2_i64)));
    assert_eq!(
        refused(built),
        of_another_kind("class", KeyKind::Str, KeyKind::Int)
    );
    let (built, ..) = fetch_by(legs(), Some(|b| b.param("wanted", None::<String>)));
    let refusal = refused(built);
    assert_eq!(
        refusal,
        of_another_kind("legs", KeyKind::Int, KeyKind::Str),
        "an Option of another kind, holding None"
    );
    assert_eq!(
        refusal.to_string(),
        "key \"legs\" of place \"Barn\" is a whole number, and is compared with parameter \
         \"wanted\", which is a string"
    );
    let (built, ..) = fetch_by(legs(), Some(|b| b.param("wanted", None::<f64>)));
    assert_eq!(
        refused(built),
        of_another_kind("legs", KeyKind::Int, KeyKind::Float),
        "a number with a fraction does not fit a whole number"
    );

    let (built, fetch, yard) = fetch_by(class(), Some(|b| b.param("wanted", "Bird".to_owned())));
    let mut net = built.unwrap();
    net.fire_and_wait(fetch).unwrap();
    assert_eq!(names(&net, yard), ["Hen"]);
    let (built, fetch, yard) = fetch_by(
        class(),
        Some(|b| b.param("wanted", Some("Bird".to_owned()))),
    );
    let mut net = built.unwrap();
    net.fire_and_wait(fetch).unwrap();
    assert_eq!(
        names(&net, yard),
        ["Hen"],
        "an Option of a key type holding Some"
    );
    let (built, fetch, yard) = fetch_by(stride(), Some(|b| b.param("wanted", None::<i64>)));
    let mut net = built.expect("a whole number fits a key with a fraction, holding None too");
    assert!(
        !net.transition_status(fetch).unwrap().enabled,
        "None has no order"
    );
    net.set_param("wanted", Some(1_i64)).unwrap();
    net.fire_and_wait(fetch).unwrap();
    assert_eq!(names(&net, yard), ["Hen"], "a stride of 1.0 is at most 1");
}

/// A barn of Cow, Hen and Pig, of which Hen alone has the key `nest`, with
/// the parameters `wanted`, a string, and `most`, a whole number, each
/// `None`, and `Fetch`, which takes from the barn with `filter` into the
/// yard; built.
fn nothing_wanted(filter: Filter) -> (Net, PlaceRef<Animal>, PlaceRef<Animal>, TransitionId) {
    let Farm { mut b, barn, yard } = farm(&[
        ("Cow", "Mammal", 4),
        ("Hen", "Bird", 2),
        ("Pig", "Mammal", 4),
    ]);
    b.key(barn, "nest", |a: &Animal| {
        (a.class == "Bird").then(|| "Coop".to_owned())
    });
    b.param("wanted", None::<String>);
    b.param("most", None::<i64>);
    let fetch = b
        .transition(
            "Fetch",
            (TakeArc::new(barn).filter(filter).named("barn"),),
            (yard.named("yard").passing_on("barn"),),
            |a: Lent<Animal>| (a.pass_on(),),
        )
        .id();
    let net = b.build().expect("a parameter holding None may be named");
    (net, barn, yard, fetch)
}

/// The names of what `filter` keeps of the barn now, asked every way a
/// query is (`query`, `query_ids`, `matches` token by token and a
/// snapshot's scan, which must agree, and `first_match`, the first of
/// them), which must be what `fetch`, an arc with the filter, takes when
/// fired until it is not enabled.
fn kept_and_taken(
    net: &mut Net,
    barn: PlaceRef<Animal>,
    yard: PlaceRef<Animal>,
    fetch: TransitionId,
    filter: &Filter,
) -> Vec<String> {
    let query = Query::from(filter.clone()).in_places([barn.id()]);
    let found: Vec<TokenId> = net.query(&query).unwrap().iter().map(|m| m.token).collect();
    let pairs: Vec<_> = found.iter().map(|&token| (barn.id(), token)).collect();
    assert_eq!(net.query_ids(&query).unwrap(), pairs, "{filter:?}");
    let matching: Vec<TokenId> = ids(net, barn)
        .into_iter()
        .filter(|&token| net.matches(&query, barn.id(), token).unwrap())
        .collect();
    assert_eq!(matching, found, "{filter:?}");
    let snapshot = net.snapshot().expect("every place clones");
    assert_eq!(
        snapshot.query(&query).unwrap(),
        net.query(&query).unwrap(),
        "{filter:?}"
    );
    assert_eq!(
        net.first_match(barn.id(), filter).unwrap(),
        found.first().copied(),
        "{filter:?}"
    );
    let kept: Vec<String> = found
        .iter()
        .map(|&token| net.token::<Animal>(barn.id(), token).unwrap().name.clone())
        .collect();
    let before = net.count(yard.id());
    while net.transition_status(fetch).unwrap().enabled {
        net.fire_and_wait(fetch).unwrap();
    }
    let taken = names(net, yard)[before..].to_vec();
    assert_eq!(
        taken, kept,
        "the arc takes what the query keeps: {filter:?}"
    );
    taken
}

/// A parameter of an `Option` of a key type may be named in a filter, and
/// the net builds while it holds `None`. While it does it is equal to
/// nothing and has no order, as a missing key is, on an arc and in a query
/// alike: `equal` takes nothing, a token that lacks the key included;
/// `not_equal` takes every token, those that have the key and those that
/// lack it; an order comparison takes nothing. Set to `Some`, it filters as
/// that value does.
#[test]
fn a_parameter_holding_none_is_equal_to_nothing_on_an_arc_and_in_a_query() {
    let wanted = || Parameter::named("wanted");
    let most = || Parameter::named("most");
    let all = ["Cow", "Hen", "Pig"].as_slice();
    let none: &[&str] = &[];
    // Each filter, with what it takes while the parameters hold `None`, and
    // while they hold "Bird" and 2.
    let cases: Vec<(Filter, &[&str], &[&str])> = vec![
        (Filter::equal("class", wanted()), none, &["Hen"]),
        (Filter::equal("nest", wanted()), none, none),
        (Filter::not_equal("class", wanted()), all, &["Cow", "Pig"]),
        (Filter::not_equal("nest", wanted()), all, all),
        (Filter::less_than("legs", most()), none, none),
        (Filter::at_most("legs", most()), none, &["Hen"]),
        (Filter::greater_than("legs", most()), none, &["Cow", "Pig"]),
        (Filter::at_least("legs", most()), none, all),
        // Answered from the key index's candidates, and not by it alone.
        (
            Filter::all_of([
                Filter::equal("class", wanted()),
                Filter::at_least("legs", 0),
            ]),
            none,
            &["Hen"],
        ),
        (
            Filter::all_of([
                Filter::not_equal("class", wanted()),
                Filter::equal("legs", 4),
            ]),
            &["Cow", "Pig"],
            &["Cow", "Pig"],
        ),
    ];
    for (filter, while_none, while_some) in cases {
        let (mut net, barn, yard, fetch) = nothing_wanted(filter.clone());
        assert_eq!(
            kept_and_taken(&mut net, barn, yard, fetch, &filter),
            while_none,
            "holding None: {filter:?}"
        );

        let (mut net, barn, yard, fetch) = nothing_wanted(filter.clone());
        net.set_param("wanted", Some("Bird".to_owned())).unwrap();
        net.set_param("most", Some(2_i64)).unwrap();
        assert_eq!(
            kept_and_taken(&mut net, barn, yard, fetch, &filter),
            while_some,
            "holding Some: {filter:?}"
        );
    }

    // Set to `Some` and back to `None`, without a token moving.
    let by_class = Filter::equal("class", wanted());
    let (mut net, barn, _, fetch) = nothing_wanted(by_class.clone());
    let query = Query::from(by_class);
    assert!(!net.transition_status(fetch).unwrap().enabled);
    net.set_param("wanted", Some("Bird".to_owned())).unwrap();
    assert!(net.transition_status(fetch).unwrap().enabled);
    assert_eq!(net.query_ids(&query).unwrap().len(), 1);
    net.set_param("wanted", None::<String>).unwrap();
    assert!(!net.transition_status(fetch).unwrap().enabled);
    assert!(net.query_ids(&query).unwrap().is_empty());
    let hen = id_of(&net, barn, "Hen");
    assert!(!net.matches(&query, barn.id(), hen).unwrap());
}

/// An inhibitor arc counts the tokens its filter accepts, so one whose
/// filter names a parameter holding `None` counts none for `equal`, and
/// every token for `not_equal`.
#[test]
fn an_inhibitor_arc_counts_by_a_parameter_holding_none() {
    let ring = |filter: Filter| {
        let Farm { mut b, barn, .. } = farm(&[("Cow", "Mammal", 4), ("Hen", "Bird", 2)]);
        let bell = b.place::<u32>("RunSignal");
        b.seed(bell, [1]);
        b.param("wanted", None::<String>);
        let ring = b
            .transition(
                "Ring",
                (TakeArc::new(bell).named("bell"),),
                (),
                |_: Lent<u32>| {},
            )
            .inhibitor(InhibitorArc::new(barn).filter(filter).named("quiet"))
            .id();
        let mut net = b.build().unwrap();
        let enabled = net.transition_status(ring).unwrap().enabled;
        net.set_param("wanted", Some("Fish".to_owned())).unwrap();
        (enabled, net.transition_status(ring).unwrap().enabled)
    };
    assert_eq!(
        ring(Filter::equal("class", Parameter::named("wanted"))),
        (true, true),
        "no token is equal to None, nor a fish"
    );
    assert_eq!(
        ring(Filter::not_equal("class", Parameter::named("wanted"))),
        (false, false),
        "every token is not equal to None, nor a fish"
    );
}

/// A parameter is compared with a key only when its type is a key type, with
/// the `serde` feature as without: one of a type of the
/// designer's own is refused at build, on an arc, and in a query when it is
/// asked, whatever its JSON form is.
#[cfg(feature = "serde")]
#[test]
fn a_parameter_of_another_type_is_refused_in_a_filter_whatever_its_json_form() {
    #[derive(Clone, serde::Serialize, serde::Deserialize)]
    struct Legs(u32);
    #[derive(Clone, serde::Serialize, serde::Deserialize)]
    struct Class(String);

    let fetch = |filter: Filter, param: fn(&mut NetBuilder)| {
        let Farm { mut b, barn, yard } = farm(&[("Hen", "Bird", 2)]);
        param(&mut b);
        let fetch = b
            .transition(
                "Fetch",
                (TakeArc::new(barn).filter(filter).named("barn"),),
                (yard.named("yard").passing_on("barn"),),
                |a: Lent<Animal>| (a.pass_on(),),
            )
            .id();
        (b.build(), fetch, yard)
    };
    let two_legs = || Filter::equal("legs", Parameter::named("wanted"));
    let refusal = |built: Result<Net, BuildError>| match built {
        Err(BuildError::FilterRefused { refusal, .. }) => *refusal,
        other => panic!("a refused filter, not {other:?}"),
    };
    let of_another_type = |type_name: &'static str| FilterRefusal::ParameterOfAnotherType {
        name: "wanted".to_owned(),
        type_name,
    };

    let (built, ..) = fetch(two_legs(), |b| b.param("wanted", Legs(2)));
    assert_eq!(
        refusal(built),
        of_another_type(std::any::type_name::<Legs>()),
        "its JSON form is 2"
    );
    let (built, ..) = fetch(Filter::equal("class", Parameter::named("wanted")), |b| {
        b.param("wanted", Class("Bird".to_owned()))
    });
    assert_eq!(
        refusal(built),
        of_another_type(std::any::type_name::<Class>()),
        "its JSON form is \"Bird\""
    );
    let (built, fetch_legs, yard) = fetch(two_legs(), |b| b.param("wanted", 2_i64));
    let mut net = built.unwrap();
    net.fire_and_wait(fetch_legs).unwrap();
    assert_eq!(names(&net, yard), ["Hen"], "a key type");

    let Farm { mut b, .. } = farm(&[("Hen", "Bird", 2)]);
    b.param("wanted", Legs(2));
    let net = b.build().unwrap();
    match net.query(&Query::from(two_legs())) {
        Err(NetError::FilterRefused(refused)) => {
            assert_eq!(*refused, of_another_type(std::any::type_name::<Legs>()));
        }
        other => panic!("a refused filter, not {other:?}"),
    }
}

// ----- build checks -------------------------------------------------------------

#[test]
fn a_filter_on_a_key_its_place_does_not_declare_is_refused() {
    let Farm { mut b, yard, barn } = farm(&[]);
    b.transition(
        "Pick",
        (TakeArc::new(yard).filter(birds()).named("yard"),),
        (barn.named("barn").passing_on("yard"),),
        |a: Lent<Animal>| (a.pass_on(),),
    );
    let error = b.build().expect_err("the yard declares no keys");
    assert_eq!(error, key_not_declared("Pick", "yard", "Yard", "class"));
    assert_eq!(
        error.to_string(),
        "arc \"yard\" of transition \"Pick\": place \"Yard\" declares no key \"class\""
    );

    let Farm { mut b, yard, .. } = farm(&[]);
    b.transition(
        "Look",
        (ReadArc::new(yard)
            .filter(Filter::present("name"))
            .named("yard"),),
        (),
        |_: &Animal| {},
    );
    assert_eq!(
        b.build().unwrap_err(),
        key_not_declared("Look", "yard", "Yard", "name")
    );
}

/// The refusal of a filter on the arc `arc` of `transition` that names a
/// key `place` does not declare.
fn key_not_declared(transition: &str, arc: &str, place: &str, key: &str) -> BuildError {
    BuildError::FilterRefused {
        transition: transition.to_owned(),
        arc: arc.to_owned(),
        refusal: Box::new(FilterRefusal::KeyNotDeclared {
            place: place.to_owned(),
            key: key.to_owned(),
        }),
        also: Box::default(),
    }
}

/// A keyed arc shares its place like any other: the take has the first
/// bird, and the read the first animal left beside it.
#[test]
fn a_keyed_arc_reads_its_place_like_any_other_arc() {
    let Farm { mut b, barn, yard } = farm(&[("Daisy", "Mammal", 4), ("Hen", "Bird", 2)]);
    let twice = b
        .transition(
            "Twice",
            (
                TakeArc::new(barn).filter(birds()).named("barn"),
                ReadArc::new(barn).named("barn_2"),
            ),
            (yard.named("yard").passing_on("barn"),),
            |a: Lent<Animal>, seen: &Animal| {
                assert_eq!(seen.name, "Daisy", "the animal the take left");
                (a.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire_and_wait(twice).unwrap();
    let names = |place: PlaceRef<Animal>| -> Vec<String> {
        net.tokens(place.id())
            .map(|(_, value)| value.downcast_ref::<Animal>().unwrap().name.clone())
            .collect()
    };
    assert_eq!(names(yard), ["Hen"]);
    assert_eq!(names(barn), ["Daisy"]);
}

/// A `TakeArc` with a filter on a place that cannot clone builds, as a
/// `ReadArc` with one does: a failed firing has its tokens back without
/// a clone, since the engine keeps them, and a read lends its token where
/// it lies.
#[test]
fn a_keyed_take_of_a_place_that_cannot_clone_builds() {
    let mut b = NetBuilder::new();
    let pen = b.place_no_clone::<Animal>("Pen");
    let yard = b.place_no_clone::<Animal>("Yard");
    declare_keys(&mut b, pen);
    b.transition(
        "Pick",
        (TakeArc::new(pen).filter(birds()).named("pen"),),
        (yard.named("yard").passing_on("pen"),),
        |a: Lent<Animal>| (a.pass_on(),),
    );
    b.build()
        .expect("the engine keeps a taken token, so a place needs no clones of it");

    let mut b = NetBuilder::new();
    let pen = b.place_no_clone::<Animal>("Pen");
    declare_keys(&mut b, pen);
    let legs = b.place::<i64>("Legs");
    b.transition(
        "Count",
        (ReadArc::new(pen).filter(birds()).named("pen"),),
        (legs.named("legs"),),
        |a: &Animal| (a.legs,),
    );
    b.build().expect("nothing taken, nothing to clone");
}

/// The cycle walk counts a `TakeArc` with a filter as consuming and leaves a
/// `ReadArc` with a filter out, as it does `TakeArc` and `ReadArc`; and so
/// does the source check.
#[test]
fn the_opt_in_checks_see_a_keyed_take_as_consuming() {
    let Farm { mut b, barn, .. } = farm(&[]);
    b.assert_acyclic();
    b.transition(
        "Shuffle",
        (TakeArc::new(barn).filter(birds()).named("barn"),),
        (barn.named("barn").passing_on("barn"),),
        |a: Lent<Animal>| (a.pass_on(),),
    );
    let error = b.build().expect_err("a bird goes round");
    assert_eq!(
        error.to_string(),
        "the net's token flow has a cycle: Shuffle -> Barn -> Shuffle"
    );

    let Farm { mut b, barn, yard } = farm(&[]);
    b.assert_acyclic().assert_no_source_transitions();
    b.transition(
        "Pick",
        (TakeArc::new(barn).filter(birds()).named("barn"),),
        (yard.named("yard").passing_on("barn"),),
        |a: Lent<Animal>| (a.pass_on(),),
    );
    b.build().expect("acyclic, and Pick consumes");

    let Farm { mut b, barn, .. } = farm(&[]);
    b.assert_acyclic();
    b.transition(
        "Groom",
        (ReadArc::new(barn).filter(birds()).named("barn"),),
        (barn.named("barn"),),
        |a: &Animal| (a.clone(),),
    );
    b.build()
        .expect("a read arc moves no token, so this is no cycle");

    let Farm { mut b, barn, yard } = farm(&[]);
    b.assert_no_source_transitions();
    b.transition(
        "Groom",
        (ReadArc::new(barn).filter(birds()).named("barn"),),
        (yard.named("yard"),),
        |a: &Animal| (a.clone(),),
    );
    assert!(matches!(
        b.build(),
        Err(BuildError::SourceTransition { transition, .. }) if transition == "Groom"
    ));
}

// ----- the read API -------------------------------------------------------------

/// `TransitionInfo::filters`, `ArcInfo::Input::filter` and the topology
/// carry a keyed arc's filter as declared, and nothing for the others.
#[test]
fn the_read_api_carries_the_filter() {
    let Farm { mut b, barn, yard } = farm(&[]);
    let feed = b.place::<i64>("Feed");
    let pick = b
        .transition(
            "Pick",
            (
                TakeArc::new(barn).filter(birds()).named("barn"),
                TakeArc::new(feed).named("feed"),
            ),
            (yard.named("yard").passing_on("barn"),),
            |a: Lent<Animal>, _: Lent<i64>| (a.pass_on(),),
        )
        .id();
    let look = b
        .transition(
            "Look",
            (ReadArc::new(barn).filter(mammals()).named("barn"),),
            (),
            |_: &Animal| {},
        )
        .id();
    let net = b.build().unwrap();

    let infos: Vec<_> = net.transitions().collect();
    assert_eq!(infos[0].1.inputs, [(barn.id(), TAKE), (feed.id(), TAKE)]);
    assert_eq!(infos[0].1.filters, [Some(birds()), None]);
    assert_eq!(infos[1].1.inputs, [(barn.id(), READ)]);
    assert_eq!(infos[1].1.filters, [Some(mammals())]);

    let expected = vec![
        ArcInfo::Input {
            name: "barn".to_owned(),
            place: barn.id(),
            transition: pick,
            kind: TAKE,
            filter: Some(birds()),
            reaches: Vec::new(),
            cancels_reserved: false,
        },
        ArcInfo::Input {
            name: "feed".to_owned(),
            place: feed.id(),
            transition: pick,
            kind: TAKE,
            filter: None,
            reaches: Vec::new(),
            cancels_reserved: false,
        },
        ArcInfo::Output {
            name: "yard".to_owned(),
            transition: pick,
            place: yard.id(),
            count: OutputCount::AsManyAs("barn".to_owned()),
            passes_on: Some("barn".to_owned()),
        },
        ArcInfo::Input {
            name: "barn".to_owned(),
            place: barn.id(),
            transition: look,
            kind: READ,
            filter: Some(mammals()),
            reaches: Vec::new(),
            cancels_reserved: false,
        },
    ];
    assert_eq!(net.arcs().collect::<Vec<_>>(), expected);
    assert_eq!(net.snapshot().unwrap().arcs().collect::<Vec<_>>(), expected);
    let topology = net.topology();
    assert_eq!(topology.arcs, expected);
    assert_eq!(topology.transitions[0].filters, [Some(birds()), None]);
    assert_eq!(topology.transitions[1].filters, [Some(mammals())]);
    assert_eq!(net.snapshot().unwrap().topology(), topology);

    assert!(TAKE.consumes() && !READ.consumes());
}

#[cfg(feature = "serde")]
mod json {
    use super::*;
    use petritype::KeyValue;
    use petritype::serde_json::{self, json};

    /// An arc's kind serialises as the fields of a definition's arc, what
    /// it does and how many; its filter is beside it, on the arc.
    #[test]
    fn an_arc_kind_serialises_as_what_it_does_and_how_many() {
        assert_eq!(
            [TAKE, READ].map(|kind| serde_json::to_value(kind).unwrap()),
            [json!({"does": "take"}), json!({"does": "read"})]
        );
    }

    /// A keyed arc's filter is on its arc, in the protocol's shape with
    /// the core's place ids; no other arc has the field, and a transition
    /// without a keyed arc writes no `filters`.
    #[test]
    fn arcs_and_the_topology_serialise_the_filter() {
        let Farm { mut b, barn, yard } = farm(&[]);
        b.transition(
            "Pick",
            (TakeArc::new(barn).filter(birds()).named("barn"),),
            (yard.named("yard").passing_on("barn"),),
            |a: Lent<Animal>| (a.pass_on(),),
        );
        b.param("wanted", "Bird".to_owned());
        b.transition(
            "Look",
            (ReadArc::new(barn)
                .filter(Filter::equal("class", Parameter::named("wanted")))
                .named("barn"),),
            (),
            |_: &Animal| {},
        );
        b.transition(
            "Move",
            (TakeArc::new(yard).named("yard"),),
            (barn.named("barn").passing_on("yard"),),
            |a: Lent<Animal>| (a.pass_on(),),
        );
        let net = b.build().unwrap();

        let topology = serde_json::to_value(net.topology()).unwrap();
        assert_eq!(
            topology["arcs"],
            json!([
                {"arc": "input", "name": "barn", "place": 0, "transition": 0,
                 "does": "take",
                 "filter": {"function": "equal", "key": "class", "value": "Bird"}},
                {"arc": "output", "name": "yard", "transition": 0, "place": 1,
                 "count": {"as_many_as": "barn"}, "passes_on": "barn"},
                {"arc": "input", "name": "barn", "place": 0, "transition": 1,
                 "does": "read",
                 "filter": {"function": "equal", "key": "class", "parameter": "wanted"}},
                {"arc": "input", "name": "yard", "place": 1, "transition": 2,
                 "does": "take"},
                {"arc": "output", "name": "barn", "transition": 2, "place": 0,
                 "count": {"as_many_as": "yard"}, "passes_on": "yard"},
            ])
        );
        assert_eq!(
            topology["transitions"][0]["filters"],
            json!([{"function": "equal", "key": "class", "value": "Bird"}])
        );
        assert!(
            topology["transitions"][2].get("filters").is_none(),
            "no keyed input, no field: {}",
            topology["transitions"][2]
        );
    }

    /// A filter serialises in its protocol shape, one object with
    /// `"function"` first: a standard filter by its parts, a designer's by
    /// its name alone.
    #[test]
    fn a_filter_serialises_in_its_protocol_shape() {
        let filter = Filter::all_of([
            Filter::equal("class", "Bird"),
            Filter::one_of("legs", [KeyValue::Int(2), KeyValue::Bool(true)]),
            Filter::equal("name", Parameter::named("wanted")),
            Filter::at_least("legs", 2),
            Filter::absent("tag"),
            Filter::present("name"),
            Filter::function("short_name", |a: &Animal| a.name.len() <= 3),
        ]);
        let value = serde_json::to_value(&filter).unwrap();
        assert_eq!(
            value,
            json!({"function": "all_of", "filters": [
                {"function": "equal", "key": "class", "value": "Bird"},
                {"function": "one_of", "key": "legs", "values": [2, true]},
                {"function": "equal", "key": "name", "parameter": "wanted"},
                {"function": "at_least", "key": "legs", "value": 2},
                {"function": "absent", "key": "tag"},
                {"function": "present", "key": "name"},
                {"function": "short_name"},
            ]})
        );
        assert_eq!(
            serde_json::to_string(&Filter::equal("class", "Bird")).unwrap(),
            r#"{"function":"equal","key":"class","value":"Bird"}"#,
            "the function first"
        );
    }
}

// ----- drivers and nesting ------------------------------------------------------

/// Under the concurrent driver two keyed arcs wanting the same bird do not
/// both get it: the first launch takes it, and the second finds nothing.
#[test]
fn two_keyed_arcs_racing_for_one_bird_under_the_concurrent_driver() {
    let Farm { mut b, barn, yard } = farm(&[("Cow", "Mammal", 4), ("Hen", "Bird", 2)]);
    let coop = b.place::<Animal>("Coop");
    b.transition(
        "To yard",
        (TakeArc::new(barn).filter(birds()).named("barn"),),
        (yard.named("yard").passing_on("barn"),),
        |a: Lent<Animal>| (a.pass_on(),),
    );
    b.transition(
        "To coop",
        (TakeArc::new(barn).filter(birds()).named("barn"),),
        (coop.named("coop").passing_on("barn"),),
        |a: Lent<Animal>| (a.pass_on(),),
    );
    let mut net = b.build().unwrap();
    let cow = ids(&net, barn)[0];

    let summary = drivers::run(&mut net, Mode::Concurrent, Limits::default()).unwrap();
    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 1);
    assert_eq!(net.count(yard.id()) + net.count(coop.id()), 1);
    assert_eq!(ids(&net, barn), [cow], "the cow never moved");
    index_agrees(&net);
}

/// The sequential driver drains every match and nothing else.
#[test]
fn a_run_takes_every_match_and_leaves_the_rest_with_their_ids() {
    let Farm { mut b, barn, yard } = farm(&[
        ("Hen", "Bird", 2),
        ("Cow", "Mammal", 4),
        ("Owl", "Bird", 2),
        ("Pig", "Mammal", 4),
        ("Emu", "Bird", 2),
    ]);
    b.transition(
        "Pick",
        (TakeArc::new(barn).filter(birds()).named("barn"),),
        (yard.named("yard").passing_on("barn"),),
        |a: Lent<Animal>| (a.pass_on(),),
    );
    let mut net = b.build().unwrap();
    net.record_events(true);
    let before = ids(&net, barn);
    let mammal_ids = vec![before[1], before[3]];
    net.drain_events().for_each(drop);

    let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    assert_eq!(summary.counts.landed, 3);
    assert_eq!(ids(&net, barn), mammal_ids);
    assert_eq!(names(&net, yard), ["Hen", "Owl", "Emu"]);
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        events.iter().all(|event| match event {
            Event::Launched {
                tokens: Some(tokens),
                ..
            } => tokens.len() == 1,
            Event::Landed { .. } => true,
            _ => false,
        }),
        "three firings of one token each, nothing else: {events:?}"
    );
    index_agrees(&net);
}

/// A keyed arc works on a nested place, whose keys may read the token's
/// inner net: the one with work left is taken, and its inner net goes with
/// it, while the other stays where it is.
#[test]
fn a_keyed_arc_on_a_nested_place() {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    inner.port(todo);
    let busy = {
        let mut net = inner.build().unwrap();
        net.put(todo, 1);
        net
    };
    let idle = {
        let mut inner = NetBuilder::new();
        let todo = inner.place::<u32>("Todo");
        inner.port(todo);
        inner.build().unwrap()
    };
    let busy_id = busy.id();

    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    let taken = b.place_nested::<Net>("Taken");
    b.key(desks, "busy", move |net: &Net| net.count(todo.id()) > 0);
    b.seed(desks, [idle, busy]);
    let take: TransitionId = b
        .transition(
            "Take a busy desk",
            (TakeArc::new(desks)
                .filter(Filter::equal("busy", true))
                .named("desks"),),
            (taken.named("taken").passing_on("desks"),),
            |net: Lent<Net>| (net.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    let [idle_token, _] = net.tokens(desks.id()).map(|(id, _)| id).collect::<Vec<_>>()[..] else {
        panic!("two desks")
    };

    net.fire_and_wait(take).unwrap();
    let (moved, _) = net.tokens(taken.id()).next().unwrap();
    let inner = net.nested(taken.id(), moved).unwrap();
    assert_eq!(inner[0].1.id(), busy_id, "the busy desk's own net went");
    assert_eq!(
        net.tokens(desks.id()).map(|(id, _)| id).collect::<Vec<_>>(),
        [idle_token]
    );
    assert!(!net.transition_status(take).unwrap().enabled);
}
