//! Integration tests for `same_key`, the guard that pairs two input arcs
//! of a transition by a key each place declares: "the unit this order
//! names".
//!
//! The arc declared earlier offers its tokens oldest first, and the later
//! one is looked up through the key index by the value of the earlier
//! one's token: the firing takes the oldest token that has a match, with
//! the oldest match for it, and every other token stays where it is with
//! its id. What is tested here is that rule (takes, a read, the token
//! passed over, several arcs paired with one, an arc with a filter of its
//! own, the kinds of arc, the restore), `same_key` beside filters and a
//! designer's guard, the build checks, ports, the read API and the
//! serialised form, a wiring, and that the pairing through the index
//! agrees with a scan of the places.

use std::num::NonZeroUsize;

use petritype::{
    ArcKey, ArcKind, BuildError, Count, Does, Event, FailureKind, Filter, FiringId, Guard,
    GuardInfo, GuardRefusal, InhibitorArc, InputToken, Launch, Lent, Net, NetBuilder, PassOn,
    PlaceId, PlaceRef, PlacedToken, ReadArc, ResetArc, SurveyArc, TakeArc, TokenId, TransitionId,
};

use crate::support;
use support::gate::Gate;
use support::{UNTIMED, Waiting, timeless};

/// Room for every transition function a test here holds in flight at once:
/// no test here is about the thread limit.
const ROOM: Launch = Launch {
    threads: NonZeroUsize::new(8),
    wait: false,
};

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

/// The two events of a net's first firing, which landed.
fn first_firing(
    transition: TransitionId,
    tokens: Vec<InputToken>,
    produced: Vec<PlacedToken>,
) -> [Event; 2] {
    let firing = FiringId::new(1);
    [
        Event::Launched {
            firing,
            transition,
            launched_at: UNTIMED,
            tokens: Some(tokens),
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
            transition,
            produced,
            note: None,
            amounts: vec![],
        },
    ]
}

/// A take arc of one token.
const TAKE: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::One,
};

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Order {
    item: String,
    unit: String,
    depot: String,
}

fn order(item: &str, unit: &str) -> Order {
    Order {
        item: item.to_owned(),
        unit: unit.to_owned(),
        depot: "North".to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Unit {
    name: String,
    kind: String,
    orders: u32,
}

fn unit(name: &str, kind: &str) -> Unit {
    Unit {
        name: name.to_owned(),
        kind: kind.to_owned(),
        orders: 0,
    }
}

#[derive(Debug)]
struct Empty(String);

impl std::fmt::Display for Empty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} has nothing to carry", self.0)
    }
}

impl std::error::Error for Empty {}

/// `Orders` keyed by `unit`, `depot` and `item`; `Units` and `Depots` by
/// `name` and `kind`; `Done` and `Out`, without keys. Orders and units
/// arrive from outside, at `Orders` and `Units`, its ports.
struct Depot {
    b: NetBuilder,
    orders: PlaceRef<Order>,
    units: PlaceRef<Unit>,
    depots: PlaceRef<Unit>,
    done: PlaceRef<Order>,
    out: PlaceRef<Unit>,
}

fn depot(orders: &[Order], units: &[Unit]) -> Depot {
    let mut b = NetBuilder::new();
    let orders_place = b.place::<Order>("Orders");
    let units_place = b.place::<Unit>("Units");
    let depots = b.place::<Unit>("Depots");
    let done = b.place::<Order>("Done");
    let out = b.place::<Unit>("Out");
    b.key(orders_place, "unit", |o: &Order| o.unit.clone());
    b.key(orders_place, "depot", |o: &Order| o.depot.clone());
    b.key(orders_place, "item", |o: &Order| o.item.clone());
    for place in [units_place, depots] {
        b.key(place, "name", |u: &Unit| u.name.clone());
        b.key(place, "kind", |u: &Unit| u.kind.clone());
    }
    b.port(orders_place);
    b.port(units_place);
    b.seed(orders_place, orders.iter().cloned());
    b.seed(units_place, units.iter().cloned());
    Depot {
        b,
        orders: orders_place,
        units: units_place,
        depots,
        done,
        out,
    }
}

/// The unit an order names: `same_key` from the arc `order` to the arc
/// `unit`.
fn named_by(order: &str, unit: &str) -> Guard {
    Guard::same_key((order.to_owned(), "unit"), (unit.to_owned(), "name"))
}

fn ids<T: 'static>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

fn items(net: &Net, place: PlaceRef<Order>) -> Vec<String> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<Order>(place.id(), id).unwrap().item.clone())
        .collect()
}

fn units(net: &Net, place: PlaceRef<Unit>) -> Vec<(String, u32)> {
    net.tokens(place.id())
        .map(|(id, _)| {
            let unit = net.token::<Unit>(place.id(), id).unwrap();
            (unit.name.clone(), unit.orders)
        })
        .collect()
}

/// The unit `unit` with one order more: a new token.
fn loaded(unit: &Unit) -> Unit {
    Unit {
        orders: unit.orders + 1,
        ..unit.clone()
    }
}

/// `Load`: an order, and the unit it names, which carries one order more:
/// the unit is taken and a new one put back, the newest in its place.
fn load(d: &mut Depot) -> petritype::TransitionId {
    d.b.transition(
        "Load",
        (
            TakeArc::new(d.orders).named("orders"),
            TakeArc::new(d.units).named("units"),
        ),
        (
            d.done.named("done").passing_on("orders"),
            d.units.named("units"),
        ),
        |order: Lent<Order>, unit: Lent<Unit>| (order.pass_on(), loaded(&unit)),
    )
    .guard(named_by("orders", "units"))
    .id()
}

