//! Auto-concurrency: a transition declares the most of its
//! firings that may be reserved, in flight or between tries at once, 1
//! unless it says more, and is enabled only while fewer are. Each firing
//! lands or fails as itself, by its id, and the transition is in flight
//! until its last one ends. The
//! enabling degree counts the firings a transition could start now: the
//! launch's own search made again with what each binding found would take
//! set aside, over the tokens free now, up to what auto-concurrency allows.
//!
//! A firing stays in flight until a call that lands lands it, so a
//! transition function whose firing must stay in flight across a `fire` or
//! a `wait` waits at a gate until the test lets it through.

use std::num::NonZeroUsize;

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BuildError, Event, Firing, FiringId, Guard, Launch, Lent, Net, NetBuilder, NetError,
    NotEnabledReason, PlaceRef, ReadArc, TakeArc, TransitionId, Waited,
};

use crate::support;
use support::gate::Gate;

/// Room for every transition function a test here holds in flight at once:
/// no test here is about the thread limit.
const ROOM: Launch = Launch {
    threads: NonZeroUsize::new(8),
    wait: false,
};

/// `transition` fired within [`ROOM`], returning at launch.
fn fire(net: &mut Net, transition: TransitionId) -> Firing {
    net.fire_with(transition, ROOM)
        .expect("it launches")
        .expect("named")
}

/// Waits for `firing`, which lands.
fn lands(net: &mut Net, firing: &Firing) {
    let outcomes = net
        .wait(std::slice::from_ref(firing))
        .expect("a firing of this net");
    assert!(outcomes[0].landed(), "{outcomes:?}");
}

/// `Orders -Cook-> Plates`, `Cook` of auto-concurrency `cooks` (none
/// declared for `None`), and `orders` orders.
fn kitchen(cooks: Option<u32>, orders: u32) -> (Net, TransitionId, PlaceRef<u32>) {
    kitchen_with(cooks, orders, None)
}

/// [`kitchen`], each order's cook waiting at that order's gate, the first
/// order's first: the gates handed back.
fn gated_kitchen(cooks: Option<u32>, orders: u32) -> (Net, TransitionId, PlaceRef<u32>, Vec<Gate>) {
    let gates: Vec<Gate> = (0..orders).map(|_| Gate::new()).collect();
    let (net, cook, plates) = kitchen_with(cooks, orders, Some(gates.clone()));
    (net, cook, plates, gates)
}

fn kitchen_with(
    cooks: Option<u32>,
    orders: u32,
    gates: Option<Vec<Gate>>,
) -> (Net, TransitionId, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let queue = b.place::<u32>("Orders");
    let plates = b.place::<u32>("Plates");
    b.seed(queue, 1..=orders);
    let mut cook = b.transition(
        "Cook",
        (TakeArc::new(queue).named("order"),),
        (plates.named("plate").passing_on("order"),),
        move |n: Lent<u32>| {
            if let Some(gates) = &gates {
                gates[*n as usize - 1].pass();
            }
            (n.pass_on(),)
        },
    );
    if let Some(cooks) = cooks {
        cook.auto_concurrency(cooks);
    }
    let cook = cook.id();
    (b.build().expect("a kitchen"), cook, plates)
}

#[test]
fn an_auto_concurrency_of_zero_is_refused_at_build() {
    let mut b = NetBuilder::new();
    let queue = b.place::<u32>("Orders");
    b.transition(
        "Cook",
        (TakeArc::new(queue).named("order"),),
        (),
        |_: Lent<u32>| {},
    )
    .auto_concurrency(0);
    let refused = b.build().expect_err("no firing could ever start");
    assert!(
        matches!(&refused, BuildError::InvalidAutoConcurrency { transition, .. } if transition == "Cook"),
        "{refused:?}"
    );
    assert!(refused.to_string().contains("\"Cook\""), "{refused}");
}

/// With one firing in flight, a fire is refused as not enabled, saying
/// why.
#[test]
fn by_default_one_firing_is_in_flight_at_a_time() {
    let (mut net, cook, _, gates) = gated_kitchen(None, 2);
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.auto_concurrency, 1);
    assert_eq!(net.topology().transitions[0].auto_concurrency, 1);
    assert_eq!(
        net.transition_status(cook).unwrap().enabling_degree,
        1,
        "two orders, one cook"
    );
    let first = fire(&mut net, cook);
    let status = net.transition_status(cook).unwrap();
    assert!(!status.enabled);
    assert_eq!(status.enabling_degree, 0);
    assert!(!status.waiting_for_free_token, "not enabled at all");
    assert!(matches!(
        net.fire(cook),
        Err(NetError::NotEnabled {
            transition,
            reason,
            ..
        }) if transition == cook
            && *reason == NotEnabledReason::AutoConcurrencyReached { auto_concurrency: 1 }
    ));
    gates[0].open();
    lands(&mut net, &first);
    assert_eq!(net.transition_status(cook).unwrap().enabling_degree, 1);
}

