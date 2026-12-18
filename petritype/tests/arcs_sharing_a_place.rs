//! Integration tests for several input arcs of one transition on one place
//! (`rules/arcs.md` 10), with the examples of the rules shared with the
//! Python library.
//!
//! Any input arcs may share a place, each with tokens of its own: the
//! transition is enabled only while the place holds enough for every arc.
//! The arcs of a number choose in declaration order, each the first tokens
//! no arc before it chose, and a later arc, a guard or a limit that finds
//! none sends the search back; a reset arc then takes what they leave and
//! a survey arc reads what is left. Two reset arcs or two survey arcs on one
//! place, and arcs that never fit its capacity together, are refused when
//! the net is built. A firing takes all its tokens or none, a failed one
//! puts each back where it stood, with its id, and the events, the read API
//! and the topology name each arc, under the concurrent driver too. Two
//! output arcs of one transition to one place are refused at build.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    ArcInfo, ArcKind, BuildError, Count, Distribution, Does, EncapsulatedRefusal, Event,
    FailureKind, Filter, FiringFailed, FiringId, Guard, InputToken, Inputs, Launch, Lent, Limit,
    Net, NetBuilder, NetError, NotEnabledReason, Outputs, PassOn, PlaceId, PlaceRef, PlacedToken,
    Query, Reach, ReadArc, ResetArc, Routed, SurveyArc, TakeArc, TokenId, TransitionId,
};

mod support;
use support::gate::Gate;
use support::{UNTIMED, Waiting, timeless};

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

// ----- what builds, and what is refused ------------------------------------------------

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

/// Any input arcs of one transition may share a place: a take beside a
/// reset, a read, a survey, in either order, two reads, and takes beside a
/// reset. Two arcs on two places, and three takes on one, build as before.
#[test]
fn any_input_arcs_may_share_a_place() {
    let declared: [Declare; 9] = [
        |b, p| {
            b.transition(
                "T",
                (
                    TakeArc::new(p).named("p"),
                    ResetArc::new(p).at_least(1).named("p_2"),
                ),
                (),
                |_: Lent<u32>, _: Vec<Lent<u32>>| {},
            );
        },
        |b, p| {
            b.transition(
                "T",
                (TakeArc::new(p).named("p"), ResetArc::new(p).named("p_2")),
                (),
                |_: Lent<u32>, _: Vec<Lent<u32>>| {},
            );
        },
        |b, p| {
            b.transition(
                "T",
                (TakeArc::new(p).named("p"), ReadArc::new(p).named("p_2")),
                (),
                |_: Lent<u32>, _: &u32| {},
            );
        },
        |b, p| {
            let arc = ReadArc::new(p).filter(Filter::present("n")).named("p_2");
            b.transition(
                "T",
                (TakeArc::new(p).named("p"), arc),
                (),
                |_: Lent<u32>, _: &u32| {},
            );
        },
        |b, p| {
            b.transition(
                "T",
                (TakeArc::new(p).named("p"), SurveyArc::new(p).named("p_2")),
                (),
                |_: Lent<u32>, _: Vec<&u32>| {},
            );
        },
        |b, p| {
            b.transition(
                "T",
                (ReadArc::new(p).named("p"), TakeArc::new(p).named("p_2")),
                (),
                |_: &u32, _: Lent<u32>| {},
            );
        },
        |b, p| {
            b.transition(
                "T",
                (ReadArc::new(p).named("p"), ReadArc::new(p).named("p_2")),
                (),
                |_: &u32, _: &u32| {},
            );
        },
        |b, p| {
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
        },
        |b, p| {
            let q = b.place::<u32>("Q");
            b.transition(
                "T",
                (TakeArc::new(p).named("p"), ReadArc::new(q).named("q")),
                (),
                |_: Lent<u32>, _: &u32| {},
            );
        },
    ];
    for (at, declare) in declared.into_iter().enumerate() {
        if let Err(error) = built(declare) {
            panic!("declaration {at} builds, not {error}");
        }
    }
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

/// Two reset arcs, or two survey arcs, of one transition on one place are
/// refused when the net is built, whatever stands between them; a reset
/// and a survey beside a take build.
#[test]
fn two_resets_or_two_surveys_on_one_place_are_refused_at_build() {
    assert_eq!(
        refused_as(|b, p| {
            b.transition(
                "T",
                (
                    ResetArc::new(p).named("p"),
                    ResetArc::new(p).at_least(1).named("p_2"),
                ),
                (),
                |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>| {},
            );
        }),
        RESET
    );
    assert_eq!(
        refused_as(|b, p| {
            b.transition(
                "T",
                (
                    SurveyArc::new(p).named("p"),
                    TakeArc::new(p).named("p_2"),
                    SurveyArc::new(p).at_least(1).named("p_3"),
                ),
                (),
                |_: Vec<&u32>, _: Lent<u32>, _: Vec<&u32>| {},
            );
        }),
        SURVEY
    );
    let error = built(|b, p| {
        b.transition(
            "T",
            (
                ResetArc::new(p).at_least(1).named("p"),
                ResetArc::new(p).named("p_2"),
            ),
            (),
            |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>| {},
        );
    })
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "transition \"T\" reads place \"P\" through two ResetArcs; a transition has at most one \
         ResetArc and one SurveyArc on a place"
    );
    assert_eq!(
        refused_as(|b, p| {
            b.transition(
                "T",
                (
                    ResetArc::new(p).at_least(1).named("p"),
                    ResetArc::new(p).named("p_2"),
                ),
                (),
                |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>| {},
            );
        }),
        RESET_AT_LEAST_1,
        "the first of the two"
    );
    built(|b, p| {
        b.transition(
            "T",
            (
                SurveyArc::new(p).named("p"),
                TakeArc::new(p).named("p_2"),
                ResetArc::new(p).named("p_3"),
            ),
            (),
            |_: Vec<&u32>, _: Lent<u32>, _: Vec<Lent<u32>>| {},
        );
    })
    .unwrap();
}

