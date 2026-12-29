//! Guards handed the input arcs and parameters they name, the search for a
//! binding they accept, and `same_key`, which pairs two arcs through the
//! key index.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use petritype::{
    BuildError, Filter, FunctionUse, Guard, GuardInfo, GuardRefusal, InhibitorArc, Inputs, KeyKind,
    Lent, Net, NetBuilder, Param, PlaceRef, ReadArc, ResetArc, SurveyArc, TakeArc,
};

use crate::support;
use support::Waiting;

/// The values a place holds, in queue order.
fn values<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<T>(place.id(), id).unwrap().clone())
        .collect()
}

/// What a guard of a net that fails to build is refused for.
fn refused(result: Result<Net, BuildError>) -> GuardRefusal {
    match result {
        Err(BuildError::GuardRefused { refusal, .. }) => *refusal,
        other => panic!("expected a refused guard, got {other:?}"),
    }
}

// ----- what a guard is handed ----------------------------------------------------

/// A guard is handed what it names, by reference, in the order it names
/// them: a take and a read as `&T`, and a parameter the transition function
/// does not take as `&T`. The search asks it of each binding in turn, arcs
/// in declaration order, tokens oldest first.
#[test]
fn a_guard_is_handed_what_it_names_and_a_parameter_the_transition_function_does_not_take() {
    let mut b = NetBuilder::new();
    let dock = b.place::<f64>("Dock");
    let vans = b.place::<f64>("Vans");
    let loaded = b.place::<(f64, f64)>("Loaded");
    b.param("margin", 1.0_f64);
    b.seed(dock, [9.5, 6.5, 4.0]);
    b.seed(vans, [5.0, 8.0]);
    b.transition(
        "Load",
        (
            TakeArc::new(dock).named("parcel"),
            ReadArc::new(vans).named("van"),
        ),
        (loaded.named("loaded"),),
        |parcel: Lent<f64>, van: &f64| ((*parcel, *van),),
    )
    .guard(Guard::function(
        "fits",
        ("margin", "van", "parcel"),
        |margin: &f64, van: &f64, parcel: &f64| parcel + margin <= *van,
    ));
    let mut net = b.build().unwrap();
    net.step_one().unwrap().expect("6.5 fits the second van");
    assert_eq!(values(&net, loaded), [(6.5, 8.0)]);
    net.step_one().unwrap().expect("4.0 fits the first van");
    assert_eq!(values(&net, loaded), [(6.5, 8.0), (4.0, 5.0)]);
    assert_eq!(net.step_one().unwrap(), None, "9.5 fits no van");
    assert_eq!(values(&net, dock), [9.5]);

    // A parameter set later is read as it is now.
    net.set_param("margin", -2.0_f64).unwrap();
    net.step_one().unwrap().expect("9.5 fits now");
}

/// An arc with a weight hands a guard its tokens as a slice, and its
/// candidates are its sets of that many in lexicographic order of arrival.
#[test]
fn a_weight_hands_a_slice_and_tries_its_sets_in_order_of_arrival() {
    let mut b = NetBuilder::new();
    let coins = b.place::<u32>("Coins");
    let paid = b.place::<Vec<u32>>("Paid");
    b.seed(coins, [1, 2, 3, 4]);
    b.transition(
        "Pay five",
        (TakeArc::new(coins).list_of(2).named("coins"),),
        (paid.named("paid"),),
        |coins: Vec<Lent<u32>>| (coins.iter().map(|coin| **coin).collect::<Vec<u32>>(),),
    )
    .guard(Guard::function("five", ("coins",), |coins: &[&u32]| {
        coins.iter().copied().sum::<u32>() == 5
    }));
    let mut net = b.build().unwrap();
    net.step_one()
        .unwrap()
        .expect("1 and 4 come before 2 and 3");
    assert_eq!(values(&net, paid), [vec![1, 4]]);
    assert_eq!(values(&net, coins), [2, 3]);
    net.step_one().unwrap().expect("then 2 and 3");
    assert_eq!(net.step_one().unwrap(), None);
}

/// A reset arc and a survey arc hand a guard every token as a slice, and a
/// read beside them its token by reference. A take beside them counts the
/// sweeps.
#[test]
fn every_other_arc_hands_a_guard_what_its_transition_function_reads() {
    let mut b = NetBuilder::new();
    let bin = b.place::<u32>("Bin");
    let shelf = b.place::<u32>("Shelf");
    let counter = b.place::<u32>("Counter");
    let label = b.place::<String>("Label");
    let done = b.place::<u32>("Done");
    b.seed(bin, [1, 2]);
    b.seed(shelf, [10, 20]);
    b.seed(counter, [0]);
    b.seed(label, ["tall".to_owned()]);
    b.transition(
        "Sweep",
        (
            ResetArc::new(bin).named("bin"),
            SurveyArc::new(shelf).named("shelf"),
            TakeArc::new(counter).named("counter"),
            ReadArc::new(label).named("label"),
        ),
        (done.named("done"), counter.named("counter")),
        |bin: Vec<Lent<u32>>, shelf: Vec<&u32>, counter: Lent<u32>, _label: &String| {
            (
                bin.iter().map(|n| **n).sum::<u32>() + shelf.into_iter().sum::<u32>(),
                *counter + 1,
            )
        },
    )
    .guard(Guard::function(
        "under_three_sweeps",
        ("bin", "shelf", "counter", "label"),
        |bin: &[&u32], shelf: &[&u32], counter: &u32, label: &String| {
            bin.len() == 2 && shelf.len() == 2 && *counter < 1 && label == "tall"
        },
    ));
    let mut net = b.build().unwrap();
    net.step_one().unwrap().expect("the first sweep");
    assert_eq!(values(&net, done), [33]);
    assert_eq!(values(&net, counter), [1]);
    assert_eq!(
        net.step_one().unwrap(),
        None,
        "the bin is empty and swept once"
    );
}