// ----- which pair fires --------------------------------------------------------

/// The oldest order that has its unit is paired with that unit; an order
/// whose unit is not there waits where it is, with its id, and does not
/// hold back the orders behind it.
#[test]
fn the_oldest_order_that_has_its_unit_is_paired_with_it() {
    let mut d = depot(
        &[
            order("Lamp", "Cleo"),
            order("Book", "Ben"),
            order("Kite", "Ada"),
        ],
        &[unit("Ada", "Van"), unit("Ben", "Bike")],
    );
    let load = load(&mut d);
    let Depot {
        b,
        orders,
        units: unit_place,
        done,
        ..
    } = d;
    let mut net = b.build().unwrap();
    net.record_events(true);
    let order_ids = ids(&net, orders);
    let unit_ids = ids(&net, unit_place);
    net.drain_events().for_each(drop);

    assert!(
        net.transition_status(load).unwrap().enabled,
        "the book has its unit, behind the lamp"
    );
    assert_eq!(net.step_one().unwrap(), Some(load));
    assert_eq!(items(&net, done), ["Book"]);
    assert_eq!(
        units(&net, unit_place),
        [("Ada".into(), 0), ("Ben".into(), 1)]
    );
    // Ada keeps her place and id; Ben, loaded, is a new token, the newest.
    let ben = ids(&net, unit_place)[1];
    assert_eq!(ids(&net, unit_place), [unit_ids[0], ben]);
    assert_ne!(ben, unit_ids[1]);
    assert_eq!(
        ids(&net, orders),
        [order_ids[0], order_ids[2]],
        "the lamp waits"
    );
    let events: Vec<Event> = timeless(net.drain_events());
    let produced = ids(&net, done)[0];
    assert_eq!(
        events,
        first_firing(
            load,
            vec![
                take(0, orders.id(), order_ids[1]),
                take(1, unit_place.id(), unit_ids[1]),
            ],
            vec![
                placed(0, done.id(), produced),
                placed(1, unit_place.id(), ben)
            ],
        )
    );

    assert_eq!(net.step_one().unwrap(), Some(load), "the kite, for Ada");
    assert_eq!(
        units(&net, unit_place),
        [("Ben".into(), 1), ("Ada".into(), 1)],
        "Ada, loaded, behind Ben"
    );
    assert_eq!(net.step_one().unwrap(), None, "the lamp has no unit");
    assert_eq!(
        ids(&net, orders),
        [order_ids[0]],
        "still there, with its id"
    );

    net.put(unit_place, unit("Cleo", "Van"));
    assert_eq!(net.step_one().unwrap(), Some(load), "now it has one");
    assert_eq!(items(&net, done), ["Book", "Kite", "Lamp"]);
}

/// The take form: the unit a call names is taken from between the others,
/// which keep their places and ids, and the firing consumes both.
#[test]
fn the_take_form_takes_the_named_unit_from_the_middle() {
    let mut d = depot(
        &[order("Call", "Ben")],
        &[unit("Ada", "Van"), unit("Ben", "Bike"), unit("Dot", "Van")],
    );
    let dispatch =
        d.b.transition(
            "Dispatch",
            (
                TakeArc::new(d.orders).named("orders"),
                TakeArc::new(d.units).named("units"),
            ),
            (d.out.named("out").passing_on("units"),),
            |_: Lent<Order>, unit: Lent<Unit>| (unit.pass_on(),),
        )
        .guard(named_by("orders", "units"))
        .id();
    let Depot {
        b,
        orders,
        units: unit_place,
        out,
        ..
    } = d;
    let mut net = b.build().unwrap();
    net.record_events(true);
    let call = ids(&net, orders)[0];
    let unit_ids = ids(&net, unit_place);
    net.drain_events().for_each(drop);

    net.fire_and_wait(dispatch).unwrap();
    assert_eq!(units(&net, out), [("Ben".into(), 0)]);
    assert_eq!(ids(&net, unit_place), [unit_ids[0], unit_ids[2]]);
    let produced = ids(&net, out)[0];
    assert_eq!(
        timeless(net.drain_events()),
        first_firing(
            dispatch,
            vec![
                take(0, orders.id(), call),
                take(1, unit_place.id(), unit_ids[1]),
            ],
            vec![placed(0, out.id(), produced)],
        )
    );
    assert!(
        !net.transition_status(dispatch).unwrap().enabled,
        "no call left"
    );
}

/// Two arcs paired with one: its token must have a match in each, and the
/// first that does is the one taken.
#[test]
fn two_arcs_paired_with_one_need_a_match_each() {
    let mut d = depot(
        &[
            Order {
                depot: "East".into(),
                ..order("Lamp", "Ada")
            },
            Order {
                depot: "South".into(),
                ..order("Book", "Ben")
            },
        ],
        &[unit("Ada", "Van"), unit("Ben", "Bike")],
    );
    d.b.seed(d.depots, [unit("South", "Depot"), unit("North", "Depot")]);
    let both =
        d.b.transition(
            "Both",
            (
                TakeArc::new(d.orders).named("orders"),
                TakeArc::new(d.units).named("units"),
                TakeArc::new(d.depots).named("depots"),
            ),
            (
                d.done.named("done").passing_on("orders"),
                d.units.named("units"),
            ),
            |order: Lent<Order>, unit: Lent<Unit>, _depot: Lent<Unit>| {
                (order.pass_on(), loaded(&unit))
            },
        )
        .guard(Guard::all_of([
            named_by("orders", "units"),
            Guard::same_key(("orders", "depot"), ("depots", "name")),
        ]))
        .id();
    let Depot {
        b,
        orders,
        units: unit_place,
        depots,
        done,
        ..
    } = d;
    let mut net = b.build().unwrap();
    let depot_ids = ids(&net, depots);

    net.fire_and_wait(both).unwrap();
    assert_eq!(
        items(&net, done),
        ["Book"],
        "the lamp's depot, East, is not there"
    );
    assert_eq!(
        units(&net, unit_place),
        [("Ada".into(), 0), ("Ben".into(), 1)]
    );
    assert_eq!(
        ids(&net, depots),
        [depot_ids[1]],
        "South went with the book"
    );
    assert_eq!(items(&net, orders), ["Lamp"]);
    assert!(!net.transition_status(both).unwrap().enabled);
}

