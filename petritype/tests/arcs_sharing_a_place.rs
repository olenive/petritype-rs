//! Integration tests for several input arcs of one transition on one place
//! (DESIGN §4.4, the owner's decision D6), ported from the
//! Python library's tests of arcs sharing a place where the two libraries
//! agree.
//!
//! Take arcs, with a filter or without, share a place, each taking a token
//! of its own: the transition is enabled only while the place holds a
//! token for every arc, the arcs choose in declaration order, each the
//! first token no arc before it chose, and a later arc that finds none sends the search back
//! to an earlier arc's next candidate. Every other kind beside another arc
//! on its place is refused when the net is built, and so is an arc of a
//! `same_key` on a shared place. A firing
//! takes all its tokens or none, a failed one that restores puts each back
//! at the front of the place it came from, the first arc's first, and the
//! events, the read API and the topology name each arc. Under the
//! concurrent driver the events name a firing's tokens in arc order too,
//! in the net it runs and in the nets inside it. Two output arcs of one
//! transition to one place are refused at build.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    ArcInfo, ArcKind, BuildError, Count, Distribution, Does, EncapsulatedRefusal, Event,
    FailureKind, Filter, FiringFailed, FiringId, Guard, GuardRefusal, InputToken, Inputs, Launch,
    Lent, Net, NetBuilder, NetError, Outputs, PassOn, PlaceId, PlaceRef, PlacedToken, Query, Reach,
    ReadArc, ResetArc, Routed, SurveyArc, TakeArc, TokenId, TransitionId,
};

mod support;
use support::gate::Gate;
use support::{UNTIMED, Waiting, timeless};

/// A read arc of one token.
const READ: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::One,
};
/// A reset arc with no least.
const RESET: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::All { at_least: 0 },
};
/// A reset arc that waits for a token.
const RESET_AT_LEAST_1: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::All { at_least: 1 },
};
/// A survey arc.
const SURVEY: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::All { at_least: 0 },
};
/// A take arc of one token.
const TAKE: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::One,
};

#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("broken")
    }
}

impl std::error::Error for Broken {}

/// The values a place holds, in queue order.
fn values<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<T>(place.id(), id).unwrap().clone())
        .collect()
}

/// The ids a place holds, in queue order.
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

fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

/// The tokens a query finds, in the order it finds them.
fn found(net: &Net, query: impl Into<Query>) -> Vec<TokenId> {
    net.query(&query.into())
        .expect("every place exists")
        .into_iter()
        .map(|found| found.token)
        .collect()
}

/// The failure a firing ended in.
fn failure(error: NetError) -> FiringFailed {
    match error {
        NetError::FiringFailed(failed) => failed,
        other => panic!("a failed firing, not {other:?}"),
    }
}

// ----- two oxygen radicals ----------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Radical(u32);

#[derive(Debug, Clone, PartialEq)]
struct Molecule(u32, u32);

/// `Radicals`, a port, and `Bond`, which takes two of them through two take
/// arcs and makes a molecule.
fn oxygen() -> (Net, PlaceRef<Radical>, PlaceRef<Molecule>, TransitionId) {
    let mut b = NetBuilder::new();
    let radicals = b.place::<Radical>("Radicals");
    let molecules = b.place::<Molecule>("Molecules");
    b.port(radicals);
    let bond = b
        .transition(
            "Bond",
            (
                TakeArc::new(radicals).named("radicals"),
                TakeArc::new(radicals).named("radicals_2"),
            ),
            (molecules.named("molecules"),),
            |a: Lent<Radical>, c: Lent<Radical>| (Molecule(a.0, c.0),),
        )
        .id();
    (
        b.build().expect("two takes share a place"),
        radicals,
        molecules,
        bond,
    )
}

#[test]
fn two_oxygen_radicals_make_one_molecule_and_one_radical_waits() {
    let (mut net, radicals, molecules, bond) = oxygen();
    net.record_events(true);
    let first = net.put(radicals, Radical(1));
    assert!(!net.is_enabled(bond), "one radical for two arcs");
    assert_eq!(net.step_one().unwrap(), None, "it waits");
    assert_eq!(ids(&net, radicals), [first], "and takes nothing");
    assert!(matches!(
        net.fire_and_wait(bond),
        Err(NetError::NotEnabled { .. })
    ));

    let second = net.put(radicals, Radical(2));
    assert_eq!(net.enabled(), [bond]);
    net.drain_events().for_each(drop);
    assert_eq!(net.step_one().unwrap(), Some(bond));
    assert_eq!(
        values(&net, molecules),
        [Molecule(1, 2)],
        "the first arc takes the front token, the second the one after"
    );
    let produced = ids(&net, molecules)[0];
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: bond,
                launched_at: UNTIMED,
                tokens: Some(vec![
                    take(0, radicals.id(), first),
                    take(1, radicals.id(), second)
                ]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
            },
            Event::Landed {
                firing,
                transition: bond,
                produced: vec![placed(0, molecules.id(), produced)],
                note: None,
            },
        ],
        "each arc's token, in arc order"
    );

    for n in 3..=5 {
        net.put(radicals, Radical(n));
    }
    assert_eq!(net.step_one().unwrap(), Some(bond));
    assert_eq!(net.step_one().unwrap(), None, "the fifth radical waits");
    assert_eq!(values(&net, molecules), [Molecule(1, 2), Molecule(3, 4)]);
    assert_eq!(values(&net, radicals), [Radical(5)]);
}

/// The read API, the arc list and the topology carry each arc, and a
/// firing launched in a call of its own reports both tokens at launch.
#[test]
fn each_arc_is_named_in_the_read_api_the_topology_and_the_events() {
    let (mut net, radicals, molecules, bond) = oxygen();
    net.record_events(true);
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.inputs, [(radicals.id(), TAKE), (radicals.id(), TAKE)]);
    let inputs: Vec<ArcInfo> = net
        .arcs()
        .filter(|arc| matches!(arc, ArcInfo::Input { .. }))
        .collect();
    assert_eq!(inputs.len(), 2, "two arcs, two arrows");
    assert!(inputs.iter().all(|arc| matches!(
        arc,
        ArcInfo::Input { place, transition, kind: TAKE, .. }
            if *place == radicals.id() && *transition == bond
    )));
    assert_eq!(net.topology().arcs, net.arcs().collect::<Vec<_>>());

    let first = net.put(radicals, Radical(1));
    let second = net.put(radicals, Radical(2));
    net.drain_events().for_each(drop);
    let firing = net.fire(bond).unwrap().expect("named");
    assert_eq!(net.count(radicals.id()), 0, "both out at launch");
    assert_eq!(
        timeless(net.drain_events()),
        [Event::Launched {
            firing: FiringId::new(1),
            transition: bond,
            launched_at: UNTIMED,
            tokens: Some(vec![
                take(0, radicals.id(), first),
                take(1, radicals.id(), second)
            ]),
            launch_value: petritype::control::Value::None,
            due_at: None,
            deadline_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
        }]
    );
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    assert_eq!(values(&net, molecules), [Molecule(1, 2)]);
}