/// A guard may ask for parameters alone, also on a transition with no
/// inputs.
#[test]
fn a_guard_may_ask_for_a_parameter_alone() {
    let mut b = NetBuilder::new();
    let ticks = b.place::<u32>("Ticks");
    b.param("open", false);
    let tick = b
        .transition("Tick", (), (ticks.named("ticks"),), || (1,))
        .guard(Guard::function("open", ("open",), |open: &bool| *open))
        .id();
    let mut net = b.build().unwrap();
    assert!(!net.transition_status(tick).unwrap().enabled);
    net.set_param("open", true).unwrap();
    assert!(net.transition_status(tick).unwrap().enabled);
}

/// An arc inside a wiring of `#[derive(Inputs)]` is named by its field, as
/// any other arc, and a parameter field by the parameter's name.
#[test]
fn a_guard_names_the_arcs_of_a_wiring_by_their_fields() {
    #[derive(Inputs)]
    struct Pricing<'a> {
        order: Lent<'a, u32>,
        promos: Vec<&'a u32>,
        rate: u32,
    }

    fn worth_it(order: &u32, promos: &[&u32], rate: &u32) -> bool {
        order * rate > promos.iter().copied().sum::<u32>()
    }

    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let promos = b.place::<u32>("Promos");
    let priced = b.place::<u32>("Priced");
    b.param("rate", 2_u32);
    b.seed(orders, [1, 10]);
    b.seed(promos, [5, 6]);
    b.transition(
        "Price",
        (PricingArcs {
            order: TakeArc::new(orders),
            promos: SurveyArc::new(promos),
            rate: Param::named("rate"),
        },),
        (priced.named("priced"),),
        |p: Pricing<'_>| (*p.order * p.rate - p.promos.into_iter().sum::<u32>(),),
    )
    .guard(Guard::function(
        "worth_it",
        ("order", "promos", "rate"),
        worth_it,
    ));
    let mut net = b.build().unwrap();
    net.step_one().unwrap().expect("order 10 is worth it");
    assert_eq!(values(&net, priced), [9]);
    assert_eq!(net.step_one().unwrap(), None, "order 1 is not");
}

/// Arcs that share a place and a guard across them: the search goes back
/// until the guard accepts, and never hands one token twice.
#[test]
fn a_guard_across_arcs_on_one_place_is_searched() {
    let mut b = NetBuilder::new();
    let pool = b.place::<u32>("Pool");
    let pairs = b.place::<(u32, u32)>("Pairs");
    b.seed(pool, [3, 3, 4, 6]);
    b.transition(
        "Ten",
        (TakeArc::new(pool).named("a"), TakeArc::new(pool).named("b")),
        (pairs.named("pairs"),),
        |a: Lent<u32>, b: Lent<u32>| ((*a, *b),),
    )
    .guard(Guard::function("ten", ("a", "b"), |a: &u32, b: &u32| {
        a + b == 10
    }));
    let mut net = b.build().unwrap();
    net.step_one().unwrap().expect("4 and 6");
    assert_eq!(values(&net, pairs), [(4, 6)]);
    assert_eq!(net.step_one().unwrap(), None, "3 and 3 make six");
}

/// A guard that names one arc of several chooses that arc's token alone:
/// the other arcs take their first tokens, whatever the guard says of the
/// one it names, and two guards over arcs of their own each choose theirs.
#[test]
fn a_guard_chooses_only_among_the_tokens_of_the_arcs_it_names() {
    let mut b = NetBuilder::new();
    let left = b.place::<u32>("Left");
    let right = b.place::<u32>("Right");
    let middle = b.place::<u32>("Middle");
    let done = b.place::<(u32, u32, u32)>("Done");
    b.seed(left, [1, 2, 3]);
    b.seed(middle, [7, 8]);
    b.seed(right, [10, 20, 30]);
    b.transition(
        "Pick",
        (
            TakeArc::new(left).named("left"),
            TakeArc::new(middle).named("middle"),
            TakeArc::new(right).named("right"),
        ),
        (done.named("done"),),
        |left: Lent<u32>, middle: Lent<u32>, right: Lent<u32>| ((*left, *middle, *right),),
    )
    .guard(Guard::all_of([
        Guard::function("odd", ("left",), |n: &u32| n % 2 == 1),
        Guard::function("big", ("right",), |n: &u32| *n > 15),
    ]));
    let mut net = b.build().unwrap();
    net.step_one().unwrap().expect("1, 7 and 20");
    net.step_one().unwrap().expect("3, 8 and 30");
    assert_eq!(values(&net, done), [(1, 7, 20), (3, 8, 30)]);
    assert_eq!(net.step_one().unwrap(), None, "2 is even");
}

/// A guard that panics is the net's own code failing: the panic goes on to
/// whoever asked, and the net is as it was.
#[test]
fn a_guard_that_panics_goes_on_to_the_caller() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1]);
    b.transition(
        "Drop",
        (TakeArc::new(inbox).named("n"),),
        (),
        |_: Lent<u32>| (),
    )
    .guard(Guard::function("broken", ("n",), |_: &u32| -> bool {
        panic!("a broken guard")
    }));
    let net = b.build().unwrap();
    let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| net.enabled()));
    assert!(asked.is_err());
    assert_eq!(net.count(inbox.id()), 1);
}

/// The read API says what a transition's guard is, and what a designer's
/// guard asks for.
#[test]
fn the_read_api_shows_the_guard() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.key(inbox, "n", |n: &u32| i64::from(*n));
    let other = b.place::<u32>("Other");
    b.key(other, "n", |n: &u32| i64::from(*n));
    b.param("limit", 10_u32);
    b.transition(
        "Match",
        (
            TakeArc::new(inbox).named("a"),
            TakeArc::new(other).named("b"),
        ),
        (),
        |_: Lent<u32>, _: Lent<u32>| (),
    )
    .guard(Guard::all_of([
        Guard::same_key(("a", "n"), ("b", "n")),
        Guard::function("small", ("a", "limit"), |a: &u32, limit: &u32| a < limit),
    ]));
    b.transition(
        "Plain",
        (TakeArc::new(inbox).named("a"),),
        (),
        |_: Lent<u32>| (),
    );
    let net = b.build().unwrap();
    let guards: Vec<Option<&GuardInfo>> = net.transitions().map(|(_, info)| info.guard).collect();
    let Some(GuardInfo::AllOf { guards: parts }) = guards[0] else {
        panic!("an all_of: {guards:?}");
    };
    assert_eq!(parts[0].name(), "same_key");
    let GuardInfo::Function(small) = &parts[1] else {
        panic!("a designer's guard: {parts:?}");
    };
    assert_eq!(small.name(), "small");
    assert_eq!(small.asks(), ["a", "limit"]);
    assert_eq!(guards[1], None);
}

