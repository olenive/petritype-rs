//! Input arcs that accept an empty place (DESIGN §4.4).
//!
//! A `ResetArc` takes, and a `SurveyArc` lends, every token in its place,
//! zero or more, and neither holds its transition back. What is
//! tested here is that promise (whether the transition is enabled with the place empty or full,
//! the tokens handed over, the events, the restore, detachability) and the
//! arcs' place in everything else that reads arcs: the build checks, the
//! two opt-in checks, the read API and its serialised form, and the drivers.
//!
//! The proposal's example, one shop that surveyed and drained its
//! promotions, is two nets here, as the examples are. The survey is tested on
//! the shop, which prices each order with whatever promotions are running
//! (`the_shop_runs_the_script_to_the_table`); the reset arc on the traffic
//! light, whose `Go` takes every car waiting while the light is green
//! (`the_traffic_light_runs_the_script`), and, with its guard left off, takes
//! none from an empty queue. The examples `examples/shop.rs` and
//! `examples/traffic_light.rs` carry the same nets as the protocol's
//! conformance nets `shop` and `traffic-light`.

use std::num::NonZeroUsize;

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    ArcInfo, ArcKind, AtMost, BuildError, Count, Does, Event, FailureKind, Filter, Firing,
    FiringId, Guard, InputToken, Launch, Lent, Nested, Net, NetBuilder, NetError, OutputCount,
    PassOn, PlaceId, PlaceRef, PlacedToken, ReadArc, ResetArc, SurveyArc, TakeArc, TokenId,
    TransitionId,
};

use crate::support;
use support::Waiting;
use support::gate::{Gate, Returns};

/// Room for every transition function a test here holds in flight at once:
/// no test here is about the thread limit.
const ROOM: Launch = Launch {
    threads: NonZeroUsize::new(8),
    wait: false,
};

/// Waits for `firing`, which lands.
fn lands(net: &mut Net, firing: &Firing) {
    let outcomes = net
        .wait(std::slice::from_ref(firing))
        .expect("a firing of this net");
    assert!(outcomes[0].landed(), "{outcomes:?}");
}

/// A read arc of one token.
const READ: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::One,
};
/// A reset arc with no least.
const RESET: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::All {
        at_least: 0,
        at_most: None,
    },
};
/// A reset arc that waits for a token.
const RESET_AT_LEAST_1: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::All {
        at_least: 1,
        at_most: None,
    },
};
/// A survey arc with no least.
const SURVEY: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::All {
        at_least: 0,
        at_most: None,
    },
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
        f.write_str("the signal jammed")
    }
}

impl std::error::Error for Broken {}

/// The shop's places and transition.
struct Shop {
    orders: PlaceRef<String>,
    promotions: PlaceRef<String>,
    priced: PlaceRef<String>,
    discounts: PlaceRef<String>,
    price_order: TransitionId,
}

/// The shop of `examples/shop/net.rs`, declared into `b`, nothing seeded:
/// four places of strings, `Orders` and `Promotions` its ports, `Price Order`
/// taking an order and surveying the promotions.
fn declare_shop(b: &mut NetBuilder) -> Shop {
    let orders = b.place::<String>("Orders");
    let promotions = b.place::<String>("Promotions");
    let priced = b.place::<String>("Priced");
    let discounts = b.place::<String>("Discounts Applied");
    b.port(orders);
    b.port(promotions);
    let price_order = b
        .transition(
            "Price Order",
            (
                TakeArc::new(orders).named("order"),
                SurveyArc::new(promotions).named("promotions"),
            ),
            (
                priced.named("priced").passing_on("order"),
                discounts.named("discounts").at_most_any(),
            ),
            |order: Lent<String>, promotions: Vec<&String>| {
                let applied: Vec<String> = promotions
                    .iter()
                    .map(|promotion| format!("{promotion} on {order}"))
                    .collect();
                (order.pass_on(), applied)
            },
        )
        .id();
    Shop {
        orders,
        promotions,
        priced,
        discounts,
        price_order,
    }
}

/// The shop, built.
fn shop() -> (Net, Shop) {
    let mut b = NetBuilder::new();
    let shop = declare_shop(&mut b);
    (b.build().expect("the shop builds"), shop)
}

/// The light's colour, as the example's `Colour` is: the one token of
/// `Light`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Colour {
    Red,
    Green,
    Amber,
}

/// The traffic light's places and transitions.
struct Junction {
    light: PlaceRef<Colour>,
    waiting: PlaceRef<String>,
    passed: PlaceRef<String>,
    go: TransitionId,
    change: TransitionId,
}

/// How [`declare_light`] declares `Go`: with the example's guard or none,
/// and with a transition function that works or one that fails, its tokens
/// back.
#[derive(Clone, Copy)]
struct Go {
    guarded: bool,
    jammed: bool,
}

/// `Go` as the example has it.
const AS_BUILT: Go = Go {
    guarded: true,
    jammed: false,
};

/// `Go` with no guard: enabled whenever the light is lit, cars or none.
const UNGUARDED: Go = Go {
    guarded: false,
    jammed: false,
};

/// The colour after `colour`: red, green, amber, red.
fn next_colour(colour: Colour) -> Colour {
    match colour {
        Colour::Red => Colour::Green,
        Colour::Green => Colour::Amber,
        Colour::Amber => Colour::Red,
    }
}

/// The colours in `Light`, in queue order: one, always.
fn colours(net: &Net, light: PlaceRef<Colour>) -> Vec<Colour> {
    net.tokens(light.id())
        .map(|(id, _)| *net.token::<Colour>(light.id(), id).unwrap())
        .collect()
}

/// The traffic light of `examples/traffic_light/net.rs`, declared into `b`,
/// red seeded in `Light` and `Waiting` its port (its controls and its style
/// left out: they are `tests/controls.rs`'s and the example's): `Go`,
/// guarded on green and someone waiting,
/// empties `Waiting` and reads `Light`, writing the cars to `Passed`;
/// `Change`, unguarded, takes the light and writes the next colour back.
/// `go` says whether `Go` keeps its guard and whether it fails, restoring
/// what it took.
fn declare_light(b: &mut NetBuilder, go: Go) -> Junction {
    declare_light_at(b, go, None)
}