/// An earlier arc with a filter of its own offers only the tokens its
/// filter accepts, oldest first.
#[test]
fn an_arc_with_a_filter_of_its_own_offers_only_its_matches() {
    let mut d = depot(
        &[
            order("Lamp", "Ada"),
            order("Book", "Ben"),
            order("Kite", "Ada"),
        ],
        &[unit("Ada", "Van"), unit("Ben", "Bike")],
    );
    let toys =
        d.b.transition(
            "Toys",
            (
                TakeArc::new(d.orders)
                    .filter(Filter::one_of("item", ["Kite", "Book"]))
                    .named("orders"),
                TakeArc::new(d.units).named("units"),
            ),
            (
                d.done.named("done").passing_on("orders"),
                d.units.named("units"),
            ),
            |order: Lent<Order>, unit: Lent<Unit>| (order.pass_on(), loaded(&unit)),
        )
        .guard(named_by("orders", "units"))
        .id();
    let Depot {
        b, orders, done, ..
    } = d;
    let mut net = b.build().unwrap();
    net.fire_and_wait(toys).unwrap();
    assert_eq!(items(&net, done), ["Book"], "the lamp is no toy");
    net.fire_and_wait(toys).unwrap();
    assert_eq!(items(&net, orders), ["Lamp"]);
    assert!(!net.transition_status(toys).unwrap().enabled);
}

/// A take hands the paired token, and a read arc reads it wherever it
/// stands and does not move it.
#[test]
fn a_take_or_a_read_arc_hands_the_paired_token() {
    let mut d = depot(
        &[order("Lamp", "Cleo"), order("Book", "Ben")],
        &[unit("Ada", "Van"), unit("Ben", "Bike")],
    );
    let copy =
        d.b.transition(
            "Copy",
            (
                ReadArc::new(d.orders).named("orders"),
                TakeArc::new(d.units).named("units"),
            ),
            (d.done.named("done"),),
            |order: &Order, _: Lent<Unit>| (order.clone(),),
        )
        .guard(named_by("orders", "units"))
        .id();
    let mark =
        d.b.transition(
            "Mark",
            (
                TakeArc::new(d.orders).named("orders"),
                TakeArc::new(d.units).named("units"),
            ),
            (d.orders.named("orders"), d.units.named("units")),
            |order: Lent<Order>, unit: Lent<Unit>| {
                let marked = Order {
                    item: format!("{}!", order.item),
                    ..(*order).clone()
                };
                (marked, loaded(&unit))
            },
        )
        .guard(named_by("orders", "units"))
        .id();
    let Depot {
        b,
        orders,
        units: unit_place,
        done,
        ..
    } = d;
    let mut net = b.build().unwrap();
    net.record_events(true);
    let order_ids = ids(&net, orders);
    let unit_ids = ids(&net, unit_place);
    net.drain_events().for_each(drop);

    net.fire_and_wait(mark).unwrap();
    // The book and Ben, marked, are new tokens, each the newest in its place.
    assert_eq!(items(&net, orders), ["Lamp", "Book!"]);
    assert_eq!(
        units(&net, unit_place),
        [("Ada".into(), 0), ("Ben".into(), 1)]
    );
    let marked = ids(&net, orders);
    let ben = ids(&net, unit_place)[1];
    assert_eq!(
        timeless(net.drain_events()),
        first_firing(
            mark,
            vec![
                take(0, orders.id(), order_ids[1]),
                take(1, unit_place.id(), unit_ids[1]),
            ],
            vec![
                placed(0, orders.id(), marked[1]),
                placed(1, unit_place.id(), ben),
            ],
        ),
        "handed the book, behind the lamp, and Ben"
    );

    net.fire_and_wait(copy).unwrap();
    assert_eq!(items(&net, done), ["Book!"], "the book, as read");
    assert_eq!(ids(&net, orders), marked, "both orders stay");
    assert_eq!(units(&net, unit_place), [("Ada".into(), 0)]);
}