// ----- what a build checks of a designer's guard -----------------------------------

/// `Load` takes a parcel, reads two vans, and has an inhibitor arc `held`;
/// the net has the parameter `margin`. `guard` is its guard.
fn load(guard: Guard) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let dock = b.place::<f64>("Dock");
    let vans = b.place::<u32>("Vans");
    let hold = b.place::<()>("Hold");
    b.param("margin", 1.0_f64);
    b.transition(
        "Load",
        (
            TakeArc::new(dock).named("parcel"),
            ReadArc::new(vans).list_of(2).named("vans"),
        ),
        (),
        |_: Lent<f64>, _: Vec<&u32>| (),
    )
    .inhibitor(InhibitorArc::new(hold).named("held"))
    .guard(guard);
    b.build()
}

/// Each name a designer's guard asks for is an input arc of its transition
/// that hands something, or a parameter of the net, asked for once.
#[test]
fn a_guard_that_names_what_is_not_there_is_refused() {
    assert_eq!(
        refused(load(Guard::function(
            "fits",
            ("parcel", "van"),
            |_: &f64, _: &u32| true
        ))),
        GuardRefusal::NoSuchInput {
            guard: "fits".into(),
            name: "van".into()
        }
    );
    assert_eq!(
        refused(load(Guard::function("fits", ("held",), |_: &()| true))),
        GuardRefusal::AsksForInhibitor {
            guard: "fits".into(),
            arc: "held".into()
        }
    );
    assert_eq!(
        refused(load(Guard::function(
            "fits",
            ("parcel", "margin", "parcel"),
            |_: &f64, _: &f64, _: &f64| true,
        ))),
        GuardRefusal::AskedTwice {
            guard: "fits".into(),
            name: "parcel".into()
        }
    );
    load(Guard::function(
        "fits",
        ("vans", "margin", "parcel"),
        |_: &[&u32], _: &f64, _: &f64| true,
    ))
    .expect("each name once, in any order");
}

/// A designer's guard that names nothing could only give one answer, and
/// is refused, on a transition with inputs or without.
#[test]
fn a_guard_that_names_nothing_is_refused() {
    assert_eq!(
        refused(load(Guard::function("always", (), || true))),
        GuardRefusal::HandedNothing {
            name: "always".into()
        }
    );
    let mut b = NetBuilder::new();
    let ticks = b.place::<u32>("Ticks");
    b.transition("Tick", (), (ticks.named("ticks"),), || (1,))
        .guard(Guard::function("never", (), || false));
    assert_eq!(
        refused(b.build()),
        GuardRefusal::HandedNothing {
            name: "never".into()
        }
    );
}

/// Each argument is what its input hands a guard: `&T` of the place's or
/// the parameter's type for one token or a parameter, `&[&T]` for a list.
/// The refusal says which input, what it hands, and what was asked.
#[test]
fn a_guard_of_the_wrong_types_is_refused() {
    let mismatch = |input: &str, hands: &str, asked: &str| GuardRefusal::TypeMismatch {
        guard: "fits".into(),
        input: input.into(),
        hands: hands.into(),
        asked: asked.into(),
    };
    assert_eq!(
        refused(load(Guard::function("fits", ("parcel",), |_: &u32| true))),
        mismatch("parcel", "&f64", "&u32"),
        "another type of token"
    );
    assert_eq!(
        refused(load(Guard::function(
            "fits",
            ("parcel",),
            |_: &[&f64]| true
        ))),
        mismatch("parcel", "&f64", "&[&f64]"),
        "a list for one token"
    );
    assert_eq!(
        refused(load(Guard::function("fits", ("vans",), |_: &u32| true))),
        mismatch("vans", "&[&u32]", "&u32"),
        "one token for a list"
    );
    assert_eq!(
        refused(load(Guard::function("fits", ("margin",), |_: &f32| true))),
        mismatch("margin", "&f64", "&f32"),
        "another type of parameter"
    );
}

/// A name that is an input arc and a parameter at once is refused before
/// the guard is looked at, as an input arc named as a parameter always is.
#[test]
fn an_arc_named_as_a_parameter_is_refused_before_its_guard() {
    let mut b = NetBuilder::new();
    let dock = b.place::<f64>("Dock");
    b.param("margin", 1.0_f64);
    b.transition(
        "Load",
        (TakeArc::new(dock).named("margin"),),
        (),
        |_: Lent<f64>| (),
    )
    .guard(Guard::function("fits", ("margin",), |_: &f64| true));
    assert!(matches!(
        b.build(),
        Err(BuildError::InputNamedAsParam { transition, name, .. })
            if transition == "Load" && name == "margin"
    ));
}

// ----- same_key -------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Order {
    id: u32,
    unit: Option<&'static str>,
}