/// A take of 1 and a read of 2 on a place with a capacity of 2 are refused
/// when the net is built, whichever is declared first: the place never
/// holds the 3 they need together. With a capacity of 3 it builds.
#[test]
fn a_take_and_a_read_that_never_fit_their_place_together_are_refused() {
    fn build(capacity: u32, read_first: bool) -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        b.capacity(p, capacity);
        let take = TakeArc::new(p).named("k");
        let read = ReadArc::new(p).list_of(2).named("r");
        if read_first {
            b.transition("T", (read, take), (), |_: Vec<&u32>, _: Lent<u32>| {});
        } else {
            b.transition("T", (take, read), (), |_: Lent<u32>, _: Vec<&u32>| {});
        }
        b.build()
    }
    match build(2, false) {
        Err(error @ BuildError::InvalidCount { .. }) => assert_eq!(
            error.to_string(),
            "arc \"r\" of transition \"T\" has a weight of 2: together with arc \"k\" (takes 1) \
             the transition takes 1 from place \"P\" and needs 2 left there to read, but the \
             place has a capacity of 2, so it never holds 3, and the transition could never be \
             enabled"
        ),
        other => panic!("a refused count, not {other:?}"),
    }
    match build(2, true) {
        Err(BuildError::InvalidCount { arc, count, .. }) => {
            assert_eq!((arc.as_str(), count), ("k", 1))
        }
        other => panic!("a refused count, not {other:?}"),
    }
    build(3, false).unwrap();
    build(3, true).unwrap();
}

// ----- arcs of a number and arcs of all on one place -----------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Staff {
    name: &'static str,
    senior: bool,
}

/// `Review` reads a senior and anyone else from `Staff`, whichever arc is
/// declared first: each arc its own token, the search going back where the
/// first arc took the only senior. Both stay in their place, ids kept.
#[test]
fn two_read_arcs_on_one_place_each_read_a_token_of_their_own() {
    for senior_first in [true, false] {
        let mut b = NetBuilder::new();
        let staff = b.place::<Staff>("Staff");
        let reviews = b.place::<(&'static str, &'static str)>("Reviews");
        b.key(staff, "senior", |s: &Staff| s.senior);
        b.seed(
            staff,
            [
                Staff {
                    name: "Ada",
                    senior: true,
                },
                Staff {
                    name: "Bo",
                    senior: false,
                },
            ],
        );
        let senior = ReadArc::new(staff)
            .filter(Filter::equal("senior", true))
            .named("senior");
        let other = ReadArc::new(staff).named("other");
        let review = if senior_first {
            b.transition(
                "Review",
                (senior, other),
                (reviews.named("reviews"),),
                |s: &Staff, o: &Staff| ((s.name, o.name),),
            )
        } else {
            b.transition(
                "Review",
                (other, senior),
                (reviews.named("reviews"),),
                |o: &Staff, s: &Staff| ((s.name, o.name),),
            )
        }
        .id();
        let mut net = b.build().unwrap();
        let before = ids(&net, staff);
        net.fire_and_wait(review).unwrap();
        assert_eq!(
            values(&net, reviews),
            [("Ada", "Bo")],
            "senior first: {senior_first}"
        );
        assert_eq!(ids(&net, staff), before, "both read where they stand");
    }
}