/// A failed firing puts both tokens back where they stood in their places,
/// with their ids.
#[test]
fn a_failed_firing_puts_both_back_where_they_stood_with_their_ids() {
    let mut d = depot(
        &[order("Call", "Dot")],
        &[unit("Ada", "Van"), unit("Dot", "Van")],
    );
    let dispatch =
        d.b.transition(
            "Dispatch",
            (
                TakeArc::new(d.orders).named("orders"),
                TakeArc::new(d.units).named("units"),
            ),
            (d.out.named("out").passing_on("units"),),
            |_: Lent<Order>, unit: Lent<Unit>| -> Result<(PassOn<Unit>,), Empty> {
                if unit.orders == 0 {
                    Err(Empty(unit.name.clone()))
                } else {
                    Ok((unit.pass_on(),))
                }
            },
        )
        .guard(named_by("orders", "units"))
        .id();
    let Depot {
        b,
        orders,
        units: unit_place,
        ..
    } = d;
    let mut net = b.build().unwrap();
    net.record_events(true);
    let call = ids(&net, orders)[0];
    let unit_ids = ids(&net, unit_place);
    net.drain_events().for_each(drop);

    let failed = net.fire_and_wait(dispatch).unwrap_err();
    assert_eq!(
        failed.to_string(),
        format!("transition \"Dispatch\" ({dispatch:?}) failed: Dot has nothing to carry")
    );
    assert_eq!(ids(&net, orders), [call]);
    assert_eq!(
        ids(&net, unit_place),
        unit_ids,
        "Dot back where it stood, after Ada"
    );
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: dispatch,
                launched_at: UNTIMED,
                tokens: Some(vec![
                    take(0, orders.id(), call),
                    take(1, unit_place.id(), unit_ids[1]),
                ]),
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
                transition: dispatch,
                kind: FailureKind::TransitionFunction,
                error: "Dot has nothing to carry".into(),
                put_back: vec![
                    placed(0, orders.id(), call),
                    placed(1, unit_place.id(), unit_ids[1]),
                ],
                abandoned: false,
                amounts: vec![],
            },
        ]
    );
    assert!(
        net.transition_status(dispatch).unwrap().enabled,
        "the same pair, again"
    );
}

/// A filter that compares with a fixed value stands beside `same_key` on
/// the later arc, and both must pass.
#[test]
fn a_fixed_value_stands_beside_same_key() {
    let mut d = depot(
        &[order("Lamp", "Ben")],
        &[unit("Ben", "Bike"), unit("Ben", "Van")],
    );
    let by_van =
        d.b.transition(
            "By Van",
            (
                TakeArc::new(d.orders).named("orders"),
                TakeArc::new(d.units)
                    .filter(Filter::equal("kind", "Van"))
                    .named("units"),
            ),
            (d.out.named("out").passing_on("units"),),
            |_: Lent<Order>, unit: Lent<Unit>| (unit.pass_on(),),
        )
        .guard(named_by("orders", "units"))
        .id();
    let Depot {
        b,
        units: unit_place,
        out,
        ..
    } = d;
    let mut net = b.build().unwrap();
    let unit_ids = ids(&net, unit_place);
    net.fire_and_wait(by_van).unwrap();
    assert_eq!(
        ids(&net, unit_place),
        [unit_ids[0]],
        "the Ben on a bike stays"
    );
    assert_eq!(units(&net, out), [("Ben".into(), 0)]);
}

/// A filter that compares with a parameter stands beside it too, read as
/// the parameter is now.
#[test]
fn a_parameter_stands_beside_same_key() {
    let mut d = depot(
        &[order("Lamp", "Ben")],
        &[unit("Ben", "Bike"), unit("Ben", "Van")],
    );
    d.b.param("kind", "Van".to_owned());
    let send =
        d.b.transition(
            "Send",
            (
                TakeArc::new(d.orders).named("orders"),
                TakeArc::new(d.units)
                    .filter(Filter::equal("kind", petritype::Parameter::named("kind")))
                    .named("units"),
            ),
            (d.out.named("out").passing_on("units"),),
            |_: Lent<Order>, unit: Lent<Unit>| (unit.pass_on(),),
        )
        .guard(named_by("orders", "units"))
        .id();
    let Depot {
        b,
        units: unit_place,
        ..
    } = d;
    let mut net = b.build().unwrap();
    let unit_ids = ids(&net, unit_place);
    net.set_param("kind", "Boat".to_owned()).unwrap();
    assert!(
        !net.transition_status(send).unwrap().enabled,
        "no Ben on a boat"
    );
    net.set_param("kind", "Bike".to_owned()).unwrap();
    net.fire_and_wait(send).unwrap();
    assert_eq!(ids(&net, unit_place), [unit_ids[1]]);
}

/// A parameter that holds `None` stands beside it as a missing key does:
/// with `equal` the later arc pairs with nothing, and with `not_equal` the
/// pairing alone decides.
#[test]
fn a_parameter_holding_none_stands_beside_same_key() {
    let sent = |filter: Filter| {
        let mut d = depot(
            &[order("Lamp", "Ben")],
            &[unit("Ana", "Van"), unit("Ben", "Bike")],
        );
        d.b.param("kind", None::<String>);
        let send =
            d.b.transition(
                "Send",
                (
                    TakeArc::new(d.orders).named("orders"),
                    TakeArc::new(d.units).filter(filter).named("units"),
                ),
                (d.out.named("out").passing_on("units"),),
                |_: Lent<Order>, unit: Lent<Unit>| (unit.pass_on(),),
            )
            .guard(named_by("orders", "units"))
            .id();
        let Depot { b, out, .. } = d;
        let mut net = b.build().unwrap();
        if net.transition_status(send).unwrap().enabled {
            net.fire_and_wait(send).unwrap();
        }
        units(&net, out)
    };
    let kind = || petritype::Parameter::named("kind");
    assert!(
        sent(Filter::equal("kind", kind())).is_empty(),
        "no unit is equal to None"
    );
    assert_eq!(
        sent(Filter::not_equal("kind", kind())),
        [("Ben".into(), 0)],
        "the unit the order names, and no other"
    );
}