/// [`declare_light`], `Go`'s transition function waiting at `gate`, if
/// given, before it does anything else.
fn declare_light_at(b: &mut NetBuilder, go: Go, gate: Option<Gate>) -> Junction {
    let light = b.place::<Colour>("Light");
    let waiting = b.place::<String>("Waiting");
    let passed = b.place::<String>("Passed");
    b.port(waiting);
    b.seed(light, [Colour::Red]);
    let Go { guarded, jammed } = go;
    let mut go_transition = b.transition(
        "Go",
        (
            ResetArc::new(waiting).named("cars"),
            ReadArc::new(light).named("light"),
        ),
        (passed.named("passed").passing_on("cars"),),
        move |cars: Vec<Lent<String>>, _light: &Colour| -> Result<(Vec<PassOn<String>>,), Broken> {
            if let Some(gate) = &gate {
                gate.pass();
            }
            if jammed {
                return Err(Broken);
            }
            Ok((cars.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),))
        },
    );
    if guarded {
        go_transition.guard(Guard::function(
            "green_and_waiting",
            ("light", "cars"),
            |light: &Colour, cars: &[&String]| *light == Colour::Green && !cars.is_empty(),
        ));
    }
    let go = go_transition.id();
    let change = b
        .transition(
            "Change",
            (TakeArc::new(light).named("light"),),
            (light.named("light"),),
            |light: Lent<Colour>| (next_colour(*light),),
        )
        .id();
    Junction {
        light,
        waiting,
        passed,
        go,
        change,
    }
}

/// The traffic light, built, `Go` as given.
fn junction_with(go: Go) -> (Net, Junction) {
    let mut b = NetBuilder::new();
    let junction = declare_light(&mut b, go);
    (b.build().expect("the light builds"), junction)
}

/// The traffic light, built, `Go` as given, its transition function waiting
/// at `gate`.
fn gated_junction(go: Go, gate: &Gate) -> (Net, Junction) {
    let mut b = NetBuilder::new();
    let junction = declare_light_at(&mut b, go, Some(gate.clone()));
    (b.build().expect("the light builds"), junction)
}

/// The traffic light, built as the example has it.
fn junction() -> (Net, Junction) {
    junction_with(AS_BUILT)
}

fn s(text: &str) -> String {
    text.to_owned()
}

/// The strings in a place, in queue order.
fn strings(net: &Net, place: PlaceRef<String>) -> Vec<String> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<String>(place.id(), id).unwrap().clone())
        .collect()
}

/// The ids of a place's tokens, in queue order.
fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

fn take(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Take,
    }
}

fn read(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Read,
    }
}

fn placed(arc: usize, place: PlaceId, id: TokenId) -> PlacedToken {
    PlacedToken { arc, place, id }
}

/// The shop's table: after each of its script's two steps, `Priced`,
/// `Discounts Applied` and `Promotions`.
const TABLE: [[&[&str]; 3]; 2] = [
    // Price Order, no promotions.
    [&["Order 1"], &[], &[]],
    // Price Order, two running.
    [
        &["Order 1", "Order 2"],
        &["10% off on Order 2", "Free shipping on Order 2"],
        &["10% off", "Free shipping"],
    ],
];

/// `Priced`, `Discounts Applied` and `Promotions`, as the table has them.
fn row(net: &Net, shop: &Shop) -> [Vec<String>; 3] {
    [
        strings(net, shop.priced),
        strings(net, shop.discounts),
        strings(net, shop.promotions),
    ]
}

// ----- the acceptance tests -----------------------------------------------------

/// The shop's script (the shared transcript `07_shop.json`),
/// stepped with the default selector, and its table after each step: the
/// survey reads the promotions and leaves them running.
#[test]
fn the_shop_runs_the_script_to_the_table() {
    let (mut net, shop) = shop();

    net.put(shop.orders, s("Order 1"));
    assert_eq!(net.step_one().unwrap(), Some(shop.price_order));
    assert_eq!(row(&net, &shop), TABLE[0]);

    net.extend(shop.promotions, [s("10% off"), s("Free shipping")]);
    assert!(net.enabled().is_empty(), "promotions alone fire nothing");
    net.put(shop.orders, s("Order 2"));
    let running = ids(&net, shop.promotions);
    assert_eq!(net.step_one().unwrap(), Some(shop.price_order));
    assert_eq!(row(&net, &shop), TABLE[1]);
    assert_eq!(ids(&net, shop.promotions), running, "surveyed, not touched");

    assert_eq!(net.step_one().unwrap(), None, "quiescent");
    assert_eq!(net.counts().landed, 2);
}

/// The traffic light's script (the shared transcript
/// `08_traffic_light.json`), stepped with the default selector: the light
/// changes to green and to amber with nobody waiting, two cars wait through
/// amber and red and are taken in one firing once it is green again, a
/// third arrives at green and goes on its own, and the light never stops.
/// The light is one token in `Light`, its colour, a fresh one after every
/// `Change` and the same one through every `Go`.
#[test]
fn the_traffic_light_runs_the_script() {
    let (mut net, junction) = junction();

    assert_eq!(net.enabled(), [junction.change], "red, nobody waiting");
    assert_eq!(net.step_one().unwrap(), Some(junction.change));
    assert_eq!(colours(&net, junction.light), [Colour::Green]);
    assert_eq!(net.enabled(), [junction.change], "green, nobody waiting");
    assert_eq!(net.step_one().unwrap(), Some(junction.change));
    assert_eq!(colours(&net, junction.light), [Colour::Amber]);

    net.extend(junction.waiting, [s("Car 1"), s("Car 2")]);
    assert_eq!(net.enabled(), [junction.change], "the cars wait at amber");
    assert_eq!(net.step_one().unwrap(), Some(junction.change));
    assert_eq!(colours(&net, junction.light), [Colour::Red]);
    assert_eq!(net.enabled(), [junction.change], "and at red");
    assert_eq!(net.step_one().unwrap(), Some(junction.change));
    assert_eq!(colours(&net, junction.light), [Colour::Green]);
    assert_eq!(
        net.enabled(),
        [junction.go, junction.change],
        "the cars before the light changes"
    );
    let lamp = ids(&net, junction.light);
    assert_eq!(net.step_one().unwrap(), Some(junction.go));
    assert_eq!(strings(&net, junction.passed), ["Car 1", "Car 2"]);
    assert_eq!(net.count(junction.waiting.id()), 0, "everyone waiting went");
    assert_eq!(ids(&net, junction.light), lamp, "read, not taken");
    assert_eq!(net.enabled(), [junction.change]);

    net.put(junction.waiting, s("Car 3"));
    assert_eq!(net.enabled(), [junction.go, junction.change]);
    assert_eq!(net.step_one().unwrap(), Some(junction.go));
    assert_eq!(ids(&net, junction.light), lamp, "read, not taken");
    assert_eq!(colours(&net, junction.light), [Colour::Green]);
    assert_eq!(net.step_one().unwrap(), Some(junction.change));

    assert_eq!(colours(&net, junction.light), [Colour::Amber]);
    assert_eq!(strings(&net, junction.passed), ["Car 1", "Car 2", "Car 3"]);
    assert_eq!(net.count(junction.waiting.id()), 0);
    assert_eq!(net.counts().landed, 7);
    assert_eq!(net.enabled(), [junction.change], "never quiescent");
}