/// `Compare` takes one order from `Queue` and surveys `Queue`, the survey
/// declared first: the take chooses first, and the survey reads what it
/// leaves. A guard that refuses `A` moves the take to `B`, and the survey
/// reads `A` and `C`.
#[test]
fn a_survey_beside_a_take_reads_what_the_take_leaves() {
    for refuse_a in [false, true] {
        let mut b = NetBuilder::new();
        let queue = b.place::<&'static str>("Queue");
        let seen = b.place::<(&'static str, Vec<&'static str>)>("Seen");
        b.seed(queue, ["A", "B", "C"]);
        let compare = b
            .transition(
                "Compare",
                (
                    SurveyArc::new(queue).named("all"),
                    TakeArc::new(queue).named("order"),
                ),
                (seen.named("seen"),),
                |all: Vec<&&'static str>, order: Lent<&'static str>| {
                    ((*order, all.into_iter().copied().collect()),)
                },
            )
            .guard(Guard::function(
                "not_a",
                ("order",),
                move |order: &&'static str| !refuse_a || *order != "A",
            ))
            .id();
        let mut net = b.build().unwrap();
        net.fire_and_wait(compare).unwrap();
        let expected = if refuse_a {
            ("B", vec!["A", "C"])
        } else {
            ("A", vec!["B", "C"])
        };
        assert_eq!(values(&net, seen), [expected]);
        assert_eq!(values(&net, queue).len(), 2, "only the take's token left");
    }
}

/// A take of 1 and a reset on one place of `[1, 2, 3]`, in either order:
/// the take has the oldest token and the reset the rest. Where the body
/// fails the place is `[1, 2, 3]` again, the same ids in the same order.
#[test]
fn a_reset_beside_a_take_takes_what_the_take_leaves_and_a_failure_puts_all_back() {
    for (reset_first, fail) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        let out = b.place::<(u32, Vec<u32>)>("Out");
        b.seed(p, [1, 2, 3]);
        let body = move |one: u32, rest: Vec<u32>| -> Result<((u32, Vec<u32>),), Broken> {
            if fail {
                Err(Broken)
            } else {
                Ok(((one, rest),))
            }
        };
        let t = if reset_first {
            b.transition(
                "T",
                (ResetArc::new(p).named("rest"), TakeArc::new(p).named("one")),
                (out.named("out"),),
                move |rest: Vec<Lent<u32>>, one: Lent<u32>| {
                    body(*one, rest.iter().map(|n| **n).collect())
                },
            )
        } else {
            b.transition(
                "T",
                (TakeArc::new(p).named("one"), ResetArc::new(p).named("rest")),
                (out.named("out"),),
                move |one: Lent<u32>, rest: Vec<Lent<u32>>| {
                    body(*one, rest.iter().map(|n| **n).collect())
                },
            )
        }
        .id();
        let mut net = b.build().unwrap();
        let before = ids(&net, p);
        let fired = net.fire_and_wait(t);
        if fail {
            failure(fired.unwrap_err());
            assert_eq!(ids(&net, p), before, "every token back, ids kept, in order");
            assert_eq!(values(&net, p), [1, 2, 3]);
        } else {
            fired.unwrap();
            assert_eq!(
                values(&net, out),
                [(1, vec![2, 3])],
                "reset first: {reset_first}"
            );
            assert!(values(&net, p).is_empty());
        }
    }
}