/// Beside a read arc on a place of its own, two takes on one place take
/// their two tokens at launch, and the token read stays in its place while
/// the body runs off the net.
#[test]
fn takes_on_a_shared_place_beside_a_read_arc_leave_the_token_read_in_its_place() {
    let mut b = NetBuilder::new();
    let radicals = b.place::<Radical>("Radicals");
    let molecules = b.place::<Molecule>("Molecules");
    let offset = b.place::<u32>("Offset");
    b.seed(radicals, (1..=3).map(Radical));
    b.seed(offset, [10]);
    b.transition(
        "Bond",
        (
            TakeArc::new(radicals).named("radicals"),
            ReadArc::new(offset).named("offset"),
            TakeArc::new(radicals).named("radicals_2"),
        ),
        (molecules.named("molecules"),),
        |a: Lent<Radical>, n: &u32, c: Lent<Radical>| (Molecule(a.0 + *n, c.0 + *n),),
    );
    let mut net = b.build().unwrap();
    let bond = net.transition_named("Bond").unwrap();
    let firing = net.fire(bond).unwrap().expect("named");
    assert_eq!(values(&net, radicals), [Radical(3)], "two taken at launch");
    assert_eq!(values(&net, offset), [10], "the token read stays");
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    assert_eq!(net.step_one().unwrap(), None, "one radical left");
    assert_eq!(values(&net, molecules), [Molecule(11, 12)]);
    assert_eq!(values(&net, radicals), [Radical(3)]);
    assert_eq!(values(&net, offset), [10]);
}

/// A struct of arcs with two fields on one place: its arcs are flat, in
/// field order, like any others.
#[test]
fn a_struct_of_arcs_may_read_one_place_through_two_fields() {
    #[derive(Inputs)]
    struct Bonding<'a> {
        left: Lent<'a, Radical>,
        right: Lent<'a, Radical>,
    }
    let mut b = NetBuilder::new();
    let radicals = b.place::<Radical>("Radicals");
    let molecules = b.place::<Molecule>("Molecules");
    b.seed(radicals, [Radical(1), Radical(2)]);
    b.transition(
        "Bond",
        (BondingArcs {
            right: TakeArc::new(radicals),
            left: TakeArc::new(radicals),
        },),
        (molecules.named("molecules"),),
        |pair: Bonding<'_>| (Molecule(pair.left.0, pair.right.0),),
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap().expect("Bond");
    assert_eq!(values(&net, molecules), [Molecule(1, 2)], "in field order");
}

// ----- a ballroom ---------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Dancer {
    name: &'static str,
    role: &'static str,
}

fn lady(name: &'static str) -> Dancer {
    Dancer { name, role: "lady" }
}

fn gentleman(name: &'static str) -> Dancer {
    Dancer {
        name,
        role: "gentleman",
    }
}

fn role(role: &str) -> Filter {
    Filter::equal("role", role)
}

/// Either role: a filter that accepts every dancer.
fn anyone() -> Filter {
    Filter::one_of("role", ["lady", "gentleman"])
}

struct Ballroom {
    net: Net,
    hall: PlaceRef<Dancer>,
    floor: PlaceRef<(Dancer, Dancer)>,
    dance: TransitionId,
}

/// `Ballroom`, a port keyed by role and seeded with `seed`, and `Dance`,
/// which takes a couple through two take arcs with filters, `first` and then
/// `second`, onto `Floor`.
fn ballroom(seed: &[Dancer], first: Filter, second: Filter) -> Ballroom {
    let mut b = NetBuilder::new();
    let hall = b.place::<Dancer>("Ballroom");
    let floor = b.place::<(Dancer, Dancer)>("Floor");
    b.port(hall);
    b.key(hall, "role", |d: &Dancer| d.role);
    b.seed(hall, seed.iter().cloned());
    let dance = b
        .transition(
            "Dance",
            (
                TakeArc::new(hall).filter(first).named("hall"),
                TakeArc::new(hall).filter(second).named("hall_2"),
            ),
            (floor.named("floor"),),
            |a: Lent<Dancer>, c: Lent<Dancer>| (((*a).clone(), (*c).clone()),),
        )
        .id();
    Ballroom {
        net: b.build().expect("two takes with filters share a place"),
        hall,
        floor,
        dance,
    }
}

#[test]
fn a_lady_and_a_gentleman_are_taken_from_one_ballroom() {
    let mut r = ballroom(
        &[lady("Ada"), lady("Cleo")],
        role("lady"),
        role("gentleman"),
    );
    assert!(!r.net.is_enabled(r.dance), "two ladies and no gentleman");
    r.net.put(r.hall, gentleman("Ben"));
    assert!(r.net.is_enabled(r.dance), "one of each");
    r.net.step_one().unwrap().expect("Dance");
    assert_eq!(values(&r.net, r.floor), [(lady("Ada"), gentleman("Ben"))]);
    assert_eq!(
        values(&r.net, r.hall),
        [lady("Cleo")],
        "the rest keep their places"
    );
    assert_eq!(found(&r.net, role("lady")), ids(&r.net, r.hall));
    assert!(found(&r.net, role("gentleman")).is_empty());

    let r = ballroom(
        &[gentleman("Ben"), gentleman("Dan")],
        role("lady"),
        role("gentleman"),
    );
    assert!(!r.net.is_enabled(r.dance), "two gentlemen and no lady");
}

#[test]
fn two_arcs_never_take_the_same_token() {
    let mut r = ballroom(&[lady("Ada")], anyone(), anyone());
    assert!(
        !r.net.is_enabled(r.dance),
        "one dancer that both filters accept"
    );
    r.net.put(r.hall, gentleman("Ben"));
    r.net.step_one().unwrap().expect("Dance");
    assert_eq!(values(&r.net, r.floor), [(lady("Ada"), gentleman("Ben"))]);
}