// ----- enabled transitions -----------------------------------------------------

/// With `Orders` empty `Price Order` is not enabled, however many
/// promotions are running; the survey arc is never what holds it back.
#[test]
fn price_order_waits_for_an_order_whatever_the_promotions() {
    let (mut net, shop) = shop();
    assert!(!net.transition_status(shop.price_order).unwrap().enabled);
    for promotion in ["10% off", "Free shipping", "Two for one"] {
        net.put(shop.promotions, s(promotion));
        assert!(!net.enabled().contains(&shop.price_order));
        assert!(!net.transition_status(shop.price_order).unwrap().enabled);
    }
    assert!(net.enabled().is_empty(), "no order");

    net.put(shop.orders, s("Order 1"));
    assert_eq!(net.enabled(), [shop.price_order]);
    net.set_tokens(shop.promotions, Vec::<String>::new());
    assert_eq!(net.enabled(), [shop.price_order], "none running is fine");
}

/// A transition whose only inputs are a reset and a survey arc is enabled on
/// two empty places, and its guard can still hold it back.
#[test]
fn an_empty_place_holds_nothing_back_and_a_guard_still_does() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let notes = b.place::<u32>("Notes");
    let sums = b.place::<usize>("Sums");
    b.port(inbox);
    b.param("open", true);
    let sum = b
        .transition(
            "Sum",
            (
                ResetArc::new(inbox).named("inbox"),
                SurveyArc::new(notes).named("notes"),
            ),
            (sums.named("sums"),),
            |batch: Vec<Lent<u32>>, read: Vec<&u32>| (batch.len() + read.len(),),
        )
        .guard(Guard::function("open", ("open",), |open: &bool| *open))
        .id();
    let mut net = b.build().unwrap();

    assert_eq!(net.enabled(), [sum], "two empty places, and enabled");
    net.set_param("open", false).unwrap();
    assert!(net.enabled().is_empty(), "the guard says no");
    net.extend(inbox, [1, 2]);
    assert!(
        !net.transition_status(sum).unwrap().enabled,
        "and tokens do not change its mind"
    );

    net.set_param("open", true).unwrap();
    net.fire_and_wait(sum).unwrap();
    net.fire_and_wait(sum).unwrap();
    let totals: Vec<usize> = net
        .tokens(sums.id())
        .map(|(id, _)| *net.token::<usize>(sums.id(), id).unwrap())
        .collect();
    assert_eq!(totals, [2, 0], "two tokens, then none");
}

/// A reset arc on a keyed place leaves the index empty, as a take of every
/// token would, and a survey leaves it alone.
#[test]
fn a_keyed_place_emptied_by_a_reset_arc_is_empty_to_the_index_too() {
    let mut b = NetBuilder::new();
    let shelf = b.place::<String>("Shelf");
    let read = b.place::<String>("Read");
    let out = b.place::<usize>("Out");
    for place in [shelf, read] {
        b.key(place, "name", |name: &String| name.clone());
    }
    b.seed(shelf, [s("Tea"), s("Jam")]);
    b.seed(read, [s("Map")]);
    b.transition(
        "Clear",
        (
            ResetArc::new(shelf).named("shelf"),
            SurveyArc::new(read).named("read"),
        ),
        (out.named("out"),),
        |all: Vec<Lent<String>>, seen: Vec<&String>| (all.len() + seen.len(),),
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap();

    let anything = Filter::present("name");
    assert_eq!(net.first_match(shelf.id(), &anything).unwrap(), None);
    assert!(net.distinct_values("name", Some(&[shelf.id()])).is_empty());
    assert_eq!(
        net.distinct_values("name", None),
        [petritype::KeyValue::from("Map")],
        "the surveyed token is still indexed"
    );
}

// ----- the tokens handed over, and the events -----------------------------------

/// A survey takes none of what it read: the firing's `Launched` lists each
/// token it read as read, never as taken, full or empty.
#[test]
fn consumed_lists_nothing_a_survey_read() {
    let (mut net, shop) = shop();
    net.record_events(true);
    for running in [&[][..], &[s("10% off"), s("Free shipping")][..]] {
        let promotions = net.extend(shop.promotions, running.to_vec());
        let order = net.put(shop.orders, s("Order 1"));
        net.drain_events().for_each(drop);
        net.step_one().unwrap();
        let events: Vec<Event> = net.drain_events().collect();
        let mut expected = vec![take(0, shop.orders.id(), order)];
        expected.extend(
            promotions
                .iter()
                .map(|&id| read(1, shop.promotions.id(), id)),
        );
        assert!(
            matches!(&events[..], [
                Event::Launched { firing, transition, tokens: Some(tokens), .. },
                Event::Landed { firing: landed, transition: same, produced, .. },
            ]
                if *transition == shop.price_order
                    && same == transition
                    && landed == firing
                    && tokens == &expected
                    && produced.len() == 1 + running.len()),
            "the survey consumed nothing: {events:?}"
        );
    }
}

/// A reset arc lists every token it took in the firing's `Launched`, oldest
/// first, which from an empty place is none: `Go` reads the light, so the
/// cars are all it takes, and the light follows them, read. The example's
/// guard never lets `Go` fire on an empty queue; with the guard left off, it
/// does, and takes nothing.
#[test]
fn consumed_lists_what_a_reset_arc_took_oldest_first() {
    let (mut net, junction) = junction();
    net.record_events(true);
    assert_eq!(net.step_one().unwrap(), Some(junction.change));
    let lamp = ids(&net, junction.light)[0];
    let cars = net.extend(junction.waiting, [s("Car 1"), s("Car 2")]);
    net.drain_events().for_each(drop);
    assert_eq!(net.step_one().unwrap(), Some(junction.go));
    let events: Vec<Event> = net.drain_events().collect();
    let mut expected: Vec<_> = cars
        .iter()
        .map(|&id| take(0, junction.waiting.id(), id))
        .collect();
    expected.push(read(1, junction.light.id(), lamp));
    assert!(
        matches!(&events[..], [
            Event::Launched { firing, transition, tokens: Some(tokens), .. },
            Event::Landed { firing: landed, transition: same, produced, .. },
        ]
            if *transition == junction.go
                && same == transition
                && landed == firing
                && tokens == &expected
                && produced.len() == 2),
        "the cars oldest first, then the light, read: {events:?}"
    );

    let (mut net, junction) = junction_with(UNGUARDED);
    net.record_events(true);
    // The light turns green by its own `Change`: `Light` is not a port.
    net.fire_and_wait(junction.change).unwrap();
    let lamp = ids(&net, junction.light)[0];
    net.drain_events().for_each(drop);
    assert_eq!(net.step_one().unwrap(), Some(junction.go));
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&events[..], [
            Event::Launched { firing, transition, tokens: Some(tokens), .. },
            Event::Landed { firing: landed, transition: same, produced, .. },
        ]
            if *transition == junction.go
                && same == transition
                && landed == firing
                && tokens == &[read(1, junction.light.id(), lamp)]
                && produced.is_empty()),
        "nothing from the empty Waiting: {events:?}"
    );
}

