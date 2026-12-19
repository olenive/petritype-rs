//! The `Distribution` output form.
//!
//! The question it answers is "which of these arcs, *this* time?". Neither
//! order nor type can say, because the places the arcs go into are the same
//! type and the answer is in the data, so the author names the output arc by
//! its handle and the engine checks it, before it writes anything.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use petritype::{
    Distribution, DistributionError, Does, Event, FailureKind, FiringId, InputToken, Lent, Net,
    NetBuilder, NetError, OutputArc, OutputArcRef, OutputDistribution, OutputFault, OutputRefused,
    Outputs, PassOn, PlaceId, PlaceRef, PlacedToken, ResetArc, Routed, TakeArc, TokenId,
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

/// The output arcs `red`, `blue` and `other` into three places of balls, at
/// most one ball each, and their handles.
type Arcs = (OutputArc<Ball>, OutputArc<Ball>, OutputArc<Ball>);
fn ball_arcs(places: [PlaceRef<Ball>; 3]) -> (Arcs, [OutputArcRef<Ball>; 3]) {
    let [red, blue, other] = places;
    let arcs = (
        red.named("red").at_most(1),
        blue.named("blue").at_most(1),
        other.named("other").at_most(1),
    );
    let handles = [arcs.0.arc_ref(), arcs.1.arc_ref(), arcs.2.arc_ref()];
    (arcs, handles)
}

/// The arc a ball of `color` goes along: red, blue, or the third for any
/// other colour.
fn by_color<'a>(handles: &'a [OutputArcRef<Ball>], color: &str) -> &'a OutputArcRef<Ball> {
    match color {
        "red" => &handles[0],
        "blue" => &handles[1],
        _ => &handles[2],
    }
}