/// `Sort` on `Shelf` `[1, 2, 3]` resets the odd tokens and surveys every
/// other, in either order declared: the reset before the survey.
#[test]
fn a_reset_chooses_before_a_survey_on_its_place() {
    for reset_first in [true, false] {
        let mut b = NetBuilder::new();
        let shelf = b.place::<u32>("Shelf");
        let out = b.place::<(Vec<u32>, Vec<u32>)>("Out");
        b.seed(shelf, [1, 2, 3]);
        let odd = || ResetArc::new(shelf).filter(Filter::function("odd", |n: &u32| n % 2 == 1));
        let t = if reset_first {
            b.transition(
                "Sort",
                (odd().named("odd"), SurveyArc::new(shelf).named("any")),
                (out.named("out"),),
                |odd: Vec<Lent<u32>>, any: Vec<&u32>| {
                    ((
                        odd.iter().map(|n| **n).collect(),
                        any.into_iter().copied().collect(),
                    ),)
                },
            )
        } else {
            b.transition(
                "Sort",
                (SurveyArc::new(shelf).named("any"), odd().named("odd")),
                (out.named("out"),),
                |any: Vec<&u32>, odd: Vec<Lent<u32>>| {
                    ((
                        odd.iter().map(|n| **n).collect(),
                        any.into_iter().copied().collect(),
                    ),)
                },
            )
        }
        .id();
        let mut net = b.build().unwrap();
        net.fire_and_wait(t).unwrap();
        assert_eq!(
            values(&net, out),
            [(vec![1, 3], vec![2])],
            "reset first: {reset_first}"
        );
        assert_eq!(values(&net, shelf), [2]);
    }
}

/// A place with a minimum of 2 and five tokens, a take of 1 and a reset:
/// the reset takes 2, the place keeps its 2, and the firing tells that the
/// minimum left 2 behind. With a least of 3 the reset is held back, and the
/// refusal counts the take beside it.
#[test]
fn a_reset_beside_a_take_keeps_the_minimum_after_both() {
    let build = |least: u32| {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        let out = b.place::<(u32, Vec<u32>)>("Out");
        b.minimum(p, 2);
        b.seed(p, [1, 2, 3, 4, 5]);
        let t = b
            .transition(
                "T",
                (
                    TakeArc::new(p).named("one"),
                    ResetArc::new(p).at_least(least).named("rest"),
                ),
                (out.named("out"),),
                |one: Lent<u32>, rest: Vec<Lent<u32>>| ((*one, rest.iter().map(|n| **n).collect()),),
            )
            .id();
        (b.build().unwrap(), p, out, t)
    };
    let (mut net, p, out, t) = build(0);
    net.record_events(true);
    net.fire_and_wait(t).unwrap();
    assert_eq!(values(&net, out), [(1, vec![2, 3])]);
    assert_eq!(values(&net, p), [4, 5]);
    let left = net
        .drain_events()
        .find_map(|event| match event {
            Event::Launched { left_behind, .. } => Some(left_behind),
            _ => None,
        })
        .expect("launched");
    assert_eq!(left.len(), 1);
    assert_eq!(
        (left[0].arc.as_str(), left[0].left, left[0].limit),
        ("rest", 2, Limit::Minimum)
    );

    let (net, p, _, t) = build(3);
    assert!(!net.is_enabled(t));
    assert_eq!(
        net.why_held_back(t),
        Some(NotEnabledReason::KeepsMinimum {
            arc: "rest".into(),
            place: p.id(),
            name: "P".into(),
            minimum: 2,
            present: 5,
            taking: 4,
        })
    );
}

/// A take beside a reset declared before it keeps its place's minimum: of
/// two tokens with a minimum of 2, the take may not take one, and the
/// refusal names it.
#[test]
fn a_take_after_a_reset_on_its_place_keeps_the_minimum() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.minimum(p, 2);
    b.seed(p, [1, 2]);
    let t = b
        .transition(
            "T",
            (ResetArc::new(p).named("rest"), TakeArc::new(p).named("one")),
            (),
            |_: Vec<Lent<u32>>, _: Lent<u32>| {},
        )
        .id();
    let net = b.build().unwrap();
    assert!(!net.is_enabled(t));
    assert_eq!(
        net.why_held_back(t),
        Some(NotEnabledReason::KeepsMinimum {
            arc: "one".into(),
            place: p.id(),
            name: "P".into(),
            minimum: 2,
            present: 2,
            taking: 1,
        })
    );
}

