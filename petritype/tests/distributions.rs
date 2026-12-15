//! The `Distribution` output form.
//!
//! The question it answers is "which of these places, *this* time?".
//! Neither order nor type can say, because the places that compete are the
//! same type and the answer is in the data, so the author names the place and
//! the engine checks the name, before it writes anything.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use petritype::{
    Distribution, DistributionError, Does, Event, FailureKind, FiringId, InputToken, Lent, Net,
    NetBuilder, NetError, OutputDistribution, PlaceId, PlacedToken, ResetArc, Routed, TakeArc,
    TokenId,
};

mod support;
use support::{UNTIMED, Waiting, timeless};

/// The DESIGN §4.5 coloured balls: three output places of one type, and only
/// the ball's colour to choose between them.
#[derive(Debug, Clone, PartialEq)]
struct Ball {
    color: String,
}

impl Ball {
    fn new(color: &str) -> Ball {
        Ball {
            color: String::from(color),
        }
    }
}

/// The domain function, which knows nothing about places. Every test that
/// composes a distribution function after a body uses this one, unchanged.
fn make_a_ball(color: Lent<'_, String>) -> Ball {
    Ball {
        color: (*color).clone(),
    }
}

/// A payload type for the routed form, to show that a distribution function
/// may return any output form and not only a `Distribution`.
#[derive(Debug, Clone, PartialEq, Routed)]
struct Receipt(u32);

/// A body's failure, erased into [`petritype::FiringFailed`] by the engine.
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// Reads a place back as plain values, oldest first.
fn values<T: Clone + Send + Sync + 'static>(net: &Net, place: PlaceId) -> Vec<T> {
    net.tokens(place)
        .map(|(_, value)| {
            value
                .downcast_ref::<T>()
                .expect("the place holds this type")
                .clone()
        })
        .collect()
}

fn ids(net: &Net, place: PlaceId) -> Vec<TokenId> {
    net.tokens(place).map(|(id, _)| id).collect()
}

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

/// The `Landed` event of the firing just made.
fn landed(net: &mut Net) -> Event {
    net.drain_events()
        .find(|event| matches!(event, Event::Landed { .. }))
        .expect("one firing, one Landed event")
}

/// The colours a place holds, oldest first.
fn colors(net: &Net, place: PlaceId) -> Vec<String> {
    values::<Ball>(net, place)
        .into_iter()
        .map(|ball| ball.color)
        .collect()
}

#[test]
fn a_body_may_name_the_place_each_token_goes_to() {
    let mut b = NetBuilder::new();
    let paint = b.place::<String>("Paint");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    let other = b.place::<Ball>("Other");
    b.seed(
        paint,
        [
            String::from("blue"),
            String::from("green"),
            String::from("red"),
        ],
    );
    let make = b
        .transition(
            "Make a Ball",
            (TakeArc::new(paint).named("paint"),),
            (
                red.named("red").at_most(1),
                blue.named("blue").at_most(1),
                other.named("other").at_most(1),
            ),
            move |color: Lent<String>| {
                let ball = make_a_ball(color);
                let target = match ball.color.as_str() {
                    "red" => red,
                    "blue" => blue,
                    _ => other,
                };
                Distribution::new().to(target, ball)
            },
        )
        .id();
    let mut net = b.build().expect("a distribution needs no routing table");

    for _ in 0..3 {
        assert_eq!(net.step_one().expect("this body cannot fail"), Some(make));
    }
    assert_eq!(colors(&net, red.id()), ["red"]);
    assert_eq!(colors(&net, blue.id()), ["blue"]);
    assert_eq!(colors(&net, other.id()), ["green"]);
    assert_eq!(net.counts().landed, 3);
}

#[test]
fn an_unchanged_domain_function_is_routed_by_the_function_after_it() {
    let mut b = NetBuilder::new();
    let paint = b.place::<String>("Paint");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    let other = b.place::<Ball>("Other");
    b.seed(paint, [String::from("blue")]);
    // `make_a_ball` is the same function as in the test above, taken by name:
    // the routing decision lives here, beside the net, where the handles are.
    b.transition(
        "Make a Ball",
        (TakeArc::new(paint).named("paint"),),
        (
            red.named("red").at_most(1),
            blue.named("blue").at_most(1),
            other.named("other").at_most(1),
        ),
        make_a_ball.output_distribution(move |ball: Ball| {
            let target = match ball.color.as_str() {
                "red" => red,
                "blue" => blue,
                _ => other,
            };
            Distribution::new().to(target, ball)
        }),
    );
    let mut net = b.build().expect("a distribution needs no routing table");

    net.step_one().expect("this body cannot fail");
    assert_eq!(colors(&net, blue.id()), ["blue"]);
    assert_eq!(net.count(red.id()), 0);
    assert_eq!(net.count(other.id()), 0);
}