/// Orders name the unit they are for; units by name. `declare` adds the
/// transition.
fn depot(
    orders: &[Order],
    units: &[&'static str],
    declare: impl FnOnce(&mut NetBuilder, PlaceRef<Order>, PlaceRef<&'static str>),
) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let o = b.place::<Order>("Orders");
    let u = b.place::<&'static str>("Units");
    b.key(o, "unit", |order: &Order| order.unit);
    b.key(o, "id", |order: &Order| i64::from(order.id));
    b.key(u, "name", |unit: &&'static str| *unit);
    b.seed(o, orders.iter().cloned());
    b.seed(u, units.iter().copied());
    declare(&mut b, o, u);
    b.build()
}

fn order(id: u32, unit: Option<&'static str>) -> Order {
    Order { id, unit }
}

/// `same_key` pairs the two arcs: the later arc is looked up by the value
/// of the earlier arc's token, the earliest pair in declaration order
/// first. A missing key never pairs, not even with another that is missing.
#[test]
fn same_key_pairs_the_later_arc_by_the_earlier_arc_s_value() {
    let done = std::cell::RefCell::new(None);
    let mut net = depot(
        &[
            order(1, None),
            order(2, Some("Cleo")),
            order(3, Some("Ben")),
        ],
        &["Ada", "Ben", "Cleo"],
        |b, o, u| {
            let out = b.place::<(u32, &'static str)>("Done");
            *done.borrow_mut() = Some(out);
            b.transition(
                "Assign",
                (
                    TakeArc::new(o).named("order"),
                    TakeArc::new(u).named("unit"),
                ),
                (out.named("done"),),
                |order: Lent<Order>, unit: Lent<&'static str>| ((order.id, *unit),),
            )
            .guard(Guard::same_key(("order", "unit"), ("unit", "name")));
        },
    )
    .unwrap();
    let done = done.into_inner().unwrap();
    while net.step_one().unwrap().is_some() {}
    assert_eq!(values(&net, done), [(2, "Cleo"), (3, "Ben")]);
    assert_eq!(net.count(done.id()), 2, "order 1 names no unit");

    // Declared the other way round, the unit is the earlier arc: the
    // oldest unit with an order comes first.
    let done = std::cell::RefCell::new(None);
    let mut net = depot(
        &[order(2, Some("Cleo")), order(3, Some("Ben"))],
        &["Ada", "Ben", "Cleo"],
        |b, o, u| {
            let out = b.place::<(u32, &'static str)>("Done");
            *done.borrow_mut() = Some(out);
            b.transition(
                "Assign",
                (
                    TakeArc::new(u).named("unit"),
                    TakeArc::new(o).named("order"),
                ),
                (out.named("done"),),
                |unit: Lent<&'static str>, order: Lent<Order>| ((order.id, *unit),),
            )
            .guard(Guard::same_key(("order", "unit"), ("unit", "name")));
        },
    )
    .unwrap();
    let done = done.into_inner().unwrap();
    net.step_one().unwrap().unwrap();
    assert_eq!(values(&net, done), [(3, "Ben")], "Ben is older than Cleo");
}

/// A designer's guard beside a `same_key` is asked only of the pairs the
/// index gives, and the search goes on past a pair it refuses.
#[test]
fn a_designer_s_guard_inside_all_of_is_asked_only_of_the_pairs() {
    let asked = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&asked);
    let mut net = depot(
        &[
            order(1, Some("Ben")),
            order(2, Some("Ben")),
            order(3, Some("Ada")),
        ],
        &["Ada", "Ben", "Cleo"],
        move |b, o, u| {
            b.transition(
                "Assign",
                (
                    TakeArc::new(o).named("order"),
                    ReadArc::new(u).named("unit"),
                ),
                (),
                |_: Lent<Order>, _: &&'static str| (),
            )
            .guard(Guard::all_of([
                Guard::same_key(("order", "unit"), ("unit", "name")),
                Guard::function(
                    "even",
                    ("order", "unit"),
                    move |order: &Order, unit: &&'static str| {
                        seen.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(order.unit, Some(*unit), "only pairs are asked");
                        order.id.is_multiple_of(2)
                    },
                ),
            ]));
        },
    )
    .unwrap();
    net.step_one().unwrap().expect("order 2 and Ben");
    assert!(asked.load(Ordering::SeqCst) >= 2);
    assert_eq!(net.count(net.place_named("Orders").unwrap()), 2);
}

/// Keys of two kinds, a key with a fraction, and every other `same_key`
/// that cannot pair through the index are refused when the net is built.
#[test]
fn what_same_key_cannot_pair_is_refused() {
    fn refusal(guard: Guard) -> GuardRefusal {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        let q = b.place::<u32>("Q");
        b.key(p, "n", |n: &u32| i64::from(*n));
        b.key(p, "s", |n: &u32| n.to_string());
        b.key(p, "f", |n: &u32| f64::from(*n));
        b.key(q, "n", |n: &u32| i64::from(*n));
        b.transition(
            "T",
            (
                TakeArc::new(p).named("a"),
                TakeArc::new(q).named("b"),
                TakeArc::new(q).named("c"),
            ),
            (),
            |_: Lent<u32>, _: Lent<u32>, _: Lent<u32>| (),
        )
        .guard(guard);
        match b.build() {
            Err(BuildError::GuardRefused {
                transition,
                refusal,
                ..
            }) => {
                assert_eq!(transition, "T");
                *refusal
            }
            other => panic!("expected a refused guard, got {other:?}"),
        }
    }
    assert_eq!(refusal(Guard::all_of([])), GuardRefusal::EmptyAllOf);
    assert_eq!(
        refusal(Guard::same_key(("a", "n"), ("z", "n"))),
        GuardRefusal::NoSuchArc { arc: "z".into() }
    );
    assert_eq!(
        refusal(Guard::same_key(("a", "n"), ("a", "s"))),
        GuardRefusal::SameArcTwice { arc: "a".into() }
    );
    assert_eq!(
        refusal(Guard::same_key(("a", "x"), ("b", "n"))),
        GuardRefusal::KeyNotDeclared {
            arc: "a".into(),
            place: "P".into(),
            key: "x".into()
        }
    );
    assert_eq!(
        refusal(Guard::same_key(("a", "f"), ("b", "n"))),
        GuardRefusal::EqualityOnFraction {
            place: "P".into(),
            key: "f".into()
        }
    );
}

/// Keys of two kinds never pair, an arc that hands a list or an inhibitor
/// arc has no one token to pair, and an arc may not be paired on and
/// paired from.
#[test]
fn same_key_refuses_kinds_lists_inhibitors_and_chains() {
    fn built(declare: impl FnOnce(&mut NetBuilder, [PlaceRef<u32>; 3])) -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let places = ["P", "Q", "R"].map(|name| {
            let place = b.place::<u32>(name);
            b.key(place, "n", |n: &u32| i64::from(*n));
            b.key(place, "s", |n: &u32| n.to_string());
            place
        });
        declare(&mut b, places);
        b.build()
    }
    assert_eq!(
        refused(built(|b, [p, q, _]| {
            b.transition(
                "T",
                (TakeArc::new(p).named("a"), TakeArc::new(q).named("b")),
                (),
                |_: Lent<u32>, _: Lent<u32>| (),
            )
            .guard(Guard::same_key(("a", "n"), ("b", "s")));
        })),
        GuardRefusal::KindsDiffer {
            first: "n".into(),
            first_kind: KeyKind::Int,
            second: "s".into(),
            second_kind: KeyKind::Str
        }
    );
    assert_eq!(
        refused(built(|b, [p, q, _]| {
            b.transition(
                "T",
                (
                    TakeArc::new(p).named("a"),
                    TakeArc::new(q).list_of(2).named("b"),
                ),
                (),
                |_: Lent<u32>, _: Vec<Lent<u32>>| (),
            )
            .guard(Guard::same_key(("a", "n"), ("b", "n")));
        })),
        GuardRefusal::NotOneToken { arc: "b".into() }
    );
    assert_eq!(
        refused(built(|b, [p, q, _]| {
            b.transition("T", (TakeArc::new(p).named("a"),), (), |_: Lent<u32>| ())
                .inhibitor(InhibitorArc::new(q).named("none"))
                .guard(Guard::same_key(("a", "n"), ("none", "n")));
        })),
        GuardRefusal::Inhibitor { arc: "none".into() }
    );
    assert_eq!(
        refused(built(|b, [p, q, r]| {
            b.transition(
                "T",
                (
                    TakeArc::new(p).named("a"),
                    TakeArc::new(q).named("b"),
                    TakeArc::new(r).named("c"),
                ),
                (),
                |_: Lent<u32>, _: Lent<u32>, _: Lent<u32>| (),
            )
            .guard(Guard::all_of([
                Guard::same_key(("a", "n"), ("b", "n")),
                Guard::same_key(("b", "n"), ("c", "n")),
            ]));
        })),
        GuardRefusal::Chain { arc: "b".into() }
    );
    // Several arcs paired with one, and two keys pairing one couple, are
    // no chain.
    built(|b, [p, q, r]| {
        b.transition(
            "T",
            (
                TakeArc::new(p).named("a"),
                TakeArc::new(q).named("b"),
                TakeArc::new(r).named("c"),
            ),
            (),
            |_: Lent<u32>, _: Lent<u32>, _: Lent<u32>| (),
        )
        .guard(Guard::all_of([
            Guard::same_key(("a", "n"), ("b", "n")),
            Guard::same_key(("a", "s"), ("b", "s")),
            Guard::same_key(("c", "n"), ("a", "n")),
        ]));
    })
    .unwrap();
}

/// One name stands for one function in a net, guards and filters together.
#[test]
fn a_guard_and_a_filter_may_not_share_a_name() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.transition(
        "T",
        (TakeArc::new(p)
            .filter(Filter::function("small", |n: &u32| *n < 3))
            .named("n"),),
        (),
        |_: Lent<u32>| (),
    )
    .guard(Guard::function("small", ("n",), |n: &u32| *n < 5));
    assert!(matches!(
        b.build(),
        Err(BuildError::DuplicateFunctionName { name, .. }) if name == "small"
    ));

    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.transition("T", (TakeArc::new(p).named("n"),), (), |_: Lent<u32>| ())
        .guard(Guard::function("small", ("n",), |n: &u32| *n < 5));
    b.transition("U", (TakeArc::new(p).named("n"),), (), |_: Lent<u32>| ())
        .guard(Guard::function("small", ("n",), |n: &u32| *n < 6));
    assert!(
        matches!(b.build(), Err(BuildError::DuplicateFunctionName { .. })),
        "two closures are two functions"
    );

    // One closure expression, asked twice, is one function; asking for
    // other names, it is two guards.
    for (first, second) in [("n", "n"), ("n", "m")] {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        for (transition, name) in [("T", first), ("U", second)] {
            b.transition(
                transition,
                (TakeArc::new(p).named(name),),
                (),
                |_: Lent<u32>| (),
            )
            .guard(Guard::function("small", (name,), |n: &u32| *n < 5));
        }
        let built = b.build();
        if first == second {
            built.expect("one function under one name");
        } else {
            assert!(
                matches!(built, Err(BuildError::DuplicateFunctionName { .. })),
                "one function asking for two names is two guards"
            );
        }
    }
}