/// Read `r` then take `k` on `[2, 1]`, where a reserved firing reads token
/// 1: `k` passes over it, so the search goes back, and the firing reads 1
/// and takes 2.
#[test]
fn a_read_beside_a_take_reads_the_token_another_firing_reads() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let out = b.place::<(u32, u32)>("Out");
    b.key(p, "n", |n: &u32| i64::from(*n));
    b.seed(p, [2, 1]);
    let holds = b
        .transition(
            "Holds",
            (ReadArc::new(p).filter(Filter::equal("n", 1)).named("one"),),
            (),
            |_: &u32| {},
        )
        .waits_for_launch()
        .id();
    let t = b
        .transition(
            "T",
            (ReadArc::new(p).named("r"), TakeArc::new(p).named("k")),
            (out.named("out"),),
            |r: &u32, k: Lent<u32>| ((*r, *k),),
        )
        .id();
    let mut net = b.build().unwrap();
    let _reserved = net.fire(holds).unwrap().expect("reserved");
    net.fire_and_wait(t).unwrap();
    assert_eq!(values(&net, out), [(1, 2)]);
    assert_eq!(values(&net, p), [1]);
}

/// A reset arc waits only for the tokens it would take once the arcs of a
/// number beside it chose. Of `[1, 2]`, with token 1 read by a reserved
/// firing: a read and a reset fire, the read reading 1 and the reset taking
/// 2; a take and a reset cannot launch, since the take passes over 1 and
/// the reset would take it.
#[test]
fn a_reset_beside_other_arcs_waits_for_the_tokens_it_would_take() {
    for read in [true, false] {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        let out = b.place::<(u32, Vec<u32>)>("Out");
        b.key(p, "n", |n: &u32| i64::from(*n));
        b.seed(p, [1, 2]);
        let holds = b
            .transition(
                "Holds",
                (ReadArc::new(p).filter(Filter::equal("n", 1)).named("one"),),
                (),
                |_: &u32| {},
            )
            .waits_for_launch()
            .id();
        let rest = ResetArc::new(p).named("rest");
        let t = if read {
            b.transition(
                "T",
                (ReadArc::new(p).named("r"), rest),
                (out.named("out"),),
                |r: &u32, rest: Vec<Lent<u32>>| ((*r, rest.iter().map(|n| **n).collect()),),
            )
        } else {
            b.transition(
                "T",
                (TakeArc::new(p).named("k"), rest),
                (out.named("out"),),
                |k: Lent<u32>, rest: Vec<Lent<u32>>| ((*k, rest.iter().map(|n| **n).collect()),),
            )
        }
        .id();
        let mut net = b.build().unwrap();
        let _reserved = net.fire(holds).unwrap().expect("reserved");
        assert!(net.is_enabled(t));
        if read {
            net.fire_and_wait(t).unwrap();
            assert_eq!(values(&net, out), [(1, vec![2])]);
            assert_eq!(values(&net, p), [1]);
        } else {
            assert_eq!(net.enabling_degree(t), 0, "waiting for a free token");
            assert!(net.fire_and_wait(t).is_err());
            assert_eq!(values(&net, p), [1, 2]);
        }
    }
}

/// `Pack`, a batch, takes 1 each time from `Shelf` of 5 and surveys it with
/// `at least 2`: the survey reads what every time leaves, so its least
/// holds the times to 3, and it hands the 2 left.
#[test]
fn a_survey_beside_a_batch_take_reads_what_every_time_leaves() {
    let handed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    b.seed(shelf, [1, 2, 3, 4, 5]);
    let into = Arc::clone(&handed);
    let pack = b
        .transition(
            "Pack",
            (
                TakeArc::new(shelf).list_of(1).named("item"),
                SurveyArc::new(shelf).at_least(2).named("left"),
            ),
            (),
            move |items: Vec<Lent<u32>>, left: Vec<&u32>| {
                into.lock().unwrap().push((
                    items.iter().map(|n| **n).collect::<Vec<_>>(),
                    left.into_iter().copied().collect::<Vec<_>>(),
                ));
            },
        )
        .batch()
        .id();
    let mut net = b.build().unwrap();
    net.fire_and_wait(pack).unwrap();
    let handed = handed.lock().unwrap().clone();
    assert_eq!(handed, [(vec![1, 2, 3], vec![4, 5])]);
    assert_eq!(values(&net, shelf), [4, 5]);
    assert!(
        !net.is_enabled(pack),
        "the survey's least is not left once more is taken"
    );
}