#[test]
fn a_distribution_function_may_return_a_positional_tuple() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let small = b.place::<u32>("Small");
    let large = b.place::<u32>("Large");
    b.seed(inbox, [2, 40]);
    b.transition(
        "Sort",
        (TakeArc::new(inbox).named("inbox"),),
        (
            small.named("small").at_most(1),
            large.named("large").at_most(1),
        ),
        (|n: Lent<u32>| *n * 2).output_distribution(|doubled: u32| {
            // Two elements, one per output arc, as any positional body would.
            if doubled < 10 {
                (Some(doubled), None)
            } else {
                (None, Some(doubled))
            }
        }),
    );
    let mut net = b.build().expect("a positional form needs no routing table");

    net.step_one().expect("this body cannot fail");
    net.step_one().expect("this body cannot fail");
    assert_eq!(values::<u32>(&net, small.id()), [4]);
    assert_eq!(values::<u32>(&net, large.id()), [80]);
}

#[test]
fn a_distribution_function_may_return_a_routed_value() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let receipts = b.place::<Receipt>("Receipts");
    b.seed(inbox, [7]);
    b.transition(
        "Receipt",
        (TakeArc::new(inbox).named("inbox"),),
        (receipts.named("receipts"),),
        (|n: Lent<u32>| *n + 1).output_distribution(|n: u32| Receipt(n)),
    );
    let mut net = b.build().expect("one output place for the payload type");

    net.step_one().expect("this body cannot fail");
    assert_eq!(values::<Receipt>(&net, receipts.id()), [Receipt(8)]);
}

#[test]
fn a_fallible_body_lands_its_ok_and_fails_on_its_err() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);

    let mut b = NetBuilder::new();
    let paint = b.place::<String>("Paint");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    b.seed(paint, [String::from("red"), String::from("chartreuse")]);
    let make = b
        .transition(
            "Make a Ball",
            (TakeArc::new(paint).named("paint"),),
            (red.named("red").at_most(1), blue.named("blue").at_most(1)),
            (|color: Lent<String>| -> Result<Ball, Refused> {
                match color.as_str() {
                    "red" | "blue" => Ok(make_a_ball(color)),
                    _ => Err(Refused),
                }
            })
            .output_distribution(move |ball: Ball| {
                counted.fetch_add(1, Ordering::Relaxed);
                let target = if ball.color == "red" { red } else { blue };
                Distribution::new().to(target, ball)
            }),
        )
        .id();
    let mut net = b.build().expect("a distribution needs no routing table");
    net.record_events(true);

    assert_eq!(
        net.step_one().expect("the first colour is known"),
        Some(make)
    );
    assert_eq!(colors(&net, red.id()), ["red"]);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert!(matches!(landed(&mut net), Event::Landed { .. }));

    let consumed = ids(&net, paint.id());
    let Err(NetError::FiringFailed(failure)) = net.step_one() else {
        panic!("the second colour is refused")
    };
    assert_eq!(failure.transition, make);
    assert_eq!(failure.error.to_string(), "refused");
    assert_eq!(
        calls.load(Ordering::Relaxed),
        1,
        "an Err never reaches the output distribution function"
    );
    assert_eq!(net.counts().landed, 1, "a failed firing is not a firing");
    let second = FiringId::new(2);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing: second,
                transition: make,
                launched_at: UNTIMED,
                tokens: Some(vec![take(0, paint.id(), consumed[0])]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
            },
            Event::Failed {
                firing: second,
                transition: make,
                kind: FailureKind::Body,
                error: String::from("refused"),
                put_back: vec![placed(0, paint.id(), consumed[0])],
                abandoned: false,
            },
        ]
    );

    // The net is consistent: the transition is not in flight, and the
    // refused colour is back in its place for it.
    assert!(net.in_flight().is_empty());
    assert_eq!(ids(&net, paint.id()), consumed);
    assert!(net.is_enabled(make));
}