/// A fire that returns at launch says the same in its `Launched`: no
/// surveyed token is taken; each is listed as read.
#[test]
fn launched_reads_a_surveyed_token_and_takes_none() {
    let (mut net, shop) = shop();
    net.record_events(true);
    let promotion = net.extend(shop.promotions, [s("10% off")])[0];
    let order = net.put(shop.orders, s("Order 1"));
    net.drain_events().for_each(drop);

    let firing = net.fire(shop.price_order).unwrap().expect("named");
    assert!(matches!(
        net.drain_events().collect::<Vec<_>>()[..],
        [Event::Launched { tokens: Some(ref tokens), .. }] if tokens == &[
            take(0, shop.orders.id(), order),
            read(1, shop.promotions.id(), promotion),
        ]
    ));
    lands(&mut net, &firing);
    assert_eq!(strings(&net, shop.discounts), ["10% off on Order 1"]);
}

/// A fire that returns at launch says the same in its `Launched`: every
/// token the reset arc took, taken from the place at launch, and then the
/// light, as read. The firing holds a share of the light until it lands,
/// and its transition function runs while it is in flight, as every
/// function does.
#[test]
fn launched_names_the_tokens_a_reset_arc_took() {
    let (mut net, junction) = junction();
    net.record_events(true);
    assert_eq!(net.step_one().unwrap(), Some(junction.change));
    let lamp = ids(&net, junction.light);
    let car = net.put(junction.waiting, s("Car 1"));
    net.drain_events().for_each(drop);
    let firing = net.fire(junction.go).unwrap().expect("named");
    assert_eq!(net.count(junction.waiting.id()), 0, "emptied at launch");
    assert_eq!(ids(&net, junction.light), lamp, "the light left lit");
    assert!(matches!(
        net.drain_events().collect::<Vec<_>>()[..],
        [Event::Launched { tokens: Some(ref tokens), .. }]
            if tokens == &[
                take(0, junction.waiting.id(), car),
                read(1, junction.light.id(), lamp[0]),
            ]
    ));
    lands(&mut net, &firing);
    assert_eq!(strings(&net, junction.passed), ["Car 1"]);
    assert_eq!(ids(&net, junction.light), lamp);
    assert_eq!(colours(&net, junction.light), [Colour::Green]);
}

// ----- readers and takers ---------------------------------------------------------

/// While `Go` is in flight it reads the light, which stays lit: `Change`,
/// which takes it, is enabled and firable and cannot launch, and a fire
/// that returns at launch and one that waits say why, naming `Go`; a step
/// launches nothing and the net's choice passes it over. Once `Go` lands,
/// `Change` is the net's choice. `Go` waits at a gate, so that it is in
/// flight across those calls, each of which lands what has returned.
#[test]
fn change_waits_for_go_to_land_and_then_launches() {
    let going = Gate::new();
    let (mut net, junction) = gated_junction(AS_BUILT, &going);
    net.fire_and_wait(junction.change).unwrap();
    net.put(junction.waiting, s("Car 1"));
    let go = net.fire(junction.go).unwrap().expect("named");

    assert_eq!(net.enabled(), [junction.change], "the light is still there");
    assert!(
        !net.is_quiescent_deep(),
        "holding changes nothing about quiescence"
    );
    for refused in [
        net.fire(junction.change).map(drop),
        net.fire_and_wait(junction.change),
    ] {
        let Err(error) = refused else {
            panic!("Change launched while Go reads the light");
        };
        assert!(
            matches!(
                &error,
                NetError::TokensBeingRead { transition, reader: Some((reader, _)), path, .. }
                    if *transition == junction.change && *reader == junction.go && path.is_empty()
            ),
            "{error}"
        );
        assert_eq!(
            error.to_string(),
            format!(
                "transition \"Change\" waits for a free token: firing {} of transition \"Go\" \
                 reads a token it would take, until it lands, and a firing that takes a token \
                 needs it alone, and one being read is held, shared, until its firing lands. Fire \
                 it again once that firing has landed",
                go.id()
            )
        );
    }
    assert!(net.step().unwrap().is_empty(), "nothing that can launch");
    assert_eq!(net.step_one().unwrap(), None, "Change passed over");
    assert_eq!(
        colours(&net, junction.light),
        [Colour::Green],
        "nothing changed"
    );

    going.open();
    lands(&mut net, &go);
    let change = net.fire(None).unwrap().expect("the net's choice");
    assert_eq!(change.transition(), junction.change);
    assert_eq!(net.count(junction.light.id()), 0, "taken now");
    lands(&mut net, &change);
    assert_eq!(colours(&net, junction.light), [Colour::Amber]);
}