/// The first arc declared takes the front token, the next the one after;
/// a take with a filter takes the first token its filter accepts that no earlier
/// arc took.
#[test]
fn each_arc_takes_the_first_token_no_arc_before_it_took() {
    fn parity(even: bool) -> Filter {
        Filter::equal("parity", if even { "even" } else { "odd" })
    }
    /// A builder with `Numbers`, seeded 1 to 6 and keyed by parity, and
    /// `Taken`.
    fn numbers() -> (NetBuilder, PlaceRef<u32>, PlaceRef<Vec<u32>>) {
        let mut b = NetBuilder::new();
        let numbers = b.place::<u32>("Numbers");
        let taken = b.place::<Vec<u32>>("Taken");
        b.key(numbers, "parity", |n: &u32| {
            if n.is_multiple_of(2) { "even" } else { "odd" }
        });
        b.seed(numbers, 1..=6);
        (b, numbers, taken)
    }
    let three = |a: Lent<u32>, c: Lent<u32>, d: Lent<u32>| (vec![*a, *c, *d],);

    let (mut b, p, taken) = numbers();
    let arcs = (
        TakeArc::new(p).named("p"),
        TakeArc::new(p).filter(parity(false)).named("p_2"),
        TakeArc::new(p).named("p_3"),
    );
    b.transition("Take", arcs, (taken.named("taken"),), three);
    let mut net = b.build().unwrap();
    net.step_one().unwrap().expect("Take");
    assert_eq!(values(&net, taken), [vec![1, 3, 2]]);
    assert_eq!(values(&net, p), [4, 5, 6]);

    let (mut b, p, taken) = numbers();
    let arcs = (
        TakeArc::new(p).filter(parity(true)).named("p"),
        TakeArc::new(p).named("p_2"),
        TakeArc::new(p).filter(parity(true)).named("p_3"),
    );
    b.transition("Take", arcs, (taken.named("taken"),), three);
    let mut net = b.build().unwrap();
    net.step_one().unwrap().expect("Take");
    assert_eq!(values(&net, taken), [vec![2, 1, 4]]);
    assert_eq!(values(&net, p), [3, 5, 6]);
}

/// When a later arc finds no token, the search goes back and tries an
/// earlier arc's next candidate: so the order the filters are declared in
/// decides which binding is chosen, never whether there is one.
#[test]
fn a_later_arc_that_finds_no_token_sends_the_search_back() {
    let couple = [gentleman("Ben"), lady("Ada")];
    let mut r = ballroom(&couple, anyone(), role("gentleman"));
    r.net
        .step_one()
        .unwrap()
        .expect("the first filter gives Ben up for Ada");
    assert_eq!(values(&r.net, r.floor), [(lady("Ada"), gentleman("Ben"))]);
    let mut r = ballroom(&couple, role("gentleman"), anyone());
    r.net
        .step_one()
        .unwrap()
        .expect("the narrower filter first");
    assert_eq!(values(&r.net, r.floor), [(gentleman("Ben"), lady("Ada"))]);

    // A plain take gives its front token up as well.
    for take_first in [true, false] {
        let mut b = NetBuilder::new();
        let hall = b.place::<Dancer>("Ballroom");
        let floor = b.place::<(Dancer, Dancer)>("Floor");
        b.key(hall, "role", |d: &Dancer| d.role);
        b.seed(hall, couple.iter().cloned());
        let dance = if take_first {
            b.transition(
                "Dance",
                (
                    TakeArc::new(hall).named("hall"),
                    TakeArc::new(hall).filter(role("gentleman")).named("hall_2"),
                ),
                (floor.named("floor"),),
                |a: Lent<Dancer>, c: Lent<Dancer>| (((*a).clone(), (*c).clone()),),
            )
            .id()
        } else {
            b.transition(
                "Dance",
                (
                    TakeArc::new(hall).filter(role("gentleman")).named("hall"),
                    TakeArc::new(hall).named("hall_2"),
                ),
                (floor.named("floor"),),
                |a: Lent<Dancer>, c: Lent<Dancer>| (((*a).clone(), (*c).clone()),),
            )
            .id()
        };
        let mut net = b.build().unwrap();
        net.fire_and_wait(dance).unwrap();
        let danced = if take_first {
            (lady("Ada"), gentleman("Ben"))
        } else {
            (gentleman("Ben"), lady("Ada"))
        };
        assert_eq!(values(&net, floor), [danced], "take first: {take_first}");
    }
}

// ----- what is refused --------------------------------------------------------------

/// Declares a transition over `P`.
type Declare = fn(&mut NetBuilder, PlaceRef<u32>);

/// A transition over `P`, a place of numbers keyed by `n`, declared by
/// `declare`; the build's answer.
fn built(declare: Declare) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.key(p, "n", |n: &u32| i64::from(*n));
    declare(&mut b, p);
    b.build()
}

fn refused_as(declare: Declare) -> ArcKind {
    match built(declare) {
        Err(BuildError::ArcCannotSharePlace {
            transition,
            place,
            kind,
        }) => {
            assert_eq!((transition.as_str(), place.as_str()), ("T", "P"));
            kind
        }
        other => panic!("a refusal of the shared place, not {other:?}"),
    }
}