/// What the refusal of two functions under one name says: where each is
/// given, which arc and transition, and why they are two, by the kinds of
/// function where one is given as both.
#[test]
fn a_name_given_twice_is_refused_with_where_and_why() {
    #[allow(clippy::trivially_copy_pass_by_ref)] // a filter's and a guard's own form
    fn heavy(kilos: &u32) -> bool {
        *kilos > 20
    }
    let ending = "; a name names one function in a net, among its filters, guards, priorities, \
                  selector, timings, deadlines, waits between tries, placement functions and \
                  binding functions: name the two apart";
    let refused = |filter: Filter, guard: Guard| {
        let mut b = NetBuilder::new();
        let dock = b.place::<u32>("Dock");
        b.transition(
            "Load",
            (TakeArc::new(dock).filter(filter).named("parcel"),),
            (),
            |_: Lent<u32>| (),
        );
        b.transition(
            "Ship",
            (TakeArc::new(dock).named("parcel"),),
            (),
            |_: Lent<u32>| (),
        )
        .guard(guard);
        b.build().map(drop).expect_err("two functions")
    };
    let same = refused(
        Filter::function("heavy", heavy),
        Guard::function("heavy", ("parcel",), heavy),
    );
    assert_eq!(
        same.to_string(),
        format!(
            "the guard of transition \"Ship\" is named \"heavy\", as a function of input arc \
             \"parcel\" of transition \"Load\" is, but it is a guard where that is a filter, \
             and so another function{ending}"
        )
    );
    let BuildError::DuplicateFunctionName {
        name,
        given,
        first,
        why,
        ..
    } = same
    else {
        panic!("{same:?}");
    };
    assert_eq!(name, "heavy");
    assert_eq!(
        *given,
        FunctionUse::GuardOf {
            transition: "Ship".into()
        }
    );
    assert_eq!(
        *first,
        FunctionUse::FilterOf {
            transition: "Load".into(),
            arc: "parcel".into()
        }
    );
    assert_eq!(
        why,
        "it is a guard where that is a filter, and so another function"
    );
    let two = refused(
        Filter::function("heavy", |kilos: &u32| *kilos > 30),
        Guard::function("heavy", ("parcel",), heavy),
    );
    assert_eq!(
        two.to_string(),
        format!(
            "the guard of transition \"Ship\" is named \"heavy\", as a function of input arc \
             \"parcel\" of transition \"Load\" is, but is another function{ending}"
        )
    );

    // Within one transition the guard comes first, so the filter is the one
    // refused; and one guard that asks for other names is two.
    let mut b = NetBuilder::new();
    let dock = b.place::<u32>("Dock");
    b.transition(
        "Load",
        (TakeArc::new(dock)
            .filter(Filter::all_of([Filter::function("heavy", heavy)]))
            .named("parcel"),),
        (),
        |_: Lent<u32>| (),
    )
    .guard(Guard::function("heavy", ("parcel",), heavy));
    assert_eq!(
        b.build().map(drop).unwrap_err().to_string(),
        format!(
            "input arc \"parcel\" of transition \"Load\" has a filter named \"heavy\", as a \
             function of the guard of transition \"Load\" is, but it is a filter where that is a \
             guard, and so another function{ending}"
        )
    );
    let mut b = NetBuilder::new();
    let dock = b.place::<u32>("Dock");
    for (transition, arc) in [("Load", "parcel"), ("Ship", "crate")] {
        b.transition(
            transition,
            (TakeArc::new(dock).named(arc),),
            (),
            |_: Lent<u32>| (),
        )
        .guard(Guard::function("heavy", (arc,), heavy));
    }
    assert_eq!(
        b.build().map(drop).unwrap_err().to_string(),
        format!(
            "the guard of transition \"Ship\" is named \"heavy\", as a function of the guard of \
             transition \"Load\" is, but it asks for [\"crate\"] where that asks for \
             [\"parcel\"], and so is another function{ending}"
        )
    );
}