/// A designer's guard beside `same_key` is handed only the pair; the net's
/// choice is the transition, as it would be any other, and its launch
/// takes the pair that the enabling check found.
#[test]
fn a_designer_s_guard_and_the_net_s_choice_see_the_pair() {
    let mut d = depot(
        &[order("Lamp", "Cleo"), order("Book", "Ben")],
        &[unit("Ben", "Bike")],
    );
    let dispatch =
        d.b.transition(
            "Dispatch",
            (
                TakeArc::new(d.orders).named("orders"),
                TakeArc::new(d.units).named("units"),
            ),
            (d.out.named("out").passing_on("units"),),
            |_: Lent<Order>, unit: Lent<Unit>| (unit.pass_on(),),
        )
        .inhibitor(InhibitorArc::new(d.out).named("nothing_out"))
        .guard(Guard::all_of([
            named_by("orders", "units"),
            Guard::function(
                "named",
                ("orders", "units"),
                |order: &Order, unit: &Unit| {
                    assert_eq!(order.unit, unit.name, "handed only a pair");
                    true
                },
            ),
        ]))
        .id();
    let Depot {
        b,
        orders,
        units: unit_place,
        out,
        ..
    } = d;
    let mut net = b.build().unwrap();
    let lamp = ids(&net, orders)[0];
    let firing = net.fire(None).unwrap().expect("the net's choice");
    assert_eq!(firing.transition(), dispatch);
    assert_eq!(ids(&net, orders), [lamp], "the book left, the lamp stayed");
    assert_eq!(net.count(unit_place.id()), 0);
    let outcomes = net.wait(&[firing]).unwrap();
    assert!(outcomes[0].landed(), "{outcomes:?}");
    assert_eq!(units(&net, out), [("Ben".into(), 0)]);

    net.put(unit_place, unit("Cleo", "Van"));
    assert!(
        !net.transition_status(dispatch).unwrap().enabled,
        "the inhibitor arc says no while Out holds a unit"
    );
}

// ----- build checks ------------------------------------------------------------

/// What `d` is refused with: a guard that cannot be asked of its
/// transition `transition`.
fn refused(d: Depot, transition: &str) -> GuardRefusal {
    match d.b.build() {
        Err(BuildError::GuardRefused {
            transition: refused,
            refusal,
            ..
        }) => {
            assert_eq!(refused, transition);
            *refusal
        }
        other => panic!("a refused guard, not {other:?}"),
    }
}

#[test]
fn an_arc_the_transition_does_not_have_is_refused() {
    let mut d = depot(&[], &[]);
    d.b.transition(
        "Load",
        (TakeArc::new(d.units).named("units"),),
        (d.out.named("out").passing_on("units"),),
        |unit: Lent<Unit>| (unit.pass_on(),),
    )
    .guard(named_by("orders", "units"));
    let error = d.b.build().unwrap_err();
    assert_eq!(
        error,
        BuildError::GuardRefused {
            transition: "Load".to_owned(),
            refusal: Box::new(GuardRefusal::NoSuchArc {
                arc: "orders".to_owned()
            }),
            also: Box::default()
        }
    );
    assert_eq!(
        error.to_string(),
        "the guard of transition \"Load\": same_key names \"orders\", which is no input arc \
         of the transition"
    );
}

/// `same_key` pairs the one token each arc chooses: an arc that hands a
/// list is refused.
#[test]
fn an_arc_that_hands_a_list_is_refused() {
    fn with_earlier<E: petritype::InputArc>(
        arc: impl Fn(PlaceRef<Order>) -> E,
        function: impl Fn(&mut Depot, E),
    ) -> GuardRefusal {
        let mut d = depot(&[], &[]);
        let arc = arc(d.orders);
        function(&mut d, arc);
        refused(d, "T")
    }
    let lists = [
        with_earlier(
            |p| ResetArc::new(p).at_least(1).named("orders"),
            |d, arc| {
                d.b.transition(
                    "T",
                    (arc, TakeArc::new(d.units).named("units")),
                    (),
                    |_: Vec<Lent<Order>>, _: Lent<Unit>| {},
                )
                .guard(named_by("orders", "units"));
            },
        ),
        with_earlier(
            |p| ResetArc::new(p).named("orders"),
            |d, arc| {
                d.b.transition(
                    "T",
                    (arc, TakeArc::new(d.units).named("units")),
                    (),
                    |_: Vec<Lent<Order>>, _: Lent<Unit>| {},
                )
                .guard(named_by("orders", "units"));
            },
        ),
        with_earlier(
            |p| SurveyArc::new(p).named("orders"),
            |d, arc| {
                d.b.transition(
                    "T",
                    (arc, TakeArc::new(d.units).named("units")),
                    (),
                    |_: Vec<&Order>, _: Lent<Unit>| {},
                )
                .guard(named_by("orders", "units"));
            },
        ),
    ];
    for refusal in lists {
        assert_eq!(
            refusal,
            GuardRefusal::NotOneToken {
                arc: "orders".to_owned()
            }
        );
    }
}

/// A chain (an arc paired on through one `same_key` and paired from
/// through another) and an arc paired with itself are refused.
#[test]
fn a_chain_and_an_arc_paired_with_itself_are_refused() {
    let mut d = depot(&[], &[]);
    d.b.transition(
        "Chain",
        (
            TakeArc::new(d.orders).named("orders"),
            TakeArc::new(d.units).named("units"),
            TakeArc::new(d.depots).named("depots"),
        ),
        (),
        |_: Lent<Order>, _: Lent<Unit>, _: Lent<Unit>| {},
    )
    .guard(Guard::all_of([
        named_by("orders", "units"),
        Guard::same_key(("units", "kind"), ("depots", "name")),
    ]));
    assert_eq!(
        refused(d, "Chain"),
        GuardRefusal::Chain {
            arc: "units".to_owned()
        }
    );

    let mut d = depot(&[], &[]);
    d.b.transition(
        "Itself",
        (TakeArc::new(d.units).named("units"),),
        (),
        |_: Lent<Unit>| {},
    )
    .guard(Guard::same_key(("units", "name"), ("units", "kind")));
    assert_eq!(
        refused(d, "Itself"),
        GuardRefusal::SameArcTwice {
            arc: "units".to_owned()
        }
    );
}