#[test]
fn a_body_may_name_the_arc_each_token_goes_along() {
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
    let (arcs, handles) = ball_arcs([red, blue, other]);
    let make = b
        .transition(
            "Make a Ball",
            (TakeArc::new(paint).named("paint"),),
            arcs,
            move |color: Lent<String>| {
                let ball = make_a_ball(color);
                Distribution::new().along(by_color(&handles, &ball.color), ball)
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
    let (arcs, handles) = ball_arcs([red, blue, other]);
    b.transition(
        "Make a Ball",
        (TakeArc::new(paint).named("paint"),),
        arcs,
        make_a_ball.output_distribution(move |ball: Ball| {
            Distribution::new().along(by_color(&handles, &ball.color), ball)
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
    let mut net = b.build().expect("one output arc for the payload type");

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
    let (to_red, to_blue) = (red.named("red").at_most(1), blue.named("blue").at_most(1));
    let handles = [to_red.arc_ref(), to_blue.arc_ref()];
    let make = b
        .transition(
            "Make a Ball",
            (TakeArc::new(paint).named("paint"),),
            (to_red, to_blue),
            (|color: Lent<String>| -> Result<Ball, Refused> {
                match color.as_str() {
                    "red" | "blue" => Ok(make_a_ball(color)),
                    _ => Err(Refused),
                }
            })
            .output_distribution(move |ball: Ball| {
                counted.fetch_add(1, Ordering::Relaxed);
                let arc = &handles[usize::from(ball.color != "red")];
                Distribution::new().along(arc, ball)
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
fn push_fans_one_batch_out_over_several_arcs() {
    let mut b = NetBuilder::new();
    let paint = b.place::<String>("Paint");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    let other = b.place::<Ball>("Other");
    b.seed(
        paint,
        ["red", "blue", "red", "teal"].map(String::from).to_vec(),
    );
    let arcs = (
        red.named("red").at_most_as_many_as("paint"),
        blue.named("blue").at_most_as_many_as("paint"),
        other.named("other").at_most_as_many_as("paint"),
    );
    let handles = [arcs.0.arc_ref(), arcs.1.arc_ref(), arcs.2.arc_ref()];
    b.transition(
        "Make balls",
        (ResetArc::new(paint).at_least(1).named("paint"),),
        arcs,
        move |colors: Vec<Lent<String>>| {
            // How many pairs there are is known only now, which is what
            // `push` is for.
            let mut distribution = Distribution::new();
            for color in colors {
                let ball = make_a_ball(color);
                distribution.push(by_color(&handles, &ball.color), ball);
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
fn several_tokens_along_one_arc_land_in_order_with_fresh_ids() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [3]);
    let spread = out.named("out").at_most_any();
    let to_out = spread.arc_ref();
    b.transition(
        "Spread",
        (TakeArc::new(inbox).named("inbox"),),
        (spread,),
        move |n: Lent<u32>| {
            let mut distribution = Distribution::new();
            for step in 0..*n {
                distribution.push(&to_out, step);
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

/// `Deal` deals the cards 0 to 11 along the arcs `a`, `b` and `c`, into
/// `A`, `B` and `C`, declared in that order, its list naming `c`, `b` and
/// `a` in turn. They land arc by arc as declared, each arc's cards in the
/// order given, and their ids are minted, and the `Landed` lists them, in
/// that order.
#[test]
fn tokens_land_arc_by_arc_and_each_arc_s_in_the_order_given() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let places = [
        b.place::<u32>("A"),
        b.place::<u32>("B"),
        b.place::<u32>("C"),
    ];
    b.seed(inbox, [12]);
    let arcs = (
        places[0].named("a").at_most_any(),
        places[1].named("b").at_most_any(),
        places[2].named("c").at_most_any(),
    );
    let handles = [arcs.0.arc_ref(), arcs.1.arc_ref(), arcs.2.arc_ref()];
    b.transition(
        "Deal",
        (TakeArc::new(inbox).named("inbox"),),
        arcs,
        move |cards: Lent<u32>| {
            let mut distribution = Distribution::new();
            for card in 0..*cards {
                distribution.push(&handles[2 - (card % 3) as usize], card);
            }
            distribution
        },
    );
    let mut net = b.build().expect("a distribution needs no routing table");
    net.record_events(true);

    net.step_one().expect("this body cannot fail");

    let dealt: Vec<Vec<u32>> = places
        .iter()
        .map(|place| values::<u32>(&net, place.id()))
        .collect();
    assert_eq!(dealt, [[2, 5, 8, 11], [1, 4, 7, 10], [0, 3, 6, 9]]);
    let Event::Landed { produced, .. } = landed(&mut net) else {
        unreachable!("`landed` finds a Landed")
    };
    let arc_by_arc: Vec<PlacedToken> = places
        .iter()
        .enumerate()
        .flat_map(|(arc, place)| {
            ids(&net, place.id())
                .into_iter()
                .map(move |id| placed(arc, place.id(), id))
        })
        .collect();
    assert_eq!(produced, arc_by_arc);
    let minted: Vec<TokenId> = produced.iter().map(|token| token.id).collect();
    assert!(minted.is_sorted(), "minted as they land: {minted:?}");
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

/// `Make` has the output arcs `red`, into `Red`, and `blue`, into `Blue`,
/// declared in that order, and its result gives a blue ball, a red one and
/// a navy one, in that order, by its body or by an output distribution
/// function. They land arc by arc as declared, red first, then blue and
/// navy in the order given; their ids are minted in that order, and the
/// `Landed` lists them so.
#[test]
fn landed_names_the_arc_and_the_place_of_each_distributed_token() {
    for by in [By::Body, By::Function] {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let red = b.place::<Ball>("Red");
        let blue = b.place::<Ball>("Blue");
        b.seed(inbox, [1]);
        let (to_red, to_blue) = (red.named("red"), blue.named("blue").count(2));
        let (red_arc, blue_arc) = (to_red.arc_ref(), to_blue.arc_ref());
        let distribute = move |_: u32| {
            Distribution::new()
                .along(&blue_arc, Ball::new("blue"))
                .along(&red_arc, Ball::new("red"))
                .along(&blue_arc, Ball::new("navy"))
        };
        let inputs = (TakeArc::new(inbox).named("inbox"),);
        let make = match by {
            By::Body => b.transition("Make", inputs, (to_red, to_blue), move |n: Lent<u32>| {
                distribute(*n)
            }),
            By::Function => b.transition(
                "Make",
                inputs,
                (to_red, to_blue),
                (|n: Lent<u32>| *n).output_distribution(distribute),
            ),
        }
        .id();
        let mut net = b.build().expect("a distribution needs no routing table");
        net.record_events(true);

        let consumed = ids(&net, inbox.id());
        net.step_one().expect("this body cannot fail");

        assert_eq!(colors(&net, red.id()), ["red"], "{by:?}");
        assert_eq!(colors(&net, blue.id()), ["blue", "navy"], "{by:?}");
        let (reds, blues) = (ids(&net, red.id()), ids(&net, blue.id()));
        let minted = [reds[0], blues[0], blues[1]];
        assert!(
            minted.is_sorted() && !minted.contains(&consumed[0]),
            "new ids, minted arc by arc: {minted:?}, {by:?}"
        );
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
                    produced: vec![
                        placed(0, red.id(), reds[0]),
                        placed(1, blue.id(), blues[0]),
                        placed(1, blue.id(), blues[1]),
                    ],
                    note: None,
                },
            ],
            "{by:?}"
        );
    }
}

/// How a transition's result is given: by its body, or by an output
/// distribution function after it.
#[derive(Debug, Clone, Copy)]
enum By {
    Body,
    Function,
}

/// Which output arc of `Paint` the transition `Make` sends a ball along.
#[derive(Debug, Clone, Copy)]
enum Stray {
    /// `elsewhere`, into `Elsewhere`, a place `Make` has no arc into.
    IntoAnotherPlace,
    /// `painted`, into `Red`, where `Make` has an arc of another name.
    IntoItsPlace,
}

/// `Make` takes one of `Inbox`'s two tokens and sends a red ball along its
/// own output arc `red` into `Red`, then a stray one along an output arc of
/// `Paint`, given `by` its body or by an output distribution function. Gives
/// the net, `Make`, and the places `Inbox`, `Red` and `Elsewhere`.
fn making(by: By, stray: Stray) -> (Net, petritype::TransitionId, [PlaceId; 3]) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let paints = b.place::<u32>("Paints");
    let red = b.place::<Ball>("Red");
    // Declared in the net, but not an output of `Make`.
    let elsewhere = b.place::<Ball>("Elsewhere");
    b.seed(inbox, [1, 2]);
    let (to_elsewhere, painted) = (elsewhere.named("elsewhere"), red.named("painted"));
    let to_stray = match stray {
        Stray::IntoAnotherPlace => to_elsewhere.arc_ref(),
        Stray::IntoItsPlace => painted.arc_ref(),
    };
    b.transition(
        "Paint",
        (TakeArc::new(paints).named("paints"),),
        (to_elsewhere, painted),
        |_: Lent<u32>| (Ball::new("green"), Ball::new("red")),
    );
    let to_red = red.named("red");
    let own = to_red.arc_ref();
    // The good pair comes first on purpose: if resolution did not happen
    // before the writes, this ball would already be in Red.
    let distribute = move |_: u32| {
        Distribution::new()
            .along(&own, Ball::new("red"))
            .along(&to_stray, Ball::new("stray"))
    };
    let inputs = (TakeArc::new(inbox).named("inbox"),);
    let make = match by {
        By::Body => b.transition("Make", inputs, (to_red,), move |n: Lent<u32>| {
            distribute(*n)
        }),
        By::Function => b.transition(
            "Make",
            inputs,
            (to_red,),
            (|n: Lent<u32>| *n).output_distribution(distribute),
        ),
    }
    .id();
    let net = b.build().expect("a distribution needs no routing table");
    (net, make, [inbox.id(), red.id(), elsewhere.id()])
}

#[test]
fn an_arc_of_another_transition_fails_the_whole_firing() {
    for by in [By::Body, By::Function] {
        for stray in [Stray::IntoAnotherPlace, Stray::IntoItsPlace] {
            let (mut net, make, [inbox, red, elsewhere]) = making(by, stray);
            let (arc, place, name) = match stray {
                Stray::IntoAnotherPlace => ("elsewhere", elsewhere, "Elsewhere"),
                Stray::IntoItsPlace => ("painted", red, "Red"),
            };
            let case = format!("{by:?}, {stray:?}");
            net.record_events(true);

            let consumed = ids(&net, inbox)[0];
            let Err(NetError::FiringFailed(failure)) = net.fire_and_wait(make) else {
                panic!("one pair names an arc of another transition: {case}")
            };
            assert_eq!(failure.transition, make, "{case}");
            assert_eq!(
                failure.error.downcast_ref::<DistributionError>(),
                Some(&DistributionError::NotAnOutputArc {
                    transition: make,
                    transition_name: String::from("Make"),
                    arc: String::from(arc),
                    place,
                    name: String::from(name),
                }),
                "{case}"
            );

            assert_eq!(net.count(red), 0, "the valid pair was not written: {case}");
            assert_eq!(net.count(elsewhere), 0, "{case}");
            assert_eq!(net.counts().landed, 0, "a failed firing is not a firing");
            let firing = FiringId::new(1);
            assert_eq!(
                timeless(net.drain_events()),
                [
                    Event::Launched {
                        firing,
                        transition: make,
                        launched_at: UNTIMED,
                        tokens: Some(vec![take(0, inbox, consumed)]),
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
                            "transition \"Make\" ({make:?}) distributed a token along arc \
                             {arc:?} into place {name:?} ({place:?}), which is not one of its \
                             output arcs"
                        ),
                        put_back: vec![placed(0, inbox, consumed)],
                        abandoned: false,
                    },
                ],
                "{case}"
            );

            // The net is consistent afterwards: the token is back with the
            // other, and the transition fires again (and fails again, which
            // is the body's doing, not the engine's).
            assert_eq!(net.count(inbox), 2, "{case}");
            assert!(net.is_enabled(make), "{case}");
            assert!(net.fire_and_wait(make).is_err(), "{case}");
            assert_eq!(net.count(inbox), 2, "{case}");
        }
    }
}

#[test]
fn a_handle_from_another_net_fails_the_firing_too() {
    // The other net has the same places in the same order, and an arc of
    // the same name: only the stamp tells the two handles apart.
    let mut other = NetBuilder::new();
    let _ = other.place::<u32>("Inbox");
    let foreign = other.place::<Ball>("Red").named("red").arc_ref();
    let _ = other.build().expect("a net of two places");

    for by in [By::Body, By::Function] {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let red = b.place::<Ball>("Red");
        b.seed(inbox, [1]);
        let along = foreign.clone();
        let distribute = move |_: u32| Distribution::new().along(&along, Ball::new("red"));
        let inputs = (TakeArc::new(inbox).named("inbox"),);
        let make = match by {
            By::Body => b.transition("Make", inputs, (red.named("red"),), move |n: Lent<u32>| {
                distribute(*n)
            }),
            By::Function => b.transition(
                "Make",
                inputs,
                (red.named("red"),),
                (|n: Lent<u32>| *n).output_distribution(distribute),
            ),
        }
        .id();
        let mut net = b.build().expect("a distribution needs no routing table");
        net.record_events(true);

        match net.fire_and_wait(make) {
            Err(NetError::FiringFailed(failure)) => {
                let error = failure.error.downcast_ref::<DistributionError>();
                assert_eq!(
                    error,
                    Some(&DistributionError::ForeignArc {
                        transition: make,
                        transition_name: String::from("Make"),
                        arc: String::from("red"),
                        from: foreign.place().net(),
                    }),
                    "{by:?}"
                );
                assert_eq!(
                    error.unwrap().to_string(),
                    format!(
                        "transition \"Make\" ({make:?}) distributed a token along arc \"red\" \
                         into a place of another net"
                    )
                );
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
}

/// Which pairs of `Weigh`'s `Distribution` are at fault.
#[derive(Debug, Clone, Copy)]
enum Faults {
    /// Two along arcs declared on no transition, `two` given before `one`.
    TwoStrays,
    /// New tokens along `b` and then `a`, which pass tokens on.
    TwoNew,
    /// A new token along `a`, then a pair along `two`.
    NewThenStray,
}

/// `Weigh` takes x from `X` and y from `Y`; its output arcs `a`, passing x
/// on into `X`, and `b`, passing y on into `Y`, are declared in that order.
/// Of two pairs at fault, an arc that is not the transition's is found
/// first, in the order the list gives them; then what each arc allows, arc
/// by arc as declared, whatever the order of the list.
#[test]
fn of_two_pairs_at_fault_the_one_named_is_found_in_a_fixed_order() {
    for faults in [Faults::TwoStrays, Faults::TwoNew, Faults::NewThenStray] {
        let mut b = NetBuilder::new();
        let xs = b.place::<u32>("X");
        let ys = b.place::<u32>("Y");
        let strays = b.place::<u32>("Strays");
        b.seed(xs, [1]);
        b.seed(ys, [2]);
        let (to_a, to_b) = (xs.named("a").passing_on("x"), ys.named("b").passing_on("y"));
        let (a, b_arc) = (to_a.arc_ref(), to_b.arc_ref());
        let (one, two) = (strays.named("one").arc_ref(), strays.named("two").arc_ref());
        let weigh = b
            .transition(
                "Weigh",
                (TakeArc::new(xs).named("x"), TakeArc::new(ys).named("y")),
                (to_a, to_b),
                move |_: Lent<u32>, _: Lent<u32>| match faults {
                    Faults::TwoStrays => Distribution::new().along(&two, 5).along(&one, 6),
                    Faults::TwoNew => Distribution::new().along(&b_arc, 7).along(&a, 8),
                    Faults::NewThenStray => Distribution::new().along(&a, 8).along(&two, 5),
                },
            )
            .id();
        let mut net = b.build().expect("a distribution needs no routing table");

        let Err(NetError::FiringFailed(failure)) = net.fire_and_wait(weigh) else {
            panic!("two pairs are at fault: {faults:?}")
        };
        assert_eq!(failure.kind, FailureKind::Unplaced, "{faults:?}");
        let stray = |arc: &str| DistributionError::NotAnOutputArc {
            transition: weigh,
            transition_name: String::from("Weigh"),
            arc: String::from(arc),
            place: strays.id(),
            name: String::from("Strays"),
        };
        match faults {
            Faults::TwoStrays | Faults::NewThenStray => assert_eq!(
                failure.error.downcast_ref::<DistributionError>(),
                Some(&stray("two")),
                "{faults:?}"
            ),
            Faults::TwoNew => {
                let refused = failure
                    .error
                    .downcast_ref::<OutputRefused>()
                    .expect("an output arc's refusal");
                assert_eq!(
                    (refused.arc.as_str(), &refused.why),
                    (
                        "a",
                        &OutputFault::New {
                            passes_on: String::from("x")
                        }
                    )
                );
            }
        }
        assert_eq!((net.count(xs.id()), net.count(ys.id())), (1, 1));
        assert_eq!(net.count(strays.id()), 0);
    }
}

#[test]
fn a_distribution_may_name_the_same_arc_twice_and_repeat_a_type() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    b.seed(inbox, [1]);
    let to_red = red.named("red").count(2);
    let red_arc = to_red.arc_ref();
    b.transition(
        "Make",
        (TakeArc::new(inbox).named("inbox"),),
        (to_red, blue.named("blue").at_most(1)),
        move |_: Lent<u32>| {
            Distribution::new()
                .along(&red_arc, Ball::new("crimson"))
                .along(&red_arc, Ball::new("scarlet"))
        },
    );
    let mut net = b.build().expect("same-typed output places are the point");

    net.step_one().expect("this body cannot fail");
    assert_eq!(colors(&net, red.id()), ["crimson", "scarlet"]);
    assert_eq!(
        net.count(blue.id()),
        0,
        "an output arc a Distribution never names is not a build error"
    );
}

/// A struct of outputs names each arc by its field, so the handle of each,
/// a bare place's and an `OutputArc`'s alike, is had from the struct by the
/// field, with no name written.
#[test]
fn a_struct_of_outputs_gives_the_handle_of_each_field_s_arc() {
    // The struct is never returned here: its struct of outputs is the
    // transition's outputs, and a `Distribution` gives the results.
    #[allow(dead_code)]
    #[derive(Outputs)]
    struct Weighed {
        heavy: Option<PassOn<u32>>,
        light: Option<PassOn<u32>>,
        log: String,
    }

    for by in [By::Body, By::Function] {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let heavy = b.place::<u32>("Heavy");
        let light = b.place::<u32>("Light");
        let log = b.place::<String>("Log");
        b.seed(inbox, [30, 4]);
        let arcs = WeighedArcs {
            heavy: OutputArc::new(heavy).passing_on("weight").at_least(0),
            light: OutputArc::new(light).passing_on("weight").at_least(0),
            log,
        };
        let (to_heavy, to_light, to_log) = (
            arcs.heavy_arc_ref(),
            arcs.light_arc_ref(),
            arcs.log_arc_ref(),
        );
        assert_eq!(
            (to_heavy.name(), to_light.name(), to_log.name()),
            ("heavy", "light", "log")
        );
        assert_eq!((to_heavy.place(), to_log.place()), (heavy, log));
        let distribute = move |weight: PassOn<u32>, kg: u32| {
            let arc = if kg > 10 { &to_heavy } else { &to_light };
            Distribution::new()
                .along(&to_log, format!("weighed {kg}"))
                .along(arc, weight)
        };
        let inputs = (TakeArc::new(inbox).named("weight"),);
        match by {
            By::Body => b.transition("Weigh", inputs, arcs, move |w: Lent<u32>| {
                let kg = *w;
                distribute(w.pass_on(), kg)
            }),
            By::Function => b.transition(
                "Weigh",
                inputs,
                arcs,
                (|w: Lent<u32>| {
                    let kg = *w;
                    (w.pass_on(), kg)
                })
                .output_distribution(move |(weight, kg): (PassOn<u32>, u32)| {
                    distribute(weight, kg)
                }),
            ),
        };
        let mut net = b.build().expect("a struct of outputs");
        let before = ids(&net, inbox.id());

        net.step_one().expect("weighs 30");
        net.step_one().expect("weighs 4");
        assert_eq!(values::<u32>(&net, heavy.id()), [30], "{by:?}");
        assert_eq!(values::<u32>(&net, light.id()), [4], "{by:?}");
        assert_eq!(ids(&net, heavy.id()), before[..1], "passed on, with its id");
        assert_eq!(
            values::<String>(&net, log.id()),
            ["weighed 30", "weighed 4"],
            "{by:?}"
        );
    }
}