/// A designer's guard named by the empty string is refused: the wire and
/// a drawing know it by its name alone.
#[test]
fn a_guard_named_by_the_empty_string_is_refused() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.transition("T", (TakeArc::new(p).named("n"),), (), |_: Lent<u32>| ())
        .guard(Guard::function("", ("n",), |n: &u32| *n < 5));
    assert!(matches!(
        b.build(),
        Err(BuildError::EmptyName {
            what: petritype::Named::Function { transition }, .. }) if transition == "T"
    ));
}

/// With `serde`, a topology's transition writes its guard in the
/// protocol's shape, and only when it has one; a designer's guard by its
/// name alone, what it asks for not listed.
#[cfg(feature = "serde")]
#[test]
fn the_topology_writes_the_guard_in_the_protocol_s_shape() {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    b.key(a, "n", |n: &u32| i64::from(*n));
    b.key(c, "n", |n: &u32| i64::from(*n));
    b.transition(
        "Pair",
        (TakeArc::new(a).named("a"), TakeArc::new(c).named("c")),
        (),
        |_: Lent<u32>, _: Lent<u32>| (),
    )
    .guard(Guard::all_of([
        Guard::same_key(("a", "n"), ("c", "n")),
        Guard::function("fits", ("a", "c"), |_: &u32, _: &u32| true),
    ]));
    b.transition(
        "Plain",
        (TakeArc::new(a).named("a"),),
        (),
        |_: Lent<u32>| (),
    );
    let net = b.build().unwrap();
    let topology = serde_json::to_value(net.topology()).unwrap();
    assert_eq!(
        topology["transitions"][0]["guard"],
        serde_json::json!({"function": "all_of", "guards": [
            {"function": "same_key", "arcs": [{"arc": "a", "key": "n"}, {"arc": "c", "key": "n"}]},
            {"function": "fits"},
        ]})
    );
    assert!(topology["transitions"][1].get("guard").is_none());
}

/// What Python settled where the brief was silent, and Rust's types leave
/// meaningful: an arc paired on by two arcs, and a designer's function
/// under a standard name, are both refused.
#[test]
fn two_pairings_on_one_arc_and_a_standard_name_are_refused() {
    let keyed = |b: &mut NetBuilder, name: &str| {
        let place = b.place::<u32>(name);
        b.key(place, "n", |n: &u32| i64::from(*n));
        place
    };
    let mut b = NetBuilder::new();
    let (p, q, r) = (keyed(&mut b, "P"), keyed(&mut b, "Q"), keyed(&mut b, "R"));
    b.transition(
        "T",
        (
            TakeArc::new(p).named("a"),
            TakeArc::new(q).named("b"),
            TakeArc::new(r).named("c"),
        ),
        (),
        |_: Lent<u32>, _: Lent<u32>, _: Lent<u32>| (),
    )
    .guard(Guard::all_of([
        Guard::same_key(("a", "n"), ("c", "n")),
        Guard::same_key(("c", "n"), ("b", "n")),
    ]));
    assert_eq!(
        refused(b.build()),
        GuardRefusal::PairedOnTwice { arc: "c".into() }
    );

    // The same pair twice, and an all_of inside an all_of, are allowed.
    let mut b = NetBuilder::new();
    let (p, q) = (keyed(&mut b, "P"), keyed(&mut b, "Q"));
    b.transition(
        "T",
        (TakeArc::new(p).named("a"), TakeArc::new(q).named("b")),
        (),
        |_: Lent<u32>, _: Lent<u32>| (),
    )
    .guard(Guard::all_of([
        Guard::same_key(("a", "n"), ("b", "n")),
        Guard::all_of([Guard::same_key(("b", "n"), ("a", "n"))]),
    ]));
    b.build().expect("the same pair twice");

    for name in [
        "equal",
        "greater_than",
        "one_of",
        "all_of",
        "absent",
        "same_key",
    ] {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        b.transition("T", (TakeArc::new(p).named("n"),), (), |_: Lent<u32>| ())
            .guard(Guard::function(name, ("n",), |n: &u32| *n < 5));
        assert!(
            matches!(
                b.build(),
                Err(BuildError::StandardFunctionName { name: ref named, .. }) if named == name
            ),
            "{name}"
        );
    }
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.transition(
        "T",
        (TakeArc::new(p)
            .filter(Filter::function("present", |n: &u32| *n < 5))
            .named("n"),),
        (),
        |_: Lent<u32>| (),
    );
    assert!(matches!(
        b.build(),
        Err(BuildError::StandardFunctionName { .. })
    ));
}