#[test]
fn push_fans_one_batch_out_over_several_places() {
    let mut b = NetBuilder::new();
    let paint = b.place::<String>("Paint");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    let other = b.place::<Ball>("Other");
    b.seed(
        paint,
        ["red", "blue", "red", "teal"].map(String::from).to_vec(),
    );
    b.transition(
        "Make balls",
        (ResetArc::new(paint).at_least(1).named("paint"),),
        (
            red.named("red").at_most_as_many_as("paint"),
            blue.named("blue").at_most_as_many_as("paint"),
            other.named("other").at_most_as_many_as("paint"),
        ),
        move |colors: Vec<Lent<String>>| {
            // How many pairs there are is known only now, which is what
            // `push` is for.
            let mut distribution = Distribution::new();
            for color in colors {
                let ball = make_a_ball(color);
                let target = match ball.color.as_str() {
                    "red" => red,
                    "blue" => blue,
                    _ => other,
                };
                distribution.push(target, ball);
            }
            distribution
        },
    );
    let mut net = b.build().expect("a distribution needs no routing table");

    net.step_one().expect("this body cannot fail");
    assert_eq!(colors(&net, red.id()), ["red", "red"]);
    assert_eq!(colors(&net, blue.id()), ["blue"]);
    assert_eq!(colors(&net, other.id()), ["teal"]);
}

#[test]
fn several_tokens_for_one_place_land_in_order_with_fresh_ids() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [3]);
    b.transition(
        "Spread",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").at_most_any(),),
        move |n: Lent<u32>| {
            let mut distribution = Distribution::new();
            for step in 0..*n {
                distribution.push(out, step);
            }
            distribution
        },
    );
    let mut net = b.build().expect("a distribution needs no routing table");

    let consumed: Vec<TokenId> = net.tokens(inbox.id()).map(|(id, _)| id).collect();
    net.step_one().expect("this body cannot fail");

    assert_eq!(values::<u32>(&net, out.id()), [0, 1, 2]);
    let landed: Vec<TokenId> = net.tokens(out.id()).map(|(id, _)| id).collect();
    let mut sorted = landed.clone();
    sorted.sort();
    assert_eq!(landed, sorted, "ids are minted in the order tokens land");
    assert!(
        landed.iter().all(|id| !consumed.contains(id)),
        "a produced token never reuses a consumed id"
    );
}

#[test]
fn an_empty_distribution_fires_and_produces_nothing() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let swallow = b
        .transition(
            "Swallow",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").at_most(1),),
            |_: Lent<u32>| Distribution::new(),
        )
        .id();
    let mut net = b.build().expect("a distribution needs no routing table");
    net.record_events(true);

    let consumed = ids(&net, inbox.id());
    assert_eq!(
        net.step_one().expect("producing nothing is not a failure"),
        Some(swallow)
    );
    assert_eq!(net.count(out.id()), 0);
    assert_eq!(net.counts().landed, 1);
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: swallow,
                launched_at: UNTIMED,
                tokens: Some(vec![take(0, inbox.id(), consumed[0])]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
            },
            Event::Landed {
                firing,
                transition: swallow,
                produced: Vec::new(),
                note: None,
            },
        ]
    );
}

#[test]
fn landed_names_the_place_each_distributed_token_landed_in() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    b.seed(inbox, [1]);
    let make = b
        .transition(
            "Make",
            (TakeArc::new(inbox).named("inbox"),),
            (red.named("red"), blue.named("blue").count(2)),
            move |_: Lent<u32>| {
                Distribution::new()
                    .to(blue, Ball::new("blue"))
                    .to(red, Ball::new("red"))
                    .to(blue, Ball::new("navy"))
            },
        )
        .id();
    let mut net = b.build().expect("a distribution needs no routing table");
    net.record_events(true);

    let consumed = ids(&net, inbox.id());
    net.step_one().expect("this body cannot fail");

    // The order is the order the pairs were added in, across places; Red is
    // the first output arc and Blue the second.
    let produced: Vec<PlacedToken> = {
        let mut blues = ids(&net, blue.id()).into_iter();
        let reds = ids(&net, red.id());
        vec![
            placed(1, blue.id(), blues.next().expect("the first blue")),
            placed(0, red.id(), reds[0]),
            placed(1, blue.id(), blues.next().expect("the second blue")),
        ]
    };
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: make,
                launched_at: UNTIMED,
                tokens: Some(vec![take(0, inbox.id(), consumed[0])]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
            },
            Event::Landed {
                firing,
                transition: make,
                produced,
                note: None,
            },
        ]
    );
}