/// A batch that takes 1 each time and reads 1 on one place of 3: the read
/// token is the first time's, and no time takes it, so the times are 2.
#[test]
fn a_read_beside_a_batch_take_is_never_taken() {
    for read_first in [false, true] {
        let handed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let into = Arc::clone(&handed);
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        b.seed(p, [1, 2, 3]);
        let t = if read_first {
            b.transition(
                "T",
                (
                    ReadArc::new(p).named("look"),
                    TakeArc::new(p).list_of(1).named("item"),
                ),
                (),
                move |look: &u32, items: Vec<Lent<u32>>| {
                    into.lock()
                        .unwrap()
                        .push((items.iter().map(|n| **n).collect::<Vec<_>>(), *look));
                },
            )
        } else {
            b.transition(
                "T",
                (
                    TakeArc::new(p).list_of(1).named("item"),
                    ReadArc::new(p).named("look"),
                ),
                (),
                move |items: Vec<Lent<u32>>, look: &u32| {
                    into.lock()
                        .unwrap()
                        .push((items.iter().map(|n| **n).collect::<Vec<_>>(), *look));
                },
            )
        }
        .batch()
        .id();
        let mut net = b.build().unwrap();
        net.fire_and_wait(t).unwrap();
        let expected = if read_first {
            (vec![2, 3], 1)
        } else {
            (vec![1, 3], 2)
        };
        let read = expected.1;
        let handed = handed.lock().unwrap().clone();
        assert_eq!(handed, [expected], "read first: {read_first}");
        assert_eq!(values(&net, p), [read], "the read token stays");
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Player {
    name: &'static str,
    rank: u32,
}

/// `Match` takes two players of one rank from `Lobby` through `same_key`:
/// a token is never its own partner, so `Ann` pairs with `Cy`, not with
/// herself, and `Ben`, the only one of his rank, waits.
#[test]
fn same_key_pairs_two_arcs_on_one_place_and_a_token_is_never_its_own_partner() {
    let mut b = NetBuilder::new();
    let lobby = b.place::<Player>("Lobby");
    let games = b.place::<(&'static str, &'static str)>("Games");
    b.key(lobby, "rank", |p: &Player| i64::from(p.rank));
    b.seed(
        lobby,
        [
            Player {
                name: "Ann",
                rank: 3,
            },
            Player {
                name: "Ben",
                rank: 5,
            },
            Player {
                name: "Cy",
                rank: 3,
            },
        ],
    );
    let play = b
        .transition(
            "Match",
            (
                TakeArc::new(lobby).named("a"),
                TakeArc::new(lobby).named("b"),
            ),
            (games.named("games"),),
            |a: Lent<Player>, c: Lent<Player>| ((a.name, c.name),),
        )
        .guard(Guard::same_key(("a", "rank"), ("b", "rank")))
        .id();
    let mut net = b.build().unwrap();
    net.fire_and_wait(play).unwrap();
    assert_eq!(values(&net, games), [("Ann", "Cy")]);
    assert!(!net.is_enabled(play), "Ben has no partner but himself");
    assert!(found(&net, Filter::equal("rank", 3)).is_empty());
    assert_eq!(found(&net, Filter::equal("rank", 5)).len(), 1);
}

/// A `same_key` arc on a place another arc takes from: the pair is found
/// past the token the other arc chose, whichever place is shared.
#[test]
fn a_same_key_pairs_past_what_another_arc_on_its_place_chose() {
    let done = |net: &Net| {
        let done = net
            .place_ref::<(&'static str, &'static str)>("Done")
            .unwrap();
        values(net, done)
    };
    // `orders_2` takes the second order; the pair is the first order and
    // its unit.
    let mut net = depot(|b, orders, units, _| {
        let done = b.place::<(&'static str, &'static str)>("Done");
        b.transition(
            "T",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(orders).named("orders_2"),
                TakeArc::new(units).named("units"),
            ),
            (done.named("done"),),
            |o: Lent<Order>, _: Lent<Order>, u: Lent<Unit>| ((o.0, u.0),),
        )
        .guard(named_by("orders", "units"));
    })
    .unwrap();
    net.step_one().unwrap().expect("T");
    assert_eq!(done(&net), [("Ben", "Ben")]);

    // `units` takes the first unit with a name, and `units_2`, paired, the
    // unit the order names, past it.
    let mut net = depot(|b, orders, units, _| {
        let done = b.place::<(&'static str, &'static str)>("Done");
        b.transition(
            "T",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(units)
                    .filter(Filter::present("name"))
                    .named("units"),
                TakeArc::new(units).named("units_2"),
            ),
            (done.named("done"),),
            |o: Lent<Order>, _: Lent<Unit>, u: Lent<Unit>| ((o.0, u.0),),
        )
        .guard(named_by("orders", "units_2"));
    })
    .unwrap();
    net.step_one().unwrap().expect("T");
    assert_eq!(done(&net), [("Ben", "Ben")]);
    assert!(
        found(&net, Filter::present("name")).is_empty(),
        "both units taken"
    );
    assert_eq!(found(&net, Filter::equal("unit", "Ada")).len(), 1);
}