#[test]
fn every_other_kind_beside_another_arc_on_its_place_is_refused_at_build() {
    let beside_a_take: [(ArcKind, Declare); 5] = [
        (RESET_AT_LEAST_1, |b, p| {
            b.transition(
                "T",
                (
                    TakeArc::new(p).named("p"),
                    ResetArc::new(p).at_least(1).named("p_2"),
                ),
                (),
                |_: Lent<u32>, _: Vec<Lent<u32>>| {},
            );
        }),
        (RESET, |b, p| {
            b.transition(
                "T",
                (TakeArc::new(p).named("p"), ResetArc::new(p).named("p_2")),
                (),
                |_: Lent<u32>, _: Vec<Lent<u32>>| {},
            );
        }),
        (READ, |b, p| {
            b.transition(
                "T",
                (TakeArc::new(p).named("p"), ReadArc::new(p).named("p_2")),
                (),
                |_: Lent<u32>, _: &u32| {},
            );
        }),
        (READ, |b, p| {
            let arc = ReadArc::new(p).filter(Filter::present("n")).named("p_2");
            b.transition(
                "T",
                (TakeArc::new(p).named("p"), arc),
                (),
                |_: Lent<u32>, _: &u32| {},
            );
        }),
        (SURVEY, |b, p| {
            b.transition(
                "T",
                (TakeArc::new(p).named("p"), SurveyArc::new(p).named("p_2")),
                (),
                |_: Lent<u32>, _: Vec<&u32>| {},
            );
        }),
    ];
    for (kind, declare) in beside_a_take {
        assert_eq!(refused_as(declare), kind);
    }

    // Whichever comes first, and two of one kind, and beside a take with a filter.
    assert_eq!(
        refused_as(|b, p| {
            b.transition(
                "T",
                (ReadArc::new(p).named("p"), TakeArc::new(p).named("p_2")),
                (),
                |_: &u32, _: Lent<u32>| {},
            );
        }),
        READ
    );
    assert_eq!(
        refused_as(|b, p| {
            b.transition(
                "T",
                (ReadArc::new(p).named("p"), ReadArc::new(p).named("p_2")),
                (),
                |_: &u32, _: &u32| {},
            );
        }),
        READ
    );
    assert_eq!(
        refused_as(|b, p| {
            let arcs = (
                TakeArc::new(p).filter(Filter::present("n")).named("p"),
                TakeArc::new(p).named("p_2"),
                ResetArc::new(p).named("p_3"),
            );
            b.transition(
                "T",
                arcs,
                (),
                |_: Lent<u32>, _: Lent<u32>, _: Vec<Lent<u32>>| {},
            );
        }),
        RESET
    );

    let error = built(|b, p| {
        b.transition(
            "T",
            (TakeArc::new(p).named("p"), ReadArc::new(p).named("p_2")),
            (),
            |_: Lent<u32>, _: &u32| {},
        );
    })
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "transition \"T\" reads place \"P\" through a ReadArc and another input arc; \
         only TakeArcs share a place, each taking tokens of its own, and InhibitorArcs, which \
         take none"
    );

    // Two arcs on two places, and three takes on one, build.
    built(|b, p| {
        let q = b.place::<u32>("Q");
        b.transition(
            "T",
            (TakeArc::new(p).named("p"), ReadArc::new(q).named("q")),
            (),
            |_: Lent<u32>, _: &u32| {},
        );
    })
    .unwrap();
    built(|b, p| {
        let arcs = (
            TakeArc::new(p).named("p"),
            TakeArc::new(p).filter(Filter::present("n")).named("p_2"),
            TakeArc::new(p).named("p_3"),
        );
        b.transition("T", arcs, (), |_: Lent<u32>, _: Lent<u32>, _: Lent<u32>| {});
    })
    .unwrap();
}

// ----- arcs that pair tokens ----------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Order(&'static str);

#[derive(Debug, Clone, PartialEq)]
struct Unit(&'static str);

/// `Orders` keyed by the unit each names, `Units` keyed by name, `Stamps`,
/// and a transition `T` that `declare` adds over them.
fn depot(
    declare: impl FnOnce(&mut NetBuilder, PlaceRef<Order>, PlaceRef<Unit>, PlaceRef<u32>),
) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let orders = b.place::<Order>("Orders");
    let units = b.place::<Unit>("Units");
    let stamps = b.place::<u32>("Stamps");
    b.key(orders, "unit", |o: &Order| o.0);
    b.key(units, "name", |u: &Unit| u.0);
    b.seed(orders, [Order("Ben"), Order("Ada")]);
    b.seed(units, [Unit("Ada"), Unit("Ben")]);
    b.seed(stamps, [1, 2, 3]);
    declare(&mut b, orders, units, stamps);
    b.build()
}

/// `same_key` from an order to the unit it names.
fn named_by(order: &str, unit: &str) -> Guard {
    Guard::same_key((order.to_owned(), "unit"), (unit.to_owned(), "name"))
}

/// Each arc of a `same_key` reads a place of its own, as Python petritype
/// asks: a second arc on either place is refused, since it could take the
/// token the pair was found with. A pairing beside takes that share another
/// place fires.
#[test]
fn an_arc_of_a_same_key_on_a_shared_place_is_refused() {
    let shared = |result: Result<Net, BuildError>| match result {
        Err(BuildError::GuardRefused {
            transition,
            refusal,
        }) => {
            assert_eq!(transition, "T");
            match *refusal {
                GuardRefusal::SharedPlace { arc, place } => (arc, place),
                other => panic!("a refusal of the pair's shared place, not {other:?}"),
            }
        }
        other => panic!("a refused guard, not {other:?}"),
    };
    let refused = shared(depot(|b, orders, units, _| {
        b.transition(
            "T",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(orders).named("orders_2"),
                TakeArc::new(units).named("units"),
            ),
            (),
            |_: Lent<Order>, _: Lent<Order>, _: Lent<Unit>| {},
        )
        .guard(named_by("orders", "units"));
    }));
    assert_eq!(
        refused,
        ("orders".to_owned(), "Orders".to_owned()),
        "the earlier arc's place"
    );
    let refused = shared(depot(|b, orders, units, _| {
        b.transition(
            "T",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(units).named("units"),
                TakeArc::new(units).named("units_2"),
            ),
            (),
            |_: Lent<Order>, _: Lent<Unit>, _: Lent<Unit>| {},
        )
        .guard(named_by("orders", "units"));
    }));
    assert_eq!(
        refused,
        ("units".to_owned(), "Units".to_owned()),
        "the later arc's place"
    );
    let error = depot(|b, orders, units, _| {
        b.transition(
            "T",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(units)
                    .filter(Filter::present("name"))
                    .named("units"),
                TakeArc::new(units).named("units_2"),
            ),
            (),
            |_: Lent<Order>, _: Lent<Unit>, _: Lent<Unit>| {},
        )
        .guard(named_by("orders", "units_2"));
    })
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the guard of transition \"T\": same_key names arc \"units_2\", whose place \"Units\" \
         another arc reads too"
    );

    let mut net = depot(|b, orders, units, stamps| {
        let done = b.place::<(Order, Unit, u32, u32)>("Done");
        b.transition(
            "T",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(units).named("units"),
                TakeArc::new(stamps).named("stamps"),
                TakeArc::new(stamps).named("stamps_2"),
            ),
            (done.named("done"),),
            |o: Lent<Order>, u: Lent<Unit>, a: Lent<u32>, c: Lent<u32>| {
                (((*o).clone(), (*u).clone(), *a, *c),)
            },
        )
        .guard(named_by("orders", "units"));
    })
    .expect("the pair reads places of its own");
    net.step_one().unwrap().expect("T");
    let done = net.place_ref::<(Order, Unit, u32, u32)>("Done").unwrap();
    assert_eq!(values(&net, done), [(Order("Ben"), Unit("Ben"), 1, 2)]);
}

// ----- failure ------------------------------------------------------------------------