// ----- the search against a plain search --------------------------------------------

/// A pseudo-random sequence, seeded, so that the cases repeat.
struct Seeded(u64);

impl Seeded {
    fn next(&mut self) -> u64 {
        // xorshift64
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `n`.
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// The key `k` of a token: absent for a multiple of five.
fn key_of(value: u32) -> Option<i64> {
    (!value.is_multiple_of(5)).then(|| i64::from(value % 3))
}

fn odd(value: &u32) -> bool {
    value % 2 == 1
}

fn low(value: &u32) -> bool {
    value % 10 < 3
}

/// An arc's filter, as the net is given it and as the plain search reads
/// it.
#[derive(Debug, Clone, Copy)]
enum Kept {
    All,
    Odd,
    Low,
    KeyIsOne,
    KeyIsNotNought,
}

impl Kept {
    fn filter(self) -> Option<Filter> {
        match self {
            Kept::All => None,
            Kept::Odd => Some(Filter::function("odd", odd)),
            Kept::Low => Some(Filter::function("low", low)),
            Kept::KeyIsOne => Some(Filter::equal("k", 1_i64)),
            Kept::KeyIsNotNought => Some(Filter::not_equal("k", 0_i64)),
        }
    }

    fn keeps(self, value: u32) -> bool {
        match self {
            Kept::All => true,
            Kept::Odd => odd(&value),
            Kept::Low => low(&value),
            Kept::KeyIsOne => key_of(value) == Some(1),
            Kept::KeyIsNotNought => key_of(value) != Some(0),
        }
    }

    fn any(random: &mut Seeded) -> Kept {
        [
            Kept::All,
            Kept::All,
            Kept::All,
            Kept::Odd,
            Kept::Low,
            Kept::KeyIsOne,
            Kept::KeyIsNotNought,
        ][random.below(7) as usize]
    }
}

/// One binding of `T`, by value: every token is a value of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bound {
    a: u32,
    b: u32,
    c: [u32; 2],
    d: u32,
}

/// What a designer's guard of the cases says of a binding, `m` the
/// parameter's value.
type Says = Arc<dyn Fn(&Bound, u32) -> bool + Send + Sync>;

/// A designer's guard over some of `T`'s arcs and the parameter `m`, and
/// the same question for the plain search: whether the sum of what it
/// asks for and a salt leaves a remainder by a modulus.
fn designer(name: &'static str, random: &mut Seeded) -> (Guard, Says) {
    let salt = random.below(5) as u32;
    let modulus = 2 + random.below(3) as u32;
    let says = move |sum: u32| !(sum + salt).is_multiple_of(modulus);
    let guard = match random.below(9) {
        0 => Guard::function(name, ("a",), move |a: &u32| says(*a)),
        1 => Guard::function(name, ("b",), move |b: &u32| says(*b)),
        2 => Guard::function(name, ("a", "b"), move |a: &u32, b: &u32| says(a + b)),
        3 => Guard::function(name, ("c",), move |c: &[&u32]| says(c[0] + c[1])),
        4 => Guard::function(name, ("b", "c"), move |b: &u32, c: &[&u32]| {
            says(b + c[0] + c[1])
        }),
        5 => Guard::function(name, ("d", "a"), move |d: &u32, a: &u32| says(d + a)),
        6 => Guard::function(
            name,
            ("a", "b", "c", "d"),
            move |a: &u32, b: &u32, c: &[&u32], d: &u32| says(a + b + c[0] + c[1] + d),
        ),
        7 => Guard::function(name, ("m",), move |m: &u32| says(*m)),
        _ => Guard::function(name, ("m", "c"), move |m: &u32, c: &[&u32]| {
            says(m + c[0] + c[1])
        }),
    };
    let asks = match guard.info() {
        GuardInfo::Function(function) => function.asks().to_vec(),
        _ => unreachable!("a designer's guard"),
    };
    let plain: Says = Arc::new(move |bound: &Bound, m: u32| {
        let sum = asks
            .iter()
            .map(|name| match name.as_str() {
                "a" => bound.a,
                "b" => bound.b,
                "c" => bound.c[0] + bound.c[1],
                "d" => bound.d,
                _ => m,
            })
            .sum();
        says(sum)
    });
    (guard, plain)
}

/// One random case: three places that `T`'s arcs `a`, `b` (one token each)
/// and `c` (two) take from, perhaps sharing them, a place of its own that
/// `d` reads, a filter on each arc or none, and a guard of designer's
/// guards and a `same_key`, or none.
struct Case {
    net: Net,
    places: [PlaceRef<u32>; 4],
    on: [usize; 4],
    kept: [Kept; 4],
    pairs: Vec<(usize, usize)>,
    says: Vec<Says>,
    m: u32,
    handed: Arc<Mutex<Option<Bound>>>,
}

fn case(random: &mut Seeded) -> Result<Case, BuildError> {
    let mut b = NetBuilder::new();
    let places = ["P0", "P1", "P2", "R"].map(|name| {
        let place = b.place::<u32>(name);
        b.key(place, "k", |value: &u32| key_of(*value));
        place
    });
    for (at, place) in places.into_iter().enumerate() {
        let count = if at == 3 {
            1 + random.below(3)
        } else {
            2 + random.below(6)
        } as u32;
        let first = 100 * (at as u32 + 1);
        b.seed(place, first..first + count);
    }
    let m = random.below(10) as u32;
    b.param("m", m);
    let on = [
        random.below(3) as usize,
        random.below(3) as usize,
        random.below(3) as usize,
        3,
    ];
    let kept = [(); 4].map(|()| Kept::any(random));
    let filtered = |arc: TakeArc<u32>, kept: Kept| match kept.filter() {
        Some(filter) => arc.filter(filter),
        None => arc,
    };
    let read = match kept[3].filter() {
        Some(filter) => ReadArc::new(places[3]).filter(filter),
        None => ReadArc::new(places[3]),
    };
    let handed = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&handed);
    let mut t = b.transition(
        "T",
        (
            filtered(TakeArc::new(places[on[0]]), kept[0]).named("a"),
            filtered(TakeArc::new(places[on[1]]), kept[1]).named("b"),
            filtered(TakeArc::new(places[on[2]]), kept[2])
                .list_of(2)
                .named("c"),
            read.named("d"),
        ),
        (),
        move |a: Lent<u32>, b: Lent<u32>, c: Vec<Lent<u32>>, d: &u32| {
            *seen.lock().unwrap() = Some(Bound {
                a: *a,
                b: *b,
                c: [*c[0], *c[1]],
                d: *d,
            });
        },
    );
    let mut parts = Vec::new();
    let mut says = Vec::new();
    let mut pairs = Vec::new();
    for name in ["g", "h"] {
        if random.below(2) == 0 {
            let (guard, plain) = designer(name, random);
            parts.push(guard);
            says.push(plain);
        }
    }
    if random.below(2) == 0 {
        let (first, second) = [(0, 3), (1, 0), (3, 1)][random.below(3) as usize];
        let name = |arc: usize| ["a", "b", "c", "d"][arc];
        parts.push(Guard::same_key((name(first), "k"), (name(second), "k")));
        pairs.push((first, second));
    }
    match parts.len() {
        0 => {}
        1 => {
            t.guard(parts.pop().unwrap());
        }
        _ => {
            t.guard(Guard::all_of(parts));
        }
    }
    Ok(Case {
        net: b.build()?,
        places,
        on,
        kept,
        pairs,
        says,
        m,
        handed,
    })
}