/// A transition function that reads and fails leaves the tokens where they
/// are, and its share goes back as it lands: the light can be taken at
/// once. `Go` waits at a gate, so that it is in flight across the fire
/// refused. A reader cancelled in flight gives its share back too, once its
/// function, which runs on abandoned, has returned.
#[test]
fn a_failed_or_dropped_reader_gives_its_share_back() {
    let going = Gate::new();
    let (mut net, junction) = gated_junction(
        Go {
            guarded: true,
            jammed: true,
        },
        &going,
    );
    net.fire_and_wait(junction.change).unwrap();
    let lamp = ids(&net, junction.light);
    net.put(junction.waiting, s("Car 1"));
    let go = net.fire(junction.go).unwrap().expect("named");
    assert!(net.fire(junction.change).is_err(), "Go reads the light");
    going.open();
    let outcomes = net.wait(&[go]).unwrap();
    assert!(outcomes[0].failure().is_some(), "{outcomes:?}");
    assert_eq!(ids(&net, junction.light), lamp, "the light where it was");
    assert_eq!(net.count(junction.waiting.id()), 1, "the car back");
    net.fire_and_wait(junction.change)
        .expect("the light is free again");
    assert_eq!(colours(&net, junction.light), [Colour::Amber]);

    let going = Gate::new();
    let (mut net, light) = gated_junction(AS_BUILT, &going);
    let returns = Returns::of(&mut net);
    net.fire_and_wait(light.change).unwrap();
    returns.next();
    net.put(light.waiting, s("Car 1"));
    let lamp = ids(&net, light.light);
    let go = net.fire(light.go).unwrap().expect("named");
    going.arrivals(1);
    assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&go));
    assert!(
        go.outcome()
            .and_then(petritype::Outcome::failure)
            .is_some_and(|failed| failed.kind == FailureKind::Cancelled)
    );
    assert_eq!(net.count(light.waiting.id()), 1, "the car back");
    assert_eq!(
        net.token_held_by(light.light.id(), lamp[0])
            .into_iter()
            .map(|holder| (holder.firing, holder.transition, holder.net))
            .collect::<Vec<_>>(),
        [(go.id(), light.go, net.id())],
        "its function still holds the light"
    );
    going.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty(), "its function returned");
    assert!(net.token_held_by(light.light.id(), lamp[0]).is_empty());
    net.fire_and_wait(light.change)
        .expect("the light is free once the reader's function returned");
    assert_eq!(colours(&net, light.light), [Colour::Amber]);
}