#[test]
fn a_place_that_is_not_an_output_fails_the_whole_firing() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let red = b.place::<Ball>("Red");
    // Declared in the net, but not an output of the transition below.
    let elsewhere = b.place::<Ball>("Elsewhere");
    b.seed(inbox, [1, 2]);
    let make = b
        .transition(
            "Make",
            (TakeArc::new(inbox).named("inbox"),),
            (red.named("red"),),
            move |_: Lent<u32>| {
                // The good pair comes first on purpose: if resolution did not
                // happen before the writes, this ball would already be in Red.
                Distribution::new()
                    .to(red, Ball::new("red"))
                    .to(elsewhere, Ball::new("stray"))
            },
        )
        .id();
    let mut net = b.build().expect("a distribution needs no routing table");
    net.record_events(true);

    let consumed = ids(&net, inbox.id())[0];
    let Err(NetError::FiringFailed(failure)) = net.step_one() else {
        panic!("one pair names a place it may not")
    };
    assert_eq!(failure.transition, make);
    assert!(matches!(
        failure.error.downcast_ref::<DistributionError>(),
        Some(DistributionError::NotAnOutput { transition, place, .. })
            if *transition == make && *place == elsewhere.id()
    ));

    assert_eq!(net.count(red.id()), 0, "the valid pair was not written");
    assert_eq!(net.count(elsewhere.id()), 0);
    assert_eq!(net.counts().landed, 0, "a failed firing is not a firing");
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: make,
                launched_at: UNTIMED,
                tokens: Some(vec![take(0, inbox.id(), consumed)]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
            },
            Event::Failed {
                firing,
                transition: make,
                kind: FailureKind::Unplaced,
                error: format!(
                    "transition \"Make\" ({make:?}) distributed a token to place \"Elsewhere\" \
                     ({:?}), which is not one of its outputs",
                    elsewhere.id()
                ),
                put_back: vec![placed(0, inbox.id(), consumed)],
                abandoned: false,
            },
        ]
    );

    // The net is consistent afterwards: the token is back with the other,
    // and the transition fires again (and fails again, which is the body's
    // doing, not the engine's).
    assert_eq!(net.count(inbox.id()), 2);
    assert!(net.is_enabled(make));
    assert!(net.step_one().is_err());
    assert_eq!(net.count(inbox.id()), 2);
}

#[test]
fn a_handle_from_another_net_fails_the_firing_too() {
    let mut other = NetBuilder::new();
    let foreign = other.place::<Ball>("Red");
    let _ = other.build().expect("a net of one place");

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    // Place #0 of this net, exactly as `foreign` is place #0 of the other:
    // only the stamp tells them apart.
    let red = b.place::<Ball>("Red");
    b.seed(inbox, [1]);
    let make = b
        .transition(
            "Make",
            (TakeArc::new(inbox).named("inbox"),),
            (red.named("red"),),
            move |_: Lent<u32>| Distribution::new().to(foreign, Ball::new("red")),
        )
        .id();
    let mut net = b.build().expect("a distribution needs no routing table");
    net.record_events(true);

    match net.fire_and_wait(make) {
        Err(NetError::FiringFailed(failure)) => {
            assert!(matches!(
                failure.error.downcast_ref::<DistributionError>(),
                Some(DistributionError::NotAnOutput { place, .. }) if *place == foreign.id()
            ));
        }
        other => panic!("expected a firing failure, got {other:?}"),
    }
    assert_eq!(net.count(red.id()), 0, "nothing was written to this net");
    assert_eq!(net.counts().landed, 0);
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(
            &events[..],
            [
                Event::Launched { .. },
                Event::Failed {
                    kind: FailureKind::Unplaced,
                    ..
                }
            ]
        ),
        "{events:?}"
    );
}

#[test]
fn a_distribution_may_name_the_same_place_twice_and_repeat_a_type() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    b.seed(inbox, [1]);
    b.transition(
        "Make",
        (TakeArc::new(inbox).named("inbox"),),
        (red.named("red").count(2), blue.named("blue").at_most(1)),
        move |_: Lent<u32>| {
            Distribution::new()
                .to(red, Ball::new("crimson"))
                .to(red, Ball::new("scarlet"))
        },
    );
    let mut net = b.build().expect("same-typed output places are the point");

    net.step_one().expect("this body cannot fail");
    assert_eq!(colors(&net, red.id()), ["crimson", "scarlet"]);
    assert_eq!(
        net.count(blue.id()),
        0,
        "an output place a Distribution never names is not a build error"
    );
}