impl Case {
    /// The first binding of every whole choice, arcs in declaration order,
    /// each arc's candidates oldest first, the guard asked of each whole
    /// choice: what the engine's search must find. With it, whether a
    /// whole choice before it was refused.
    fn plain(&self) -> (Option<Bound>, bool) {
        let marking: Vec<Vec<u32>> = self
            .places
            .iter()
            .map(|place| values(&self.net, *place))
            .collect();
        // The positions of the tokens an arc's filter keeps, but those
        // that arcs before it on its place chose.
        let free = |arc: usize, taken: &[(usize, usize)]| -> Vec<usize> {
            (0..marking[self.on[arc]].len())
                .filter(|&at| self.kept[arc].keeps(marking[self.on[arc]][at]))
                .filter(|&at| !taken.contains(&(self.on[arc], at)))
                .collect()
        };
        let value = |arc: usize, at: usize| marking[self.on[arc]][at];
        let mut refused = false;
        for a in free(0, &[]) {
            let taken = [(self.on[0], a)];
            for b in free(1, &taken) {
                let taken = [(self.on[0], a), (self.on[1], b)];
                let c = free(2, &taken);
                for (i, &c0) in c.iter().enumerate() {
                    for &c1 in &c[i + 1..] {
                        for d in free(3, &[]) {
                            let bound = Bound {
                                a: value(0, a),
                                b: value(1, b),
                                c: [value(2, c0), value(2, c1)],
                                d: value(3, d),
                            };
                            if self.passes(&bound) {
                                return (Some(bound), refused);
                            }
                            refused = true;
                        }
                    }
                }
            }
        }
        (None, refused)
    }

    fn passes(&self, bound: &Bound) -> bool {
        let token = |arc: usize| match arc {
            0 => bound.a,
            1 => bound.b,
            _ => bound.d,
        };
        let paired = self.pairs.iter().all(|&(first, second)| {
            let key = key_of(token(first));
            key.is_some() && key == key_of(token(second))
        });
        paired && self.says.iter().all(|says| says(bound, self.m))
    }
}

/// The engine's search, which asks each guard as soon as the arcs it names
/// have chosen and chooses unrelated arcs apart, finds the binding a plain
/// search of every whole choice in declaration order finds first, on many
/// small nets with shared places, weights, filters, designer's guards over
/// some of the arcs and `same_key`, firing until nothing is enabled.
#[test]
fn the_search_finds_what_a_plain_search_finds_first() {
    let mut random = Seeded(0x005e_ed0f_9a7d);
    let (mut built, mut fired, mut refused) = (0, 0, 0);
    for _ in 0..4000 {
        let Ok(mut case) = case(&mut random) else {
            continue;
        };
        built += 1;
        for _ in 0..6 {
            let (expected, went_past) = case.plain();
            *case.handed.lock().unwrap() = None;
            let stepped = case.net.step_one().unwrap();
            let handed = *case.handed.lock().unwrap();
            assert_eq!(handed, expected, "{:?} {:?}", case.on, case.kept);
            assert_eq!(stepped.is_some(), expected.is_some());
            if expected.is_none() {
                break;
            }
            fired += 1;
            refused += usize::from(went_past);
        }
    }
    // Enough cases built, fired, and found past a refused choice, that the
    // comparison means something.
    assert!(built > 2000, "{built} nets built");
    assert!(fired > 1200, "{fired} firings");
    assert!(refused > 400, "{refused} firings past a refused choice");
}