/// An arc paired on by two arcs is refused: it is looked up by one at
/// most.
#[test]
fn an_arc_paired_on_by_two_arcs_is_refused() {
    let mut d = depot(&[], &[]);
    d.b.transition(
        "Two",
        (
            TakeArc::new(d.orders).named("orders"),
            TakeArc::new(d.depots).named("depots"),
            TakeArc::new(d.units).named("units"),
        ),
        (),
        |_: Lent<Order>, _: Lent<Unit>, _: Lent<Unit>| {},
    )
    .guard(Guard::all_of([
        named_by("orders", "units"),
        Guard::same_key(("depots", "kind"), ("units", "kind")),
    ]));
    let refusal = refused(d, "Two");
    assert_eq!(
        refusal,
        GuardRefusal::PairedOnTwice {
            arc: "units".to_owned()
        }
    );
    assert_eq!(
        refusal.to_string(),
        "arc \"units\" is paired on by two arcs; it is looked up by one at most"
    );
}

/// Two keys may pair one couple, through `all_of`: both must match.
#[test]
fn two_keys_may_pair_one_couple() {
    let mut d = depot(
        &[order("Lamp", "Ben"), order("Book", "Ben")],
        &[unit("Ben", "South"), unit("Ben", "North")],
    );
    let both =
        d.b.transition(
            "Both",
            (
                TakeArc::new(d.orders).named("orders"),
                TakeArc::new(d.units).named("units"),
            ),
            (d.out.named("out").passing_on("units"),),
            |_: Lent<Order>, unit: Lent<Unit>| (unit.pass_on(),),
        )
        .guard(Guard::all_of([
            named_by("orders", "units"),
            Guard::same_key(("orders", "depot"), ("units", "kind")),
        ]))
        .id();
    let Depot {
        b,
        orders,
        units: unit_place,
        out,
        ..
    } = d;
    let mut net = b.build().unwrap();
    net.fire_and_wait(both).unwrap();
    assert_eq!(items(&net, orders), ["Book"], "the lamp went");
    assert_eq!(
        net.tokens(out.id())
            .map(|(id, _)| net.token::<Unit>(out.id(), id).unwrap().kind.clone())
            .collect::<Vec<_>>(),
        ["North"],
        "with the Ben of its depot, behind the other"
    );
    assert_eq!(net.count(unit_place.id()), 1);
    net.fire_and_wait(both)
        .expect_err("no Ben of the North depot is left");
}

/// Each key must be declared, on either side.
#[test]
fn an_undeclared_key_is_refused_on_either_side() {
    let mut d = depot(&[], &[]);
    d.b.transition(
        "Own",
        (
            TakeArc::new(d.orders).named("orders"),
            TakeArc::new(d.units).named("units"),
        ),
        (),
        |_: Lent<Order>, _: Lent<Unit>| {},
    )
    .guard(Guard::same_key(("orders", "unit"), ("units", "colour")));
    let refusal = refused(d, "Own");
    assert_eq!(
        refusal,
        GuardRefusal::KeyNotDeclared {
            arc: "units".to_owned(),
            place: "Units".to_owned(),
            key: "colour".to_owned(),
        }
    );
    assert_eq!(
        refusal.to_string(),
        "place \"Units\" of arc \"units\" declares no key \"colour\""
    );

    let mut d = depot(&[], &[]);
    d.b.transition(
        "Source",
        (
            TakeArc::new(d.orders).named("orders"),
            TakeArc::new(d.units).named("units"),
        ),
        (),
        |_: Lent<Order>, _: Lent<Unit>| {},
    )
    .guard(Guard::same_key(("orders", "colour"), ("units", "name")));
    assert_eq!(
        refused(d, "Source"),
        GuardRefusal::KeyNotDeclared {
            arc: "orders".to_owned(),
            place: "Orders".to_owned(),
            key: "colour".to_owned(),
        }
    );
}

/// The read API carries `same_key` as declared, as the transition's guard;
/// neither arc has a filter.
#[test]
fn the_read_api_carries_same_key() {
    let mut d = depot(&[], &[]);
    let load = load(&mut d);
    let net = d.b.build().unwrap();
    let (_, info) = net.transitions().find(|(id, _)| *id == load).unwrap();
    assert_eq!(info.inputs, [(d.orders.id(), TAKE), (d.units.id(), TAKE)]);
    assert_eq!(info.filters, [None, None]);
    assert_eq!(
        info.guard,
        Some(&GuardInfo::SameKey {
            arcs: [
                ArcKey {
                    arc: "orders".to_owned(),
                    key: "unit".to_owned()
                },
                ArcKey {
                    arc: "units".to_owned(),
                    key: "name".to_owned()
                },
            ]
        })
    );
}

// ----- ports ---------------------------------------------------------------------