/// The enabling degree where a take and a read share a place: `t` takes a
/// token keyed `x`, `r` reads any other. Of `A` and `B` keyed `x` and `C`,
/// a firing takes `A` and reads `B`; `B` is then in use to a take, so no
/// second firing can take it, and the degree is 1 though auto-concurrency
/// is 2. Launching shows it: once one firing is reserved, no second can be.
#[test]
fn the_enabling_degree_counts_what_a_firing_reads_as_in_use_to_a_take() {
    let mut b = NetBuilder::new();
    let p = b.place::<(&'static str, &'static str)>("P");
    b.key(p, "k", |t: &(&'static str, &'static str)| t.1);
    b.seed(p, [("A", "x"), ("B", "x"), ("C", "y")]);
    let t = b
        .transition(
            "T",
            (
                TakeArc::new(p).filter(Filter::equal("k", "x")).named("t"),
                ReadArc::new(p).named("r"),
            ),
            (),
            |_: Lent<(&'static str, &'static str)>, _: &(&'static str, &'static str)| {},
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.enabling_degree(t), 1);
    let _first = net.fire(t).unwrap().expect("reserved");
    assert_eq!(net.enabling_degree(t), 0);
    assert!(
        net.fire(t).is_err() || net.fire(t).unwrap().is_none(),
        "no second firing launches"
    );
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

/// Minimum 1 bounds the reset arc `r` to the oldest even token the arcs of
/// a number leave, and a reserved firing reads token 2, so it is in use to
/// an arc that takes. With `b` = 0, or `a` taking 0, the reset arc's one
/// token is 2 and it would wait; the search goes back until `b` = 4 and
/// `a` = 1 leave it 0.
#[test]
fn the_search_goes_back_to_an_arc_whose_token_would_spare_a_reset_arc_the_token_in_use() {
    let even = || Filter::function("even", |n: &u32| n % 2 == 0);
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let seen = b.place::<(u32, u32, Vec<u32>)>("Seen");
    b.key(p, "n", |n: &u32| i64::from(*n));
    b.minimum(p, 1);
    b.seed(p, [0, 2, 1, 4]);
    let hold = b
        .transition(
            "Hold",
            (ReadArc::new(p).filter(Filter::equal("n", 2)).named("two"),),
            (),
            |_: &u32| {},
        )
        .waits_for_launch()
        .id();
    let t = b
        .transition(
            "T",
            (
                TakeArc::new(p).filter(even()).named("b"),
                TakeArc::new(p).named("a"),
                ResetArc::new(p).filter(even()).named("r"),
            ),
            (seen.named("seen"),),
            |b: Lent<u32>, a: Lent<u32>, r: Vec<Lent<u32>>| {
                ((*b, *a, r.iter().map(|n| **n).collect()),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let _reserved = net.fire(hold).unwrap().expect("reserved");
    assert!(net.is_enabled(t), "{:?}", net.why_held_back(t));
    assert_eq!(net.enabling_degree(t), 1);
    net.fire_and_wait(t).unwrap();
    assert_eq!(values(&net, seen), [(4, 1, vec![0])]);
    assert_eq!(values(&net, p), [2]);
}