/// Readers overlap: two firings read the light at once, and the light
/// cannot be taken until both have landed. Each transition function waits
/// at a gate of its own, so that both are in flight across the fires
/// refused.
#[test]
fn two_readers_of_one_token_overlap() {
    let (going, looking) = (Gate::new(), Gate::new());
    let look_gate = looking.clone();
    let mut b = NetBuilder::new();
    let junction = declare_light_at(&mut b, AS_BUILT, Some(going.clone()));
    let looked = b.place::<String>("Looked");
    let looks = b.place::<()>("Looks");
    b.seed(looks, [()]);
    let look = b
        .transition(
            "Look",
            (
                TakeArc::new(looks).named("looks"),
                ReadArc::new(junction.light).named("light"),
            ),
            (looked.named("looked"),),
            move |_: Lent<()>, light: &Colour| {
                look_gate.pass();
                (format!("{light:?}"),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire_and_wait(junction.change).unwrap();
    net.put(junction.waiting, s("Car 1"));
    let go = net.fire_with(junction.go, ROOM).unwrap().expect("named");
    let seen = net
        .fire_with(look, ROOM)
        .expect("a second reader of the light")
        .expect("named");
    assert!(net.fire(junction.change).is_err());
    going.open();
    lands(&mut net, &go);
    assert!(
        matches!(
            net.fire(junction.change),
            Err(NetError::TokensBeingRead { reader: Some((reader, _)), .. }) if reader == look
        ),
        "Look reads the light still"
    );
    looking.open();
    lands(&mut net, &seen);
    assert_eq!(strings(&net, looked), ["Green"]);
    net.fire_and_wait(junction.change)
        .expect("free once both have landed");
}

// ----- what a reader holds -------------------------------------------------------

/// A survey holds the promotions it was handed, shared, until its firing
/// lands, and not its place: its transition function runs in flight on the
/// promotions as they were at launch, a promotion read cannot be removed
/// meanwhile, and one that starts meanwhile is free and not in its list.
#[test]
fn a_survey_holds_the_promotions_it_was_handed_and_not_its_place() {
    let (mut net, shop) = shop();
    let running = net.extend(shop.promotions, [s("10% off"), s("Free shipping")]);
    net.put(shop.orders, s("Order 1"));
    // Nothing here lands the firing before the test waits for it.
    let firing = net.fire(shop.price_order).unwrap().expect("named");
    assert_eq!(ids(&net, shop.promotions), running, "nothing moved");

    // Meanwhile the first promotion cannot end, and a third starts and ends.
    assert!(matches!(
        net.remove(shop.promotions.id(), running[0]),
        Err(NetError::BeingRead { token, reader: Some((reader, _)), .. })
            if token == running[0] && reader == shop.price_order
    ));
    let third = net.put(shop.promotions, s("Two for one"));
    net.remove(shop.promotions.id(), third)
        .expect("a promotion that started later is free");

    lands(&mut net, &firing);
    assert_eq!(
        strings(&net, shop.discounts),
        ["10% off on Order 1", "Free shipping on Order 1"],
        "the promotions at launch"
    );
    net.remove(shop.promotions.id(), running[0])
        .expect("free once the survey landed");
}

/// A reset arc moves the tokens it takes: its transition function runs on a
/// thread other than the caller's, on the tokens taken at launch.
#[test]
fn a_reset_arc_runs_its_transition_function_on_another_thread() {
    let mut b = NetBuilder::new();
    let waiting = b.place::<String>("Waiting");
    let passed = b.place::<String>("Passed");
    b.port(waiting);
    let caller = std::thread::current().id();
    let wave = b
        .transition(
            "Wave Through",
            (ResetArc::new(waiting).named("waiting"),),
            (passed.named("passed").passing_on("waiting"),),
            move |all: Vec<Lent<String>>| {
                assert_ne!(std::thread::current().id(), caller, "another thread");
                (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();

    net.extend(waiting, [s("Car 1"), s("Car 2")]);
    let firing = net.fire(wave).unwrap().expect("named");
    assert_eq!(net.count(waiting.id()), 0, "emptied at launch");
    net.put(waiting, s("Car 3"));

    lands(&mut net, &firing);
    assert_eq!(strings(&net, passed), ["Car 1", "Car 2"]);
    assert_eq!(strings(&net, waiting), ["Car 3"]);
}

/// A transition with a survey runs under the concurrent driver, its
/// transition function on a worker like any other.
#[test]
fn the_concurrent_driver_runs_the_shop() {
    let (mut net, shop) = shop();
    net.extend(shop.promotions, [s("10% off")]);
    net.extend(shop.orders, [s("Order 1"), s("Order 2"), s("Order 3")]);

    let summary = drivers::run(&mut net, Mode::Concurrent, Limits::default()).unwrap();
    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 3);
    assert_eq!(
        strings(&net, shop.priced),
        ["Order 1", "Order 2", "Order 3"]
    );
    assert_eq!(
        strings(&net, shop.discounts),
        [
            "10% off on Order 1",
            "10% off on Order 2",
            "10% off on Order 3"
        ]
    );
    assert_eq!(strings(&net, shop.promotions), ["10% off"]);
}

// ----- failure --------------------------------------------------------------------

/// A failing `Go` that restores its inputs puts the cars back at the front
/// of `Waiting`, oldest first, with their ids, ahead of one that arrived
/// while the firing was in flight; the light, only read, never left
/// `Light`, and nothing reaches `Passed`.
#[test]
fn a_failing_go_restores_the_cars_oldest_first_with_their_ids() {
    let (mut net, junction) = junction_with(Go {
        guarded: true,
        jammed: true,
    });
    net.record_events(true);
    // The light turns green by its own `Change`: `Light` is not a port.
    assert_eq!(net.step_one().unwrap(), Some(junction.change));
    assert_eq!(colours(&net, junction.light), [Colour::Green]);
    let lamp = ids(&net, junction.light);
    let cars = net.extend(junction.waiting, [s("Car 1"), s("Car 2")]);
    net.drain_events().for_each(drop);

    // A put lands nothing: the firing is in flight until the wait.
    let firing = net.fire(junction.go).unwrap().expect("named");
    let late = net.put(junction.waiting, s("Car 3"));
    let outcomes = net.wait(&[firing]).unwrap();
    assert!(outcomes[0].failure().is_some(), "the signal jams");

    let events: Vec<Event> = net.drain_events().collect();
    // `Change` was the net's first firing, and `Go` its second.
    assert_eq!(
        events.last(),
        Some(&Event::Failed {
            firing: FiringId::new(2),
            transition: junction.go,
            kind: FailureKind::TransitionFunction,
            error: "the signal jammed".into(),
            put_back: vec![
                placed(0, junction.waiting.id(), cars[0]),
                placed(0, junction.waiting.id(), cars[1]),
            ],
            abandoned: false,
            amounts: vec![],
        }),
        "{events:?}"
    );
    assert_eq!(
        ids(&net, junction.waiting),
        [cars[0], cars[1], late],
        "back at the front, oldest first, ids kept"
    );
    assert_eq!(strings(&net, junction.waiting), ["Car 1", "Car 2", "Car 3"]);
    assert_eq!(ids(&net, junction.light), lamp);
    assert_eq!(colours(&net, junction.light), [Colour::Green]);
    assert!(net.tokens(junction.passed.id()).next().is_none());

    // With the guard left off and nobody waiting, the failing firing took
    // nothing and has nothing to put back.
    let (mut net, junction) = junction_with(Go {
        guarded: false,
        jammed: true,
    });
    net.record_events(true);
    net.fire_and_wait(junction.change).unwrap();
    assert_eq!(colours(&net, junction.light), [Colour::Green]);
    let lamp = ids(&net, junction.light);
    net.drain_events().for_each(drop);
    net.fire_and_wait(junction.go).expect_err("still jammed");
    assert!(matches!(
        net.drain_events().collect::<Vec<_>>()[..],
        [
            Event::Launched { tokens: Some(ref tokens), .. },
            Event::Failed { kind: FailureKind::TransitionFunction, ref put_back, .. },
        ] if tokens == &[read(1, junction.light.id(), lamp[0])] && put_back.is_empty()
    ));
    assert_eq!(ids(&net, junction.light), lamp);
    assert_eq!(net.count(junction.waiting.id()), 0);
}

// ----- build checks ---------------------------------------------------------------

/// A survey lends every token where it lies, and a reset arc moves its tokens,
/// so neither clones one: both work on a place that cannot clone its
/// tokens, a nested place among them.
#[test]
fn a_survey_or_a_reset_arc_works_on_a_place_that_cannot_clone() {
    /// A token type that nests no net, so that it may stand in a nested
    /// place.
    #[derive(Debug)]
    struct Hollow;

    impl Nested for Hollow {
        fn nets(&self) -> Vec<(&str, &Net)> {
            Vec::new()
        }
        fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
            Vec::new()
        }
    }

    #[derive(Debug)]
    struct Handle;

    /// The counts in `Out`, in queue order.
    fn counts(net: &Net, out: PlaceRef<usize>) -> Vec<usize> {
        net.tokens(out.id())
            .map(|(id, _)| *net.token::<usize>(out.id(), id).unwrap())
            .collect()
    }

    let mut b = NetBuilder::new();
    let numbers = b.place_no_clone::<u32>("Numbers");
    let out = b.place::<usize>("Out");
    b.seed(numbers, [1, 2, 3]);
    let count = b
        .transition(
            "Count",
            (SurveyArc::new(numbers).named("numbers"),),
            (out.named("out"),),
            |all: Vec<&u32>| (all.len(),),
        )
        .id();
    let mut net = b.build().expect("a survey clones nothing");
    let numbers_before = ids(&net, numbers);
    net.fire_and_wait(count).unwrap();
    assert_eq!(counts(&net, out), [3]);
    assert_eq!(ids(&net, numbers), numbers_before, "surveyed, not touched");

    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Hollow>("Depot");
    let out = b.place::<usize>("Out");
    b.seed(depot, [Hollow, Hollow]);
    let count = b
        .transition(
            "Count",
            (SurveyArc::new(depot).named("depot"),),
            (out.named("out"),),
            |all: Vec<&Hollow>| (all.len(),),
        )
        .id();
    let mut net = b
        .build()
        .expect("a survey of a nested place clones nothing");
    net.fire_and_wait(count).unwrap();
    assert_eq!(counts(&net, out), [2]);
    assert_eq!(net.count(depot.id()), 2, "surveyed, not touched");

    let mut b = NetBuilder::new();
    let handles = b.place_no_clone::<Handle>("Handles");
    let out = b.place::<usize>("Out");
    b.transition(
        "Close",
        (ResetArc::new(handles).named("handles"),),
        (out.named("out"),),
        |all: Vec<Lent<Handle>>| (all.len(),),
    );
    b.build()
        .expect("a reset arc moves its tokens and clones none");
}

/// A reset or a survey arc shares its place with other arcs of its
/// transition: the reset takes what the survey does not see, and a survey
/// beside a take reads what the take leaves.
#[test]
fn a_reset_or_a_survey_arc_reads_its_place_like_any_other_arc() {
    let mut b = NetBuilder::new();
    let waiting = b.place::<String>("Waiting");
    let out = b.place::<String>("Out");
    b.seed(waiting, ["Ann", "Bo"].map(String::from));
    let twice = b
        .transition(
            "Twice",
            (
                ResetArc::new(waiting).named("waiting"),
                SurveyArc::new(waiting).named("waiting_2"),
            ),
            (out.named("out").passing_on("waiting"),),
            |taken: Vec<Lent<String>>, seen: Vec<&String>| {
                assert!(seen.is_empty(), "the reset took every token");
                (taken.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire_and_wait(twice).unwrap();
    assert_eq!(net.count(out.id()), 2);
    assert_eq!(net.count(waiting.id()), 0);

    let mut b = NetBuilder::new();
    let waiting = b.place::<String>("Waiting");
    let out = b.place::<String>("Out");
    b.seed(waiting, ["Ann", "Bo"].map(String::from));
    let twice = b
        .transition(
            "Twice",
            (
                TakeArc::new(waiting).named("waiting"),
                SurveyArc::new(waiting).named("waiting_2"),
            ),
            (out.named("out").passing_on("waiting"),),
            |one: Lent<String>, seen: Vec<&String>| {
                assert_eq!((one.as_str(), seen), ("Ann", vec![&String::from("Bo")]));
                (one.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire_and_wait(twice).unwrap();
    assert_eq!(net.count(waiting.id()), 1);
}

/// A transition whose only input is a reset arc is a source: a reset arc may take
/// nothing, and does not hold its transition back on an empty place. A
/// survey alone is a source as every read is. Beside a take, neither
/// matters: the shop passes both checks. The traffic light's `Go` takes every
/// car and only reads the light, so the source rule names it, guarded or
/// not: the rule reads arcs, not guards, and it is `Go`'s guard, green and
/// someone waiting, that keeps it from firing on an empty queue. Its light
/// is taken from `Light` and written back to it by `Change`, a loop of one
/// take, which the acyclicity check refuses, as it should.
#[test]
fn the_source_rule_does_not_count_a_reset_arc() {
    let mut b = NetBuilder::new();
    b.assert_no_source_transitions();
    let waiting = b.place::<String>("Waiting");
    let passed = b.place::<String>("Passed");
    b.transition(
        "Wave Through",
        (ResetArc::new(waiting).named("waiting"),),
        (passed.named("passed").passing_on("waiting"),),
        |all: Vec<Lent<String>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    );
    assert!(matches!(
        b.build(),
        Err(BuildError::SourceTransition { ref transition, .. }) if transition == "Wave Through"
    ));

    let mut b = NetBuilder::new();
    b.assert_no_source_transitions();
    let promotions = b.place::<String>("Promotions");
    let seen = b.place::<usize>("Seen");
    b.transition(
        "Look",
        (SurveyArc::new(promotions).named("promotions"),),
        (seen.named("seen"),),
        |all: Vec<&String>| (all.len(),),
    );
    assert!(matches!(
        b.build(),
        Err(BuildError::SourceTransition { ref transition, .. }) if transition == "Look"
    ));

    // Left to run, the reset arc alone fires on an empty place, and again.
    let mut b = NetBuilder::new();
    let waiting = b.place::<String>("Waiting");
    let passed = b.place::<String>("Passed");
    let wave = b
        .transition(
            "Wave Through",
            (ResetArc::new(waiting).named("waiting"),),
            (passed.named("passed").passing_on("waiting"),),
            |all: Vec<Lent<String>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    for _ in 0..3 {
        assert_eq!(net.step_one().unwrap(), Some(wave));
    }

    let mut b = NetBuilder::new();
    b.assert_no_source_transitions().assert_acyclic();
    declare_shop(&mut b);
    b.build().expect("Price Order takes the order it waits for");

    for go in [AS_BUILT, UNGUARDED] {
        let mut b = NetBuilder::new();
        b.assert_no_source_transitions();
        declare_light(&mut b, go);
        let error = b.build().unwrap_err();
        assert!(
            matches!(error, BuildError::SourceTransition { ref transition, .. } if transition == "Go"),
            "{error:?}"
        );
    }

    let mut b = NetBuilder::new();
    b.assert_acyclic();
    declare_light(&mut b, AS_BUILT);
    let error = b.build().unwrap_err();
    assert!(
        matches!(error, BuildError::Cycle { ref path, .. }
            if path == &["Change", "Light", "Change"]),
        "{error:?}"
    );
}

/// The acyclicity walk follows the arcs that always take a token: a loop
/// closed only by a reset or a survey arc is not reported, a loop through a
/// take still is.
#[test]
fn the_acyclicity_walk_leaves_reset_and_survey_arcs_out() {
    // `Recycle` takes a ticket and puts back whatever the bin held: a loop
    // through `Bin`, but each firing pays a ticket, and tickets run out.
    let mut b = NetBuilder::new();
    b.assert_acyclic().assert_no_source_transitions();
    let tickets = b.place::<u32>("Tickets");
    let bin = b.place::<u32>("Bin");
    b.seed(tickets, [1, 2]);
    b.seed(bin, [7]);
    b.transition(
        "Recycle",
        (
            TakeArc::new(tickets).named("tickets"),
            ResetArc::new(bin).named("bin"),
        ),
        (bin.named("bin").passing_on("bin"),),
        |_: Lent<u32>, all: Vec<Lent<u32>>| {
            (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
        },
    );
    let mut net = b.build().expect("a loop closed only by a reset arc");
    let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 2, "one firing per ticket");

    let mut b = NetBuilder::new();
    b.assert_acyclic();
    let notes = b.place::<u32>("Notes");
    let tickets = b.place::<u32>("Tickets");
    b.transition(
        "Note",
        (
            TakeArc::new(tickets).named("tickets"),
            SurveyArc::new(notes).named("notes"),
        ),
        (notes.named("notes").passing_on("tickets"),),
        |n: Lent<u32>, _: Vec<&u32>| (n.pass_on(),),
    );
    b.build().expect("a loop closed only by a survey");

    let mut b = NetBuilder::new();
    b.assert_acyclic();
    let bin = b.place::<u32>("Bin");
    b.transition(
        "Churn",
        (ResetArc::new(bin).at_least(1).named("bin"),),
        (bin.named("bin").passing_on("bin"),),
        |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    );
    assert!(matches!(
        b.build(),
        Err(BuildError::Cycle { ref path, .. }) if path == &["Churn", "Bin", "Churn"]
    ));
}

// ----- the read API ---------------------------------------------------------------

/// `TransitionInfo::inputs`, `Net::arcs` and the topology carry the two
/// kinds as they carry the others, with no filter: the survey on the shop,
/// the reset arc on the traffic light.
#[test]
fn the_read_api_carries_the_kinds() {
    let (net, shop) = shop();
    let infos: Vec<_> = net.transitions().collect();
    assert_eq!(
        infos[0].1.inputs,
        [(shop.orders.id(), TAKE), (shop.promotions.id(), SURVEY)]
    );
    assert_eq!(infos[0].1.filters, [None, None]);
    let expected = vec![
        ArcInfo::Input {
            name: "order".to_owned(),
            place: shop.orders.id(),
            transition: shop.price_order,
            kind: TAKE,
            filter: None,
            reaches: Vec::new(),
            cancels_reserved: false,
        },
        ArcInfo::Input {
            name: "promotions".to_owned(),
            place: shop.promotions.id(),
            transition: shop.price_order,
            kind: SURVEY,
            filter: None,
            reaches: Vec::new(),
            cancels_reserved: false,
        },
        ArcInfo::Output {
            name: "priced".to_owned(),
            transition: shop.price_order,
            place: shop.priced.id(),
            count: OutputCount::AsManyAs("order".to_owned()),
            passes_on: Some("order".to_owned()),
        },
        ArcInfo::Output {
            name: "discounts".to_owned(),
            transition: shop.price_order,
            place: shop.discounts.id(),
            count: OutputCount::Range {
                at_least: 0,
                at_most: AtMost::Any,
            },
            passes_on: None,
        },
    ];
    assert_eq!(net.arcs().collect::<Vec<_>>(), expected);
    assert_eq!(net.snapshot().unwrap().arcs().collect::<Vec<_>>(), expected);
    let topology = net.topology();
    assert_eq!(topology.arcs, expected);
    assert_eq!(topology.transitions[0].filters, [None, None]);
    assert_eq!(net.snapshot().unwrap().topology(), topology);

    let (net, junction) = junction();
    let infos: Vec<_> = net.transitions().collect();
    assert_eq!(
        infos[0].1.inputs,
        [(junction.waiting.id(), RESET), (junction.light.id(), READ)]
    );
    assert_eq!(infos[0].1.filters, [None, None]);
    assert_eq!(infos[1].1.inputs, [(junction.light.id(), TAKE)]);
    let input = |name: &str, place: PlaceId, transition, kind| ArcInfo::Input {
        name: name.to_owned(),
        place,
        transition,
        kind,
        filter: None,
        reaches: Vec::new(),
        cancels_reserved: false,
    };
    let Junction {
        light,
        waiting,
        passed,
        go,
        change,
    } = junction;
    let expected = vec![
        input("cars", waiting.id(), go, RESET),
        input("light", light.id(), go, READ),
        ArcInfo::Output {
            name: "passed".to_owned(),
            transition: go,
            place: passed.id(),
            count: OutputCount::AsManyAs("cars".to_owned()),
            passes_on: Some("cars".to_owned()),
        },
        input("light", light.id(), change, TAKE),
        ArcInfo::Output {
            name: "light".to_owned(),
            transition: change,
            place: light.id(),
            count: OutputCount::ONE,
            passes_on: None,
        },
    ];
    assert_eq!(net.arcs().collect::<Vec<_>>(), expected);
    assert_eq!(net.snapshot().unwrap().arcs().collect::<Vec<_>>(), expected);
    let topology = net.topology();
    assert_eq!(topology.arcs, expected);
    assert_eq!(topology.transitions[0].filters, [None, None]);
    assert_eq!(net.snapshot().unwrap().topology(), topology);

    assert!(RESET.consumes() && !RESET.requires_presence());
    assert!(!SURVEY.consumes() && !SURVEY.requires_presence());
    assert!(RESET_AT_LEAST_1.requires_presence() && READ.requires_presence());
}

/// A read arc needs its place non-empty: the survey is the read that does
/// not.
#[test]
fn a_read_waits_where_a_survey_does_not() {
    let mut b = NetBuilder::new();
    let config = b.place::<u32>("Config");
    let out = b.place::<u32>("Out");
    let read = b
        .transition(
            "Read",
            (ReadArc::new(config).named("config"),),
            (out.named("out"),),
            |n: &u32| (*n,),
        )
        .id();
    let survey = b
        .transition(
            "Survey",
            (SurveyArc::new(config).named("config"),),
            (out.named("out").at_most_any(),),
            |all: Vec<&u32>| (all.into_iter().copied().collect::<Vec<_>>(),),
        )
        .id();
    let net = b.build().unwrap();
    assert_eq!(net.enabled(), [survey]);
    assert!(!net.transition_status(read).unwrap().enabled);
}

#[cfg(feature = "serde")]
mod json {
    use super::*;
    use petritype::serde_json::{self, json};

    /// A reset arc and a survey serialise as what they do and how many:
    /// every token, with no least.
    #[test]
    fn the_two_kinds_serialise_as_what_they_do_and_how_many() {
        assert_eq!(
            [RESET, SURVEY].map(|kind| serde_json::to_value(kind).unwrap()),
            [
                json!({"does": "take", "list_of": "all", "at_least": 0}),
                json!({"does": "read", "list_of": "all", "at_least": 0})
            ]
        );
    }

    /// The topology writes the kinds on their arcs, with no `filter` and
    /// no `filters`: the survey on the shop, the reset arc on the traffic light.
    #[test]
    fn the_topology_serialises_the_kinds() {
        let (net, _) = shop();
        let topology = serde_json::to_value(net.topology()).unwrap();
        assert_eq!(
            topology["arcs"],
            json!([
                {"arc": "input", "name": "order", "place": 0, "transition": 0,
                 "does": "take"},
                {"arc": "input", "name": "promotions", "place": 1, "transition": 0,
                 "does": "read", "list_of": "all", "at_least": 0},
                {"arc": "output", "name": "priced", "transition": 0, "place": 2,
                 "count": {"as_many_as": "order"}, "passes_on": "order"},
                {"arc": "output", "name": "discounts", "transition": 0, "place": 3,
                 "count": {"at_least": 0, "at_most": "any"}},
            ])
        );
        assert!(
            topology["transitions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|transition| transition.get("filters").is_none())
        );

        // `Light` is place 0, `Waiting` 1 and `Passed` 2; `Go` empties place
        // 1 and reads place 0, and `Change` takes from and writes to place 0.
        let (net, _) = junction();
        let topology = serde_json::to_value(net.topology()).unwrap();
        assert_eq!(
            topology["arcs"],
            json!([
                {"arc": "input", "name": "cars", "place": 1, "transition": 0,
                 "does": "take", "list_of": "all", "at_least": 0},
                {"arc": "input", "name": "light", "place": 0, "transition": 0,
                 "does": "read"},
                {"arc": "output", "name": "passed", "transition": 0, "place": 2,
                 "count": {"as_many_as": "cars"}, "passes_on": "cars"},
                {"arc": "input", "name": "light", "place": 0, "transition": 1,
                 "does": "take"},
                {"arc": "output", "name": "light", "transition": 1, "place": 0},
            ])
        );
        assert!(
            topology["transitions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|transition| transition.get("filters").is_none())
        );
    }
}