/// Either arc of a `same_key` may be on a port of a subnet place: each
/// reads the port's tokens, as any arc on a port does.
#[test]
fn either_arc_of_a_same_key_may_be_on_a_port() {
    // A yard of units, its bay a port.
    let mut inner = NetBuilder::new();
    let bay = inner.place::<Unit>("Bay");
    inner.key(bay, "name", |u: &Unit| u.name.clone());
    inner.key(bay, "kind", |u: &Unit| u.kind.clone());
    inner.port(bay);
    inner.seed(bay, [unit("Ada", "Van"), unit("Ben", "Bike")]);
    let yard = inner.build().unwrap();

    let mut d = depot(&[order("Lamp", "Cleo"), order("Book", "Ben")], &[]);
    let yard = d.b.subnet_place("Yard", yard);
    let bay = d.b.port_of::<Unit>(yard, "Bay");
    let load =
        d.b.transition(
            "Load",
            (
                TakeArc::new(d.orders).named("orders"),
                TakeArc::new(bay).named("bay"),
            ),
            (d.done.named("done").passing_on("orders"), bay.named("bay")),
            |order: Lent<Order>, unit: Lent<Unit>| (order.pass_on(), loaded(&unit)),
        )
        .guard(named_by("orders", "bay"))
        .id();
    // A unit in the bay, as the earlier arc, sends the order it names.
    let send =
        d.b.transition(
            "Send",
            (
                ReadArc::new(bay).named("bay"),
                TakeArc::new(d.orders).named("orders"),
            ),
            (d.done.named("done").passing_on("orders"),),
            |_: &Unit, order: Lent<Order>| (order.pass_on(),),
        )
        .guard(named_by("orders", "bay"))
        .id();
    let Depot {
        b, orders, done, ..
    } = d;
    let mut net = b.build().unwrap();
    net.switch_off(send).unwrap();

    net.fire_and_wait(load).unwrap();
    assert_eq!(items(&net, done), ["Book"]);
    assert_eq!(units(&net, bay), [("Ada".into(), 0), ("Ben".into(), 1)]);
    assert!(
        !net.transition_status(load).unwrap().enabled,
        "no Cleo in the bay"
    );

    net.switch_on(send).unwrap();
    net.put(orders, order("Kite", "Ada"));
    net.fire_and_wait(send).unwrap();
    assert_eq!(
        items(&net, done),
        ["Book", "Kite"],
        "Ada, in the bay, sent the kite"
    );
    assert_eq!(items(&net, orders), ["Lamp"]);
}

// ----- the serialised form --------------------------------------------------------

#[cfg(feature = "serde")]
mod json {
    use super::*;
    use petritype::serde_json::{self, json};