/// Up to its auto-concurrency, firings are in flight at once, and each
/// lands as itself: each order's cook waits at that order's gate, so that
/// the test chooses which firing returns first.
#[test]
fn up_to_its_auto_concurrency_firings_are_in_flight_and_each_lands_as_itself() {
    let (mut net, cook, plates, gates) = gated_kitchen(Some(2), 3);
    net.record_events(true);
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.auto_concurrency, 2);
    assert_eq!(
        net.transition_status(cook).unwrap().enabling_degree,
        2,
        "three orders, two cooks"
    );

    let first = fire(&mut net, cook);
    let status = net.transition_status(cook).unwrap();
    assert!(status.enabled, "one cook is free");
    assert_eq!(status.enabling_degree, 1);
    let second = fire(&mut net, cook);
    let status = net.transition_status(cook).unwrap();
    assert!(!status.enabled, "both cooks are busy, one order waits");
    assert_eq!(status.enabling_degree, 0);
    assert!(matches!(
        net.fire(cook),
        Err(NetError::NotEnabled {
            reason,
            ..
        }) if *reason == NotEnabledReason::AutoConcurrencyReached { auto_concurrency: 2 }
    ));
    assert_eq!(net.in_flight(), [cook], "named once");
    let in_flight = |net: &Net| -> Vec<(FiringId, TransitionId)> {
        net.firings_in_flight()
            .into_iter()
            .map(|each| (each.firing, each.transition))
            .collect()
    };
    assert_eq!(in_flight(&net), [(first.id(), cook), (second.id(), cook)]);
    assert_eq!(net.transition_counts(cook).unended(), 2);

    // The second lands first: each landing is its own firing's, and the
    // transition stays in flight until the last one ends.
    let (first_id, second_id) = (first.id(), second.id());
    gates[1].open();
    lands(&mut net, &second);
    assert!(net.is_in_flight(cook), "the first is still out");
    assert_eq!(in_flight(&net), [(first_id, cook)]);
    assert_eq!(
        net.transition_status(cook).unwrap().enabling_degree,
        1,
        "one cook free, one order left"
    );
    let landed: Vec<FiringId> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Landed { firing, .. } => Some(firing),
            _ => None,
        })
        .collect();
    assert_eq!(landed, [second_id]);
    gates[0].open();
    lands(&mut net, &first);
    assert!(!net.is_in_flight(cook));
    assert!(net.firings_in_flight().is_empty());
    let mut served: Vec<u32> = net
        .tokens(plates.id())
        .map(|(id, _)| *net.token(plates.id(), id).unwrap())
        .collect();
    served.sort_unstable();
    assert_eq!(served, [1, 2], "each order became its own plate");
    assert_eq!(net.transition_counts(cook).landed, 2);
}

/// Two firings of one transition read one token at once: both functions
/// wait at the gate until both have launched.
#[test]
fn two_firings_of_one_transition_may_read_one_token() {
    let gate = Gate::new();
    let waits = gate.clone();
    let mut b = NetBuilder::new();
    let rule = b.place::<u32>("Rule");
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(rule, [10]);
    b.seed(jobs, [1, 2]);
    let apply = b
        .transition(
            "Apply",
            (
                TakeArc::new(jobs).named("job"),
                ReadArc::new(rule).named("rule"),
            ),
            (done.named("done"),),
            move |job: Lent<u32>, rule: &u32| {
                waits.pass();
                (*job * rule,)
            },
        )
        .auto_concurrency(2)
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        net.transition_status(apply).unwrap().enabling_degree,
        2,
        "the rule is read by both, and taken by neither"
    );
    let first = fire(&mut net, apply);
    let second = fire(&mut net, apply);
    assert_eq!(net.transition_counts(apply).unended(), 2, "both at once");
    gate.open();
    let outcomes = net.wait(&[first, second]).unwrap();
    assert!(outcomes.iter().all(Waited::landed), "{outcomes:?}");
    assert_eq!(net.count(done.id()), 2);
    assert_eq!(net.count(rule.id()), 1);
}