/// A failed firing puts each token back where it was in the place it came
/// from, with its id: `[1, 2, 3]` again after two takes.
#[test]
fn a_failed_firing_puts_the_tokens_back_in_arc_order_with_their_ids() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.seed(p, [1, 2, 3]);
    let boom = b
        .transition(
            "Boom",
            (TakeArc::new(p).named("p"), TakeArc::new(p).named("p_2")),
            (),
            |_: Lent<u32>, _: Lent<u32>| -> Result<(), Broken> { Err(Broken) },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let before = ids(&net, p);
    net.drain_events().for_each(drop);
    failure(net.fire_and_wait(boom).unwrap_err());
    assert_eq!(ids(&net, p), before, "every token back, ids kept");
    assert_eq!(values(&net, p), [1, 2, 3]);
    assert!(matches!(
        net.drain_events().next_back(),
        Some(Event::Failed { kind: FailureKind::Body, put_back, .. })
            if put_back == [placed(0, p.id(), before[0]), placed(1, p.id(), before[1])]
    ));
}

/// Two takes with filters that took from the middle and the front put their
/// tokens back where they were, and the key index follows: each query
/// finds what the place holds, and the next firing takes the same couple
/// again.
#[test]
fn a_failed_keyed_firing_puts_the_couple_back_and_the_index_follows() {
    let fail = Arc::new(AtomicBool::new(true));
    let failing = Arc::clone(&fail);
    let mut b = NetBuilder::new();
    let hall = b.place::<Dancer>("Ballroom");
    let floor = b.place::<(Dancer, Dancer)>("Floor");
    b.key(hall, "role", |d: &Dancer| d.role);
    b.seed(hall, [lady("Ada"), gentleman("Ben"), lady("Cleo")]);
    let dance = b
        .transition(
            "Dance",
            (
                TakeArc::new(hall).filter(role("gentleman")).named("hall"),
                TakeArc::new(hall).filter(role("lady")).named("hall_2"),
            ),
            (floor.named("floor"),),
            move |a: Lent<Dancer>, c: Lent<Dancer>| -> Result<((Dancer, Dancer),), Broken> {
                if failing.load(Ordering::SeqCst) {
                    return Err(Broken);
                }
                Ok((((*a).clone(), (*c).clone()),))
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let [ada, ben, cleo] = ids(&net, hall)[..] else {
        panic!("three dancers")
    };
    failure(net.fire_and_wait(dance).unwrap_err());
    assert_eq!(
        ids(&net, hall),
        [ada, ben, cleo],
        "each back where it was, with its id"
    );
    assert_eq!(found(&net, role("lady")), [ada, cleo]);
    assert_eq!(found(&net, role("gentleman")), [ben]);
    assert_eq!(found(&net, Query::new()), [ada, ben, cleo]);

    fail.store(false, Ordering::SeqCst);
    net.fire_and_wait(dance).unwrap();
    assert_eq!(values(&net, floor), [(gentleman("Ben"), lady("Ada"))]);
    assert_eq!(found(&net, role("lady")), [cleo]);
    assert!(found(&net, role("gentleman")).is_empty());
}

/// A firing takes all its tokens or none: a key function that panics on
/// the second token, before anything moves, leaves both where they were,
/// with their ids and their index entries, and nothing in flight.
#[test]
fn a_panic_before_the_second_token_is_taken_leaves_both_in_place() {
    let armed = Arc::new(AtomicBool::new(false));
    let breaks = Arc::clone(&armed);
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let out = b.place::<Vec<u32>>("Out");
    b.key(p, "n", move |n: &u32| {
        assert!(
            !(breaks.load(Ordering::SeqCst) && *n == 2),
            "the key function broke on 2"
        );
        i64::from(*n)
    });
    b.seed(p, [1, 2]);
    let pair = b
        .transition(
            "Pair",
            (TakeArc::new(p).named("p"), TakeArc::new(p).named("p_2")),
            (out.named("out"),),
            |a: Lent<u32>, c: Lent<u32>| (vec![*a, *c],),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let before = ids(&net, p);
    net.drain_events().for_each(drop);

    armed.store(true, Ordering::SeqCst);
    let caught = catch_unwind(AssertUnwindSafe(|| net.fire_and_wait(pair)));
    assert!(caught.is_err(), "the key function's panic comes out");
    armed.store(false, Ordering::SeqCst);
    assert_eq!(ids(&net, p), before, "neither token moved");
    assert!(!net.is_in_flight(pair));
    assert_eq!(net.drain_events().count(), 0, "no firing was told");
    for n in [1_i64, 2] {
        assert_eq!(found(&net, Filter::equal("n", n)).len(), 1);
    }

    net.fire_and_wait(pair).unwrap();
    assert_eq!(values(&net, out), [vec![1, 2]]);
}

// ----- the concurrent driver ----------------------------------------------------------

/// Every launch of a sweep takes tokens of its own: each radical ends up in
/// exactly one molecule or as one stray, whichever transition launched
/// first, in either mode. In a concurrent run, of two threads or the
/// default 16, the first `Bond` is airborne until `Stray` has run twice:
/// launched beside it, and again in a later round while its tokens are
/// still out.
#[test]
fn the_concurrent_driver_takes_distinct_tokens_for_every_launch() {
    let modes = [
        Mode::Sequential,
        Mode::Concurrent,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::new(2).unwrap(),
        },
    ];
    for mode in modes {
        let mut b = NetBuilder::new();
        let radicals = b.place::<Radical>("Radicals");
        let molecules = b.place::<Molecule>("Molecules");
        let strays = b.place::<Radical>("Strays");
        b.seed(radicals, (1..=9).map(Radical));
        let strays_ran = Arc::new(AtomicUsize::new(0));
        let bond_ends = Gate::new();
        if mode == Mode::Sequential {
            bond_ends.open();
        }
        let held = bond_ends.clone();
        b.transition(
            "Bond",
            (
                TakeArc::new(radicals).named("radicals"),
                TakeArc::new(radicals).named("radicals_2"),
            ),
            (molecules.named("molecules"),),
            move |a: Lent<Radical>, c: Lent<Radical>| {
                held.pass();
                (Molecule(a.0, c.0),)
            },
        );
        let ran = Arc::clone(&strays_ran);
        b.transition(
            "Stray",
            (TakeArc::new(radicals).named("radicals"),),
            (strays.named("strays").passing_on("radicals"),),
            move |a: Lent<Radical>| {
                if ran.fetch_add(1, Ordering::SeqCst) + 1 == 2 {
                    bond_ends.open();
                }
                (a.pass_on(),)
            },
        );
        let mut net = b.build().unwrap();
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(net.count(radicals.id()), 0, "{mode:?}");
        let mut seen: Vec<u32> = values(&net, molecules)
            .into_iter()
            .flat_map(|Molecule(a, c)| {
                assert!(a < c, "{mode:?}: each takes the front two left");
                [a, c]
            })
            .chain(values(&net, strays).into_iter().map(|Radical(n)| n))
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, (1..=9).collect::<Vec<_>>(), "{mode:?}: each once");
    }
}

/// The conformance ballroom of PROTOCOL.md §11 with `seed` on its floor:
/// `Form a Set` takes two couples through two plain takes, and `Dance` a
/// lady and then a gentleman through two takes with filters, failing for Fred and
/// putting both back.
struct Ball {
    net: Net,
    floor: PlaceRef<Dancer>,
    form_a_set: TransitionId,
    dance: TransitionId,
}

fn ball(seed: &[Dancer]) -> Ball {
    let mut b = NetBuilder::new();
    let floor = b.place::<Dancer>("Floor");
    let couples = b.place::<String>("Couples");
    let sets = b.place::<String>("Sets");
    b.key(floor, "role", |d: &Dancer| d.role);
    b.seed(floor, seed.iter().cloned());
    let form_a_set = b
        .transition(
            "Form a Set",
            (
                TakeArc::new(couples).named("first"),
                TakeArc::new(couples).named("second"),
            ),
            (sets.named("set"),),
            |first: Lent<String>, second: Lent<String>| (format!("{first} with {second}"),),
        )
        .id();
    let dance = b
        .transition(
            "Dance",
            (
                TakeArc::new(floor).filter(role("lady")).named("lady"),
                TakeArc::new(floor)
                    .filter(role("gentleman"))
                    .named("gentleman"),
            ),
            (couples.named("couple"),),
            |lady: Lent<Dancer>, gentleman: Lent<Dancer>| -> Result<(String,), Broken> {
                if gentleman.name == "Fred" {
                    return Err(Broken);
                }
                Ok((format!("{} and {}", lady.name, gentleman.name),))
            },
        )
        .id();
    Ball {
        net: b.build().expect("the ballroom"),
        floor,
        form_a_set,
        dance,
    }
}

/// Where the ballroom stands when the concurrent driver runs.
#[derive(Debug, Clone, Copy)]
enum Standing {
    Alone,
    InAToken,
    InASubnet,
}

/// What [`run_concurrently`] gives back: the run's result, the dancers on
/// the ballroom's floor by name, and what the run logged.
type Run = (
    Result<drivers::RunSummary, drivers::DriverError>,
    HashMap<(PlaceId, TokenId), &'static str>,
    Vec<Event>,
);

/// The ballroom run by the concurrent driver, standing as `at` says, with
/// an inner net's events unwrapped.
fn run_concurrently(room: Ball, at: Standing) -> Run {
    fn unwrapped(event: Event) -> Event {
        match event {
            Event::Nested { event, .. } | Event::Subnet { event, .. } => unwrapped(*event),
            other => other,
        }
    }
    let names = ids(&room.net, room.floor)
        .into_iter()
        .zip(values(&room.net, room.floor))
        .map(|(id, dancer)| ((room.floor.id(), id), dancer.name))
        .collect();
    let mut net = match at {
        Standing::Alone => room.net,
        Standing::InAToken => {
            let mut b = NetBuilder::new();
            let halls = b.place_nested::<Net>("Halls");
            b.seed(halls, [room.net]);
            b.build().expect("a token carries the ballroom")
        }
        Standing::InASubnet => {
            let mut b = NetBuilder::new();
            b.subnet_place("Ballroom", room.net);
            b.build().expect("a subnet place holds the ballroom")
        }
    };
    net.record_events(true);
    let result = drivers::run(&mut net, Mode::Concurrent, Limits::default());
    let events = net.drain_events().map(unwrapped).collect();
    (result, names, events)
}

/// The protocol has no concurrent mode, so this holds the order of
/// PROTOCOL.md §5.1 off the wire: under [`Mode::Concurrent`] a firing's
/// `Launched` and `Failed` name its tokens in the order of its consuming
/// arcs, the lady's take before the gentleman's though a gentleman
/// stands in front, and of two plain takes the first the front couple; in
/// the net the driver runs, in a token's net and in a subnet.
#[test]
fn the_concurrent_driver_names_a_firing_s_tokens_in_the_order_of_its_consuming_arcs() {
    for at in [Standing::Alone, Standing::InAToken, Standing::InASubnet] {
        let room = ball(&[
            gentleman("Ben"),
            lady("Ada"),
            gentleman("Dan"),
            lady("Cleo"),
        ]);
        let (dance, form_a_set) = (room.dance, room.form_a_set);
        let (result, names, events) = run_concurrently(room, at);
        assert!(result.expect("the ball runs").quiesced, "{at:?}");
        let launched = |of: TransitionId| -> Vec<Vec<InputToken>> {
            events
                .iter()
                .filter_map(|event| match event {
                    Event::Launched {
                        transition,
                        tokens: Some(tokens),
                        ..
                    } if *transition == of => Some(tokens.clone()),
                    _ => None,
                })
                .collect()
        };
        let danced: Vec<Vec<(usize, &str)>> = launched(dance)
            .iter()
            .map(|tokens| {
                tokens
                    .iter()
                    .map(|token| (token.arc, names[&(token.place, token.id)]))
                    .collect()
            })
            .collect();
        assert_eq!(
            danced,
            [[(0, "Ada"), (1, "Ben")], [(0, "Cleo"), (1, "Dan")]],
            "{at:?}"
        );
        // The couples as `Form a Set` takes them: the first by its first arc.
        let couples: Vec<InputToken> = events
            .iter()
            .filter_map(|event| match event {
                Event::Landed {
                    transition,
                    produced,
                    ..
                } if *transition == dance => Some(produced.clone()),
                _ => None,
            })
            .flatten()
            .zip(0..)
            .map(|(couple, arc)| take(arc, couple.place, couple.id))
            .collect();
        assert_eq!(
            launched(form_a_set),
            [couples],
            "{at:?}: the front couple first"
        );

        let (result, names, events) = run_concurrently(ball(&[gentleman("Fred"), lady("Eve")]), at);
        assert!(
            matches!(result, Err(drivers::DriverError::FiringFailed { .. })),
            "{at:?}"
        );
        let told: Vec<(&str, Vec<&str>)> = events
            .iter()
            .filter_map(|event| match event {
                Event::Launched {
                    tokens: Some(tokens),
                    ..
                } => Some((
                    "launched",
                    tokens.iter().map(|token| (token.place, token.id)).collect(),
                )),
                Event::Failed {
                    kind: FailureKind::Body,
                    put_back,
                    ..
                } => Some((
                    "failed",
                    put_back
                        .iter()
                        .map(|token| (token.place, token.id))
                        .collect(),
                )),
                _ => None,
            })
            .map(|(what, pairs): (&str, Vec<(PlaceId, TokenId)>)| {
                (what, pairs.iter().map(|pair| names[pair]).collect())
            })
            .collect();
        assert_eq!(
            told,
            [
                ("launched", vec!["Eve", "Fred"]),
                ("failed", vec!["Eve", "Fred"])
            ],
            "{at:?}"
        );
    }
}

// ----- a subnet's port ----------------------------------------------------------------

/// A reactor: `Radicals`, its port, keyed by spin (even numbers up, odd
/// down) and seeded with `seed`.
fn reactor(seed: impl IntoIterator<Item = u32>) -> Net {
    let mut b = NetBuilder::new();
    let radicals = b.place::<Radical>("Radicals");
    b.port(radicals);
    b.key(radicals, "spin", |r: &Radical| {
        if r.0.is_multiple_of(2) { "up" } else { "down" }
    });
    b.seed(radicals, seed.into_iter().map(Radical));
    b.build().expect("a reactor")
}

fn spin(spin: &str) -> Filter {
    Filter::equal("spin", spin)
}

/// The port of a subnet place is a place like any other here: two takes
/// share it, two takes with filters choose through the subnet's index, and a
/// failed firing puts both back into the port with their ids.
#[test]
fn a_subnet_s_port_may_be_the_shared_place() {
    let fail = Arc::new(AtomicBool::new(false));
    let failing = Arc::clone(&fail);
    let mut b = NetBuilder::new();
    let held = b.subnet_place("Reactor", reactor(1..=6));
    let port = b.port_of::<Radical>(held, "Radicals");
    let molecules = b.place::<Molecule>("Molecules");
    let bond = b
        .transition(
            "Bond",
            (
                TakeArc::new(port).named("port"),
                TakeArc::new(port).named("port_2"),
            ),
            (molecules.named("molecules"),),
            |a: Lent<Radical>, c: Lent<Radical>| (Molecule(a.0, c.0),),
        )
        .id();
    let pair = b
        .transition(
            "Pair Spins",
            (
                TakeArc::new(port).filter(spin("up")).named("port"),
                TakeArc::new(port).filter(spin("down")).named("port_2"),
            ),
            (molecules.named("molecules"),),
            move |a: Lent<Radical>, c: Lent<Radical>| -> Result<(Molecule,), Broken> {
                if failing.load(Ordering::SeqCst) {
                    return Err(Broken);
                }
                Ok((Molecule(a.0, c.0),))
            },
        )
        .id();
    let mut net = b.build().unwrap();
    for transition in [bond, pair] {
        net.switch_off(transition).unwrap();
    }
    fn reactor_of(net: &Net, held: petritype::SubnetRef) -> &Net {
        net.subnet(held.id()).expect("the reactor")
    }

    net.switch_on(bond).unwrap();
    net.fire_and_wait(bond).unwrap();
    net.switch_off(bond).unwrap();
    assert_eq!(values(&net, molecules), [Molecule(1, 2)]);
    assert_eq!(values(&net, port), [3, 4, 5, 6].map(Radical));

    net.switch_on(pair).unwrap();
    fail.store(true, Ordering::SeqCst);
    let before = ids(&net, port);
    failure(net.fire_and_wait(pair).unwrap_err());
    assert_eq!(
        ids(&net, port),
        before,
        "the up radical and the down one back where they were in the port"
    );
    let inside = reactor_of(&net, held);
    let radicals = inside.place_named("Radicals").unwrap();
    assert_eq!(
        inside
            .tokens(radicals)
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        ids(&net, port),
        "one queue, whichever net reads it"
    );
    assert_eq!(found(inside, spin("up")), [before[1], before[3]]);
    assert_eq!(found(inside, spin("down")), [before[0], before[2]]);

    fail.store(false, Ordering::SeqCst);
    net.fire_and_wait(pair).unwrap();
    assert_eq!(values(&net, molecules), [Molecule(1, 2), Molecule(4, 3)]);
    let inside = reactor_of(&net, held);
    assert_eq!(found(inside, spin("up")), [before[3]]);
    assert_eq!(found(inside, spin("down")), [before[2]]);
}

// ----- the ports each arc reaches ------------------------------------------------------

/// A unit, a net a token carries: `Orders In` and `Shots Out`, both ports.
fn unit() -> Net {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders In");
    let shots = b.place::<String>("Shots Out");
    b.port(orders);
    b.port(shots);
    b.build().expect("a unit")
}

/// A field of two units, and `Arm`, which takes both through two take
/// arcs, the first reaching `Orders In` and the second `Shots Out`, writes
/// `first` into the first unit and `second` into the second, and passes
/// each on along an arc of its own, to `Armed` and `Ready`.
fn armoury(first: &'static str, second: &'static str) -> Net {
    let mut b = NetBuilder::new();
    let field = b.place_nested::<Net>("Field");
    let armed = b.place_nested::<Net>("Armed");
    let ready = b.place_nested::<Net>("Ready");
    b.seed(field, [unit(), unit()]);
    b.transition(
        "Arm",
        (
            TakeArc::new(field).reaching(["Orders In"]).named("field"),
            TakeArc::new(field).reaching(["Shots Out"]).named("field_2"),
        ),
        (
            armed.named("armed").passing_on("field"),
            ready.named("ready").passing_on("field_2"),
        ),
        move |a: Lent<Net>, c: Lent<Net>| -> Result<(PassOn<Net>, PassOn<Net>), NetError> {
            for (unit, port) in [(a.net(), first), (c.net(), second)] {
                let place = unit.place_ref::<String>(port).expect("a port");
                unit.put(place, "Go".to_owned())?;
            }
            Ok((a.pass_on(), c.pass_on()))
        },
    );
    b.build().expect("an armoury")
}

/// Each arc's reach is its own: the body writes each unit at the port its
/// own arc names, and is refused at the port the other arc names.
#[test]
fn each_arc_on_a_shared_place_reaches_its_own_ports() {
    let mut net = armoury("Orders In", "Shots Out");
    net.step_one().unwrap().expect("Arm");
    let armed = net.place_named("Armed").unwrap();
    let ready = net.place_named("Ready").unwrap();
    assert_eq!((net.count(armed), net.count(ready)), (1, 1));

    for (first, second) in [("Shots Out", "Shots Out"), ("Orders In", "Orders In")] {
        let mut net = armoury(first, second);
        let Err(NetError::FiringFailed(failed)) = net.step_one() else {
            panic!("refused at a port its arc does not name")
        };
        match failed.error.downcast_ref::<NetError>() {
            Some(NetError::EncapsulatedNet {
                why: EncapsulatedRefusal::Undeclared,
                place,
                ..
            }) => {
                let refused = if first == "Shots Out" { first } else { second };
                assert_eq!(place.as_deref(), Some(refused), "{first}, {second}");
            }
            other => panic!("refused at a port its arc does not name, not {other:?}"),
        }
    }
}

// ----- two output arcs to one place -------------------------------------------------

fn duplicate_output(result: Result<Net, BuildError>) -> (String, String) {
    match result {
        Err(BuildError::DuplicateOutputPlace { transition, place }) => (transition, place),
        other => panic!("a refusal of the second output arc, not {other:?}"),
    }
}

/// Two output arcs from one transition to one place are refused at build,
/// whichever way the body returns. One output arc given a `Vec<T>` puts two
/// tokens there.
#[test]
fn two_output_arcs_to_one_place_are_refused_at_build() {
    #[derive(Outputs)]
    struct Split {
        left: u32,
        right: u32,
    }
    #[derive(Debug, Clone, PartialEq, Routed)]
    struct Leaf(u32);

    let net = |declare: fn(&mut NetBuilder, PlaceRef<u32>, PlaceRef<u32>)| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        declare(&mut b, inbox, out);
        b.build()
    };
    let by_position = net(|b, inbox, out| {
        b.transition(
            "T",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"), out.named("out_2")),
            |n: Lent<u32>| (*n, *n + 1),
        );
    });
    assert_eq!(duplicate_output(by_position), ("T".into(), "Out".into()));
    let by_name = net(|b, inbox, out| {
        b.transition(
            "T",
            (TakeArc::new(inbox).named("inbox"),),
            SplitArcs {
                left: out,
                right: out,
            },
            |n: Lent<u32>| Split {
                left: *n,
                right: *n + 1,
            },
        );
    });
    assert_eq!(duplicate_output(by_name), ("T".into(), "Out".into()));
    let distributed = net(|b, inbox, out| {
        b.transition(
            "T",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"), out.named("out_2")),
            move |n: Lent<u32>| Distribution::new().to(out, n.pass_on()),
        );
    });
    assert_eq!(duplicate_output(distributed), ("T".into(), "Out".into()));

    // A routed body: the second arc is refused before the type it routes
    // is found ambiguous.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let leaves = b.place::<Leaf>("Leaves");
    b.transition(
        "T",
        (TakeArc::new(inbox).named("inbox"),),
        (leaves.named("leaves"), leaves.named("leaves_2")),
        |n: Lent<u32>| Leaf(*n),
    );
    assert_eq!(duplicate_output(b.build()), ("T".into(), "Leaves".into()));

    // A port, through its window, the same.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let held = b.subnet_place("Reactor", reactor([]));
    let port = b.port_of::<Radical>(held, "Radicals");
    b.transition(
        "T",
        (TakeArc::new(inbox).named("inbox"),),
        (port.named("port"), port.named("port_2")),
        |n: Lent<u32>| (Radical(*n), Radical(*n)),
    );
    assert_eq!(duplicate_output(b.build()), ("T".into(), "Radicals".into()));

    let error = net(|b, inbox, out| {
        b.transition(
            "T",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"), out.named("out_2")),
            |n: Lent<u32>| (*n, *n),
        );
    })
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "transition \"T\" has two output arcs to place \"Out\"; a transition has at most one \
         output arc to a place. To put several tokens there, or none, declare a count or a \
         range on one arc"
    );

    // The way to put two tokens in one place: one output arc, given a `Vec`. And two
    // transitions to one place, or one transition to two, stay allowed.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let other = b.place::<u32>("Other");
    let out = b.place::<u32>("Out");
    let also = b.place::<u32>("Also");
    b.seed(inbox, [1]);
    b.seed(other, [5]);
    b.transition(
        "T",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").count(2), also.named("also")),
        |n: Lent<u32>| (vec![*n, *n + 1], *n + 2),
    );
    b.transition(
        "U",
        (TakeArc::new(other).named("other"),),
        (out.named("out").passing_on("other"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let mut net = b.build().unwrap();
    drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    assert_eq!(values(&net, out), [1, 2, 5]);
    assert_eq!(values(&net, also), [3]);
}

// ----- the search and the limits ------------------------------------------------------

/// A taxi: a net whose port `Driver` has room for one, holding `driver`.
fn taxi(driver: &[&str]) -> Net {
    let mut b = NetBuilder::new();
    let place = b.place::<String>("Driver");
    b.port(place);
    b.capacity(place, 1);
    b.seed(place, driver.iter().map(|name| (*name).to_owned()));
    b.build().unwrap()
}

/// The two taxis: `Rank` holds a taxi with room in its `Driver`, then one
/// whose `Driver` is full. `a` takes either; `b` reaches into `Driver` with
/// at most 1, so only the taxi with room fits it. A binding that fits
/// exists whatever the order the arcs are declared in, and the search finds
/// it: a limit that refuses a choice of token sends the search back.
#[test]
fn a_limit_in_a_carried_net_sends_the_search_back_whatever_the_declared_order() {
    for b_first in [false, true] {
        let (with_room, full) = (taxi(&[]), taxi(&["Ann"]));
        let with_room_id = with_room.id();
        let mut b = NetBuilder::new();
        let rank = b.place_nested::<Net>("Rank");
        b.exposed();
        b.seed(rank, [with_room, full]);
        let a = TakeArc::new(rank).named("a");
        let reaching = TakeArc::new(rank)
            .reaching([Reach::new("Driver").at_most(1)])
            .named("b");
        let got = Arc::new(std::sync::Mutex::new(None));
        let t = if b_first {
            let got = Arc::clone(&got);
            b.transition("T", (reaching, a), (), move |b: Lent<Net>, _: Lent<Net>| {
                *got.lock().unwrap() = Some(b.id());
            })
        } else {
            let got = Arc::clone(&got);
            b.transition("T", (a, reaching), (), move |_: Lent<Net>, b: Lent<Net>| {
                *got.lock().unwrap() = Some(b.id());
            })
        }
        .id();
        let mut net = b.build().unwrap();
        assert!(
            net.is_enabled(t),
            "b first: {b_first}: {:?}",
            net.why_held_back(t)
        );
        net.fire_with(t, Launch::WAIT).unwrap();
        let got = *got.lock().unwrap();
        assert_eq!(got, Some(with_room_id), "b first: {b_first}");
    }
}