    /// `same_key` is on its transition as declared, its arcs by name, and
    /// neither arc carries a filter.
    #[test]
    fn a_transition_serialises_same_key_with_its_arcs_by_name() {
        let mut d = depot(&[], &[]);
        load(&mut d);
        let net = d.b.build().unwrap();
        let topology = serde_json::to_value(net.topology()).unwrap();
        let load = topology["transitions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|transition| transition["name"] == "Load")
            .unwrap();
        assert_eq!(
            load["guard"],
            json!({
                "function": "same_key",
                "arcs": [{"arc": "orders", "key": "unit"}, {"arc": "units", "key": "name"}]
            })
        );
        assert!(
            topology["arcs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|arc| arc.get("filter").is_none())
        );
    }
}

// ----- a struct of inputs ------------------------------------------------------------

/// A transition function that takes its inputs as a struct, wired by name,
/// may have its fields paired: each field names its arc.
#[test]
fn the_fields_of_a_struct_of_inputs_may_be_paired() {
    #[derive(petritype::Inputs)]
    struct Loading<'a> {
        order: Lent<'a, Order>,
        unit: Lent<'a, Unit>,
    }

    let mut d = depot(
        &[order("Lamp", "Cleo"), order("Book", "Ben")],
        &[unit("Ada", "Van"), unit("Ben", "Bike")],
    );
    let load =
        d.b.transition(
            "Load",
            (LoadingArcs {
                order: TakeArc::new(d.orders),
                unit: TakeArc::new(d.units),
            },),
            (
                d.done.named("done").passing_on("order"),
                d.units.named("units"),
            ),
            |loading: Loading<'_>| (loading.order.pass_on(), loaded(&loading.unit)),
        )
        .guard(named_by("order", "unit"))
        .id();
    let Depot {
        b,
        units: unit_place,
        done,
        ..
    } = d;
    let mut net = b.build().unwrap();
    net.fire_and_wait(load).unwrap();
    assert_eq!(items(&net, done), ["Book"]);
    assert_eq!(
        units(&net, unit_place),
        [("Ada".into(), 0), ("Ben".into(), 1)]
    );
}

// ----- the index and a scan -----------------------------------------------------------

/// What a firing of `probe`, switched on for it, is handed, from what its
/// `Launched` event says it took, in arc order, or `None` when it is not
/// enabled: a probe takes both of its arcs' tokens and passes each back on
/// to its place, where it keeps its position and id, so firing it moves
/// nothing.
fn probed(net: &mut Net, probe: petritype::TransitionId) -> Option<Vec<TokenId>> {
    net.switch_on(probe).unwrap();
    let handed = net.transition_status(probe).unwrap().enabled.then(|| {
        net.drain_events().for_each(drop);
        // Within the room, beside the firings the test holds in flight.
        let probing = net
            .fire_with(probe, Launch { wait: true, ..ROOM })
            .unwrap()
            .expect("named");
        support::ended(&probing).unwrap();
        net.drain_events()
            .flat_map(|event| match event {
                Event::Launched {
                    tokens: Some(tokens),
                    ..
                } => tokens,
                _ => Vec::new(),
            })
            .map(|token| token.id)
            .collect()
    });
    net.switch_off(probe).unwrap();
    handed
}

/// The pair one probe should be handed, by reading both places front to
/// back: the first order `kites` lets through that has a unit, with the
/// first unit of that name.
fn scanned(
    net: &Net,
    orders: PlaceRef<(String, String)>,
    units: PlaceRef<(String, u32)>,
    kites: bool,
) -> Option<Vec<TokenId>> {
    net.tokens(orders.id()).find_map(|(order, _)| {
        let (unit_name, item) = net.token::<(String, String)>(orders.id(), order).unwrap();
        if kites && item != "Kite" {
            return None;
        }
        net.tokens(units.id())
            .find(|(unit, _)| {
                net.token::<(String, u32)>(units.id(), *unit).unwrap().0 == *unit_name
            })
            .map(|(unit, _)| vec![order, unit])
    })
}

/// Orders name a unit; units are found by name. The pair `same_key` finds
/// through the key index agrees with a scan of the places as tokens come,
/// go, are taken from the middle, and come back out of id order, for an
/// earlier arc with a filter and for one without.
#[test]
fn the_pairing_through_the_index_agrees_with_a_scan() {
    let mut b = NetBuilder::new();
    let orders = b.place::<(String, String)>("Orders");
    let units = b.place::<(String, u32)>("Units");
    b.port(orders);
    b.port(units);
    b.key(orders, "unit", |(unit, _): &(String, String)| unit.clone());
    b.key(orders, "item", |(_, item): &(String, String)| item.clone());
    b.key(units, "name", |(name, _): &(String, u32)| name.clone());
    let order = |unit: &str, item: &str| (unit.to_owned(), item.to_owned());
    b.seed(
        orders,
        [
            order("Cleo", "Lamp"),
            order("Ben", "Book"),
            order("Ada", "Kite"),
            order("Ben", "Kite"),
        ],
    );
    b.seed(units, [("Ada".to_owned(), 0), ("Ben".to_owned(), 0)]);
    let kite = || Filter::equal("item", "Kite");
    b.transition(
        "Kites",
        (
            TakeArc::new(orders).filter(kite()).named("orders"),
            TakeArc::new(units).named("units"),
        ),
        (units.named("units"),),
        |_: Lent<(String, String)>, unit: Lent<(String, u32)>| ((unit.0.clone(), unit.1 + 1),),
    )
    .guard(named_by("orders", "units"));
    // Each failing transition function waits at a gate of its own, so that
    // both are in flight across the probes, and end in the order the test
    // lets them.
    let (failing, failing_too) = (Gate::new(), Gate::new());
    for (name, gate) in [("Fail", failing.clone()), ("Fail Too", failing_too.clone())] {
        b.transition(
            name,
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(units).named("units"),
            ),
            (),
            move |_: Lent<(String, String)>, _: Lent<(String, u32)>| -> Result<(), Empty> {
                gate.pass();
                Err(Empty("a unit".to_owned()))
            },
        )
        .guard(named_by("orders", "units"));
    }
    let probe_kites = b
        .transition(
            "Probe Kites",
            (
                TakeArc::new(orders).filter(kite()).named("orders"),
                TakeArc::new(units).named("units"),
            ),
            (
                orders.named("orders").passing_on("orders"),
                units.named("units").passing_on("units"),
            ),
            |order: Lent<(String, String)>, unit: Lent<(String, u32)>| {
                (order.pass_on(), unit.pass_on())
            },
        )
        .guard(named_by("orders", "units"))
        .id();
    let probe_all = b
        .transition(
            "Probe All",
            (
                TakeArc::new(orders).named("orders"),
                TakeArc::new(units).named("units"),
            ),
            (
                orders.named("orders").passing_on("orders"),
                units.named("units").passing_on("units"),
            ),
            |order: Lent<(String, String)>, unit: Lent<(String, u32)>| {
                (order.pass_on(), unit.pass_on())
            },
        )
        .guard(named_by("orders", "units"))
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let all: Vec<_> = net.transitions().map(|(id, _)| id).collect();
    for transition in &all {
        net.switch_off(*transition).unwrap();
    }
    let check = |net: &mut Net| {
        for (probe, kites) in [(probe_kites, true), (probe_all, false)] {
            let expected = scanned(net, orders, units, kites);
            assert_eq!(probed(net, probe), expected, "kites: {kites}");
        }
    };
    let fire = |net: &mut Net, name: &str| {
        let transition = net.transition_named(name).unwrap();
        net.switch_on(transition).unwrap();
        let fired = net.fire_and_wait(transition);
        net.switch_off(transition).unwrap();
        fired
    };
    check(&mut net);

    fire(&mut net, "Kites").unwrap();
    check(&mut net);
    net.put(units, ("Cleo".to_owned(), 0));
    check(&mut net);
    // Two failing firings, landed in the order they launched behind a token
    // put in meanwhile, put their tokens back where they stood.
    for name in ["Fail", "Fail Too"] {
        let transition = net.transition_named(name).unwrap();
        net.switch_on(transition).unwrap();
    }
    let first = net
        .fire_with(net.transition_named("Fail").unwrap(), ROOM)
        .unwrap()
        .expect("named");
    let second = net
        .fire_with(net.transition_named("Fail Too").unwrap(), ROOM)
        .unwrap()
        .expect("named");
    for name in ["Fail", "Fail Too"] {
        let transition = net.transition_named(name).unwrap();
        net.switch_off(transition).unwrap();
    }
    check(&mut net);
    net.put(orders, order("Ada", "Kite"));
    net.put(units, ("Ben".to_owned(), 7));
    check(&mut net);
    failing.open();
    let outcomes = net.wait(&[first]).unwrap();
    assert!(outcomes[0].failure().is_some(), "{outcomes:?}");
    check(&mut net);
    failing_too.open();
    let outcomes = net.wait(&[second]).unwrap();
    assert!(outcomes[0].failure().is_some(), "{outcomes:?}");
    check(&mut net);
    assert!(ids(&net, orders).is_sorted(), "orders in id order");
    assert!(ids(&net, units).is_sorted(), "units in id order");
    fire(&mut net, "Kites").unwrap();
    check(&mut net);
    fire(&mut net, "Kites").unwrap();
    check(&mut net);
    let (front, _) = net.tokens(units.id()).next().unwrap();
    net.remove(units.id(), front).unwrap();
    check(&mut net);
}