/// What a firing in flight holds counts against the degree until it lands,
/// whether its transition function has returned or not: the degree and a
/// switch land nothing.
#[test]
fn the_degree_counts_the_bindings_launches_would_find() {
    // A weight of two: five socks make two pairs, whatever room is left.
    let mut b = NetBuilder::new();
    let socks = b.place::<u32>("Socks");
    let washed = b.place::<(u32, u32)>("Washed");
    b.seed(socks, [1, 2, 3, 4, 5]);
    let wash = b
        .transition(
            "Wash",
            (TakeArc::new(socks).list_of(2).named("pair"),),
            (washed.named("washed"),),
            |pair: Vec<Lent<u32>>| ((*pair[0], *pair[1]),),
        )
        .auto_concurrency(5)
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.transition_status(wash).unwrap().enabling_degree, 2);
    let pair = net.fire(wash).unwrap().expect("named");
    assert_eq!(
        net.transition_status(wash).unwrap().enabling_degree,
        1,
        "three socks left"
    );
    lands(&mut net, &pair);

    // A guard: only pairs of one colour, red red blue red blue, makes two.
    let mut b = NetBuilder::new();
    let socks = b.place::<&'static str>("Socks");
    let washed = b.place::<&'static str>("Washed");
    b.seed(socks, ["red", "red", "blue", "red", "blue"]);
    let wash = b
        .transition(
            "Wash",
            (
                TakeArc::new(socks).named("left"),
                TakeArc::new(socks).named("right"),
            ),
            (washed.named("washed"),),
            |left: Lent<&'static str>, _: Lent<&'static str>| (*left,),
        )
        .guard(Guard::function(
            "same_colour",
            ("left", "right"),
            |left: &&'static str, right: &&'static str| left == right,
        ))
        .auto_concurrency(4)
        .id();
    let net = b.build().unwrap();
    assert_eq!(
        net.transition_status(wash).unwrap().enabling_degree,
        2,
        "red with red, blue with blue"
    );

    // No input: as many as auto-concurrency allows, and none switched off.
    let mut b = NetBuilder::new();
    let ticks = b.place::<()>("Ticks");
    let tick = b
        .transition("Tick", (), (ticks.named("tick"),), || ((),))
        .auto_concurrency(3)
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.transition_status(tick).unwrap().enabling_degree, 3);
    let held = net.fire(tick).unwrap().expect("named");
    assert_eq!(net.transition_status(tick).unwrap().enabling_degree, 2);
    net.switch_off(tick).unwrap();
    assert_eq!(net.transition_status(tick).unwrap().enabling_degree, 0);
    lands(&mut net, &held);
}

/// While every token it would take is being read, a transition is enabled
/// at degree 0, waiting for a free token, and the net's choice passes it
/// over: `Look`'s transition function waits at the gate, so that its
/// firings are in flight across the fires that follow.
#[test]
fn a_transition_whose_tokens_are_all_being_read_waits_for_a_free_token_at_degree_zero() {
    let gate = Gate::new();
    let waits = gate.clone();
    let mut b = NetBuilder::new();
    let light = b.place::<u32>("Light");
    let looks = b.place::<()>("Looks");
    b.seed(light, [1]);
    b.seed(looks, [(), ()]);
    let look = b
        .transition(
            "Look",
            (
                TakeArc::new(looks).named("look"),
                ReadArc::new(light).named("light"),
            ),
            (),
            move |_: Lent<()>, _: &u32| waits.pass(),
        )
        .auto_concurrency(2)
        .id();
    let change = b
        .transition(
            "Change",
            (TakeArc::new(light).named("light"),),
            (),
            |_: Lent<u32>| {},
        )
        .auto_concurrency(2)
        .id();
    let mut net = b.build().unwrap();
    let status = net.transition_status(change).unwrap();
    assert_eq!(status.enabling_degree, 1, "one light to change");
    assert!(!status.waiting_for_free_token);

    let reading = fire(&mut net, look);
    let status = net.transition_status(change).unwrap();
    assert!(status.enabled, "the light is in its place");
    assert_eq!(status.enabling_degree, 0, "and being read");
    assert!(status.waiting_for_free_token);
    let chosen = net
        .fire_with(None, ROOM)
        .unwrap()
        .expect("the net's choice");
    assert_eq!(chosen.transition(), look, "Change is not offered");
    assert!(matches!(
        net.fire(change),
        Err(NetError::TokensBeingRead { transition, .. }) if transition == change
    ));
    gate.open();
    let outcomes = net.wait(&[reading, chosen]).unwrap();
    assert!(outcomes.iter().all(Waited::landed), "{outcomes:?}");
    let status = net.transition_status(change).unwrap();
    assert!(!status.waiting_for_free_token);
    assert_eq!(status.enabling_degree, 1);
}

#[test]
fn the_concurrent_driver_launches_up_to_the_auto_concurrency_before_it_waits() {
    for (cooks, launched_first) in [(None, 1), (Some(3), 3)] {
        let (mut net, _, plates) = kitchen(cooks, 3);
        net.record_events(true);
        net.drain_events().for_each(drop);
        // Three threads, so that three cooks can start.
        let three = Mode::ConcurrentWith {
            threads: std::num::NonZeroUsize::new(3).expect("not zero"),
        };
        let summary = drivers::run(&mut net, three, Limits::default()).unwrap();
        assert!(summary.quiesced);
        assert_eq!(net.count(plates.id()), 3);
        let moments: Vec<&str> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Launched { .. } => Some("launched"),
                Event::Landed { .. } => Some("landed"),
                _ => None,
            })
            .collect();
        let before_any_landed = moments.iter().take_while(|&&m| m == "launched").count();
        assert_eq!(
            before_any_landed, launched_first,
            "auto-concurrency {cooks:?}: {moments:?}"
        );
    }
}
