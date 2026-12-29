//! The placement function and the `Placement` it answers.
//!
//! The questions it answers are "which of these arcs, *this* time?" and "in
//! what order?". Neither order nor type can say which, because the places
//! the arcs go into are the same type and the answer is in the data, so the
//! placement function names the output arc by its handle and the engine
//! checks it, before it writes anything. Its tokens land in the order of
//! its list.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    BuildError, Does, Event, FailureKind, FiringId, FunctionUse, Guard, InputToken, Launch, Lent,
    Loan, Named, Net, NetBuilder, NetError, Outcome, OutputArc, OutputArcRef, OutputRefused,
    Outputs, Panicked, PassOn, PlaceId, PlaceRef, PlacedToken, Placement, PlacementError,
    PlacementFunction, ResetArc, TakeArc, TokenId, TransitionId,
};

use crate::support;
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
/// composes a placement function after a transition function uses this one,
/// unchanged.
fn make_a_ball(color: Lent<'_, String>) -> Ball {
    Ball {
        color: (*color).clone(),
    }
}

/// A transition function's failure, erased into [`petritype::FiringFailed`]
/// by the engine.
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
fn an_unchanged_domain_function_is_placed_by_the_function_after_it() {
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
    // `make_a_ball` is taken by name: the placement lives here, beside the
    // net, where the handles are.
    let (arcs, handles) = ball_arcs([red, blue, other]);
    let make = b
        .transition(
            "Make a Ball",
            (TakeArc::new(paint).named("paint"),),
            arcs,
            make_a_ball.placement_function("by_colour", move |ball: Ball| {
                Placement::new().along(by_color(&handles, &ball.color), ball)
            }),
        )
        .id();
    let mut net = b.build().expect("a placement needs no routing table");

    for _ in 0..3 {
        assert_eq!(
            net.step_one().expect("this function cannot fail"),
            Some(make)
        );
    }
    assert_eq!(colors(&net, red.id()), ["red"]);
    assert_eq!(colors(&net, blue.id()), ["blue"]);
    assert_eq!(colors(&net, other.id()), ["green"]);
    assert_eq!(net.counts().landed, 3);
}

#[test]
fn a_fallible_transition_function_lands_its_ok_and_fails_on_its_err() {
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
            .placement_function("by_colour", move |ball: Ball| {
                counted.fetch_add(1, Ordering::Relaxed);
                let arc = &handles[usize::from(ball.color != "red")];
                Placement::new().along(arc, ball)
            }),
        )
        .id();
    let mut net = b.build().expect("a placement needs no routing table");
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
        "an Err never reaches the placement function"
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
                amounts: vec![],
            },
            Event::Failed {
                firing: second,
                transition: make,
                kind: FailureKind::TransitionFunction,
                error: String::from("refused"),
                put_back: vec![placed(0, paint.id(), consumed[0])],
                abandoned: false,
                amounts: vec![],
            },
        ]
    );

    // The net is consistent: the transition is not in flight, and the
    // refused colour is back in its place for it.
    assert!(net.in_flight().is_empty());
    assert_eq!(ids(&net, paint.id()), consumed);
    assert!(net.transition_status(make).unwrap().enabled);
}

/// Where a firing's function and its placement function run.
#[derive(Debug, Clone, Copy)]
enum RunsBy {
    /// Inline, in a `fire`.
    Inline,
    /// On a thread of its own, in a `fire` that waits.
    Thread,
    /// In a run of either mode, the concurrent one on its worker.
    Run(Mode),
}

/// The domain function, which panics for the colour `void`.
fn paint_a_ball(color: Lent<'_, String>) -> Ball {
    if *color == "void" {
        panic!("no paint called void");
    }
    make_a_ball(color)
}

/// `Paint` holding `color`, and `Make a Ball`, whose transition function is
/// [`paint_a_ball`], returning its ball plainly or in an `Ok` where
/// `fallible`, and whose placement function panics for a chartreuse ball.
fn painting(color: &str, fallible: bool, inline: bool) -> (Net, PlaceRef<String>, TransitionId) {
    let mut b = NetBuilder::new();
    let paint = b.place::<String>("Paint");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    let other = b.place::<Ball>("Other");
    b.seed(paint, [String::from(color)]);
    let (arcs, handles) = ball_arcs([red, blue, other]);
    let place = move |ball: Ball| {
        if ball.color == "chartreuse" {
            panic!("no arc for chartreuse");
        }
        let arc = by_color(&handles, &ball.color);
        Placement::new().along(arc, ball)
    };
    let inputs = (TakeArc::new(paint).named("paint"),);
    let mut make = if fallible {
        b.transition(
            "Make a Ball",
            inputs,
            arcs,
            (|color: Lent<String>| -> Result<Ball, Refused> { Ok(paint_a_ball(color)) })
                .placement_function("by_colour", place),
        )
    } else {
        b.transition(
            "Make a Ball",
            inputs,
            arcs,
            (|color: Lent<String>| paint_a_ball(color)).placement_function("by_colour", place),
        )
    };
    if inline {
        make.inline();
    }
    let make = make.id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    (net, paint, make)
}

/// A panic of the placement function fails the firing of its own kind, its
/// paint back, and one of the transition function before it of the
/// transition function's kind, wherever the two run, for a transition
/// function that returns its ball plainly and one that returns it in an
/// `Ok`.
#[test]
fn a_panic_of_the_placement_function_fails_the_firing_of_its_own_kind() {
    let ways = [
        RunsBy::Inline,
        RunsBy::Thread,
        RunsBy::Run(Mode::Sequential),
        RunsBy::Run(Mode::Concurrent),
    ];
    let cases = [
        (
            "chartreuse",
            FailureKind::PlacementFunction,
            "no arc for chartreuse",
        ),
        (
            "void",
            FailureKind::TransitionFunction,
            "no paint called void",
        ),
    ];
    for runs in ways {
        for fallible in [false, true] {
            for (color, kind, message) in cases {
                let case = format!("{runs:?}, fallible {fallible}, {color}");
                let inline = matches!(runs, RunsBy::Inline);
                let (mut net, paint, make) = painting(color, fallible, inline);
                let failed = match runs {
                    RunsBy::Inline | RunsBy::Thread => {
                        let firing = net.fire_with(make, Launch::WAIT).unwrap().unwrap();
                        firing
                            .outcome()
                            .and_then(Outcome::failure)
                            .cloned()
                            .expect(&case)
                    }
                    RunsBy::Run(mode) => match drivers::run(&mut net, mode, Limits::default()) {
                        Err(DriverError::FiringFailed { error, .. }) => *error,
                        other => panic!("{case}: the failure ends the run, not {other:?}"),
                    },
                };
                assert_eq!(failed.kind, kind, "{case}");
                let panicked = failed.error.downcast_ref::<Panicked>().expect("a panic");
                assert_eq!(panicked.message, message, "{case}");
                assert_eq!(values::<String>(&net, paint.id()), [color], "{case}");
                let told: Vec<FailureKind> = net
                    .drain_events()
                    .filter_map(|event| match event {
                        Event::Failed { kind, .. } => Some(kind),
                        _ => None,
                    })
                    .collect();
                assert_eq!(told, [kind], "{case}");
            }
        }
    }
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
        (|colors: Vec<Lent<String>>| colors.into_iter().map(make_a_ball).collect::<Vec<_>>())
            .placement_function("by_colour", move |balls: Vec<Ball>| {
                // How many pairs there are is known only now, which is what
                // `push` is for.
                let mut placement = Placement::new();
                for ball in balls {
                    placement.push(by_color(&handles, &ball.color), ball);
                }
                placement
            }),
    );
    let mut net = b.build().expect("a placement needs no routing table");

    net.step_one().expect("this function cannot fail");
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
        (|n: Lent<u32>| *n).placement_function("count_up", move |n: u32| {
            let mut placement = Placement::new();
            for step in 0..n {
                placement.push(&to_out, step);
            }
            placement
        }),
    );
    let mut net = b.build().expect("a placement needs no routing table");

    let consumed: Vec<TokenId> = net.tokens(inbox.id()).map(|(id, _)| id).collect();
    net.step_one().expect("this function cannot fail");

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
/// `a` in turn. They land in the order of the list, not arc by arc: their
/// ids are minted, and the `Landed` lists them, card by card.
#[test]
fn tokens_land_in_the_order_of_the_list_whatever_the_order_of_the_arcs() {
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
        (|cards: Lent<u32>| *cards).placement_function("deal", move |cards: u32| {
            let mut placement = Placement::new();
            for card in 0..cards {
                placement.push(&handles[2 - (card % 3) as usize], card);
            }
            placement
        }),
    );
    let mut net = b.build().expect("a placement needs no routing table");
    net.record_events(true);

    net.step_one().expect("this function cannot fail");

    let dealt: Vec<Vec<u32>> = places
        .iter()
        .map(|place| values::<u32>(&net, place.id()))
        .collect();
    assert_eq!(dealt, [[2, 5, 8, 11], [1, 4, 7, 10], [0, 3, 6, 9]]);
    let Event::Landed { produced, .. } = landed(&mut net) else {
        unreachable!("`landed` finds a Landed")
    };
    let held: Vec<Vec<TokenId>> = places.iter().map(|place| ids(&net, place.id())).collect();
    let card_by_card: Vec<PlacedToken> = (0..12)
        .map(|card: usize| {
            let arc = 2 - card % 3;
            placed(arc, places[arc].id(), held[arc][card / 3])
        })
        .collect();
    assert_eq!(produced, card_by_card);
    let minted: Vec<TokenId> = produced.iter().map(|token| token.id).collect();
    assert!(minted.is_sorted(), "minted as they land: {minted:?}");
}

#[test]
fn an_empty_placement_fires_and_produces_nothing() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let swallow = b
        .transition(
            "Swallow",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").at_most(1),),
            (|_: Lent<u32>| ()).placement_function("nowhere", |()| Placement::new()),
        )
        .id();
    let mut net = b.build().expect("a placement needs no routing table");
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
                amounts: vec![],
            },
            Event::Landed {
                firing,
                transition: swallow,
                produced: Vec::new(),
                note: None,
                amounts: vec![],
            },
        ]
    );
}

/// `Make` has the output arcs `red`, into `Red`, and `blue`, into `Blue`,
/// declared in that order, and its placement function gives a blue ball, a
/// red one and a navy one, in that order. They land in the order of the
/// list, blue, red, navy; their ids are minted in that order, and the
/// `Landed` lists them so, each with its arc and its place.
#[test]
fn landed_names_the_arc_and_the_place_of_each_placed_token_in_the_order_of_the_list() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    b.seed(inbox, [1]);
    let (to_red, to_blue) = (red.named("red"), blue.named("blue").count(2));
    let (red_arc, blue_arc) = (to_red.arc_ref(), to_blue.arc_ref());
    let make = b
        .transition(
            "Make",
            (TakeArc::new(inbox).named("inbox"),),
            (to_red, to_blue),
            (|n: Lent<u32>| *n).placement_function("blue_red_navy", move |_: u32| {
                Placement::new()
                    .along(&blue_arc, Ball::new("blue"))
                    .along(&red_arc, Ball::new("red"))
                    .along(&blue_arc, Ball::new("navy"))
            }),
        )
        .id();
    let mut net = b.build().expect("a placement needs no routing table");
    net.record_events(true);

    let consumed = ids(&net, inbox.id());
    net.step_one().expect("this function cannot fail");

    assert_eq!(colors(&net, red.id()), ["red"]);
    assert_eq!(colors(&net, blue.id()), ["blue", "navy"]);
    let (reds, blues) = (ids(&net, red.id()), ids(&net, blue.id()));
    let minted = [blues[0], reds[0], blues[1]];
    assert!(
        minted.is_sorted() && !minted.contains(&consumed[0]),
        "new ids, minted in the order of the list: {minted:?}"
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
                amounts: vec![],
            },
            Event::Landed {
                firing,
                transition: make,
                produced: vec![
                    placed(1, blue.id(), blues[0]),
                    placed(0, red.id(), reds[0]),
                    placed(1, blue.id(), blues[1]),
                ],
                note: None,
                amounts: vec![],
            },
        ]
    );
}

/// Which output arc of `Paint` the transition `Make` sends a ball along.
#[derive(Debug, Clone, Copy)]
enum Stray {
    /// `elsewhere`, into `Elsewhere`, a place `Make` has no arc into.
    IntoAnotherPlace,
    /// `painted`, into `Red`, where `Make` has an arc of another name.
    IntoItsPlace,
}

/// `Make` takes one of `Inbox`'s two tokens and its placement function
/// sends a red ball along its own output arc `red` into `Red`, then a stray
/// one along an output arc of `Paint`. Gives the net, `Make`, and the places
/// `Inbox`, `Red` and `Elsewhere`.
fn making(stray: Stray) -> (Net, petritype::TransitionId, [PlaceId; 3]) {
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
    let make = b
        .transition(
            "Make",
            (TakeArc::new(inbox).named("inbox"),),
            (to_red,),
            (|n: Lent<u32>| *n).placement_function("astray", move |_: u32| {
                // The good pair comes first on purpose: if resolution did
                // not happen before the writes, this ball would already be
                // in Red.
                Placement::new()
                    .along(&own, Ball::new("red"))
                    .along(&to_stray, Ball::new("stray"))
            }),
        )
        .id();
    let net = b.build().expect("a placement needs no routing table");
    (net, make, [inbox.id(), red.id(), elsewhere.id()])
}

#[test]
fn an_arc_of_another_transition_fails_the_whole_firing() {
    for stray in [Stray::IntoAnotherPlace, Stray::IntoItsPlace] {
        let (mut net, make, [inbox, red, elsewhere]) = making(stray);
        let (arc, place, name) = match stray {
            Stray::IntoAnotherPlace => ("elsewhere", elsewhere, "Elsewhere"),
            Stray::IntoItsPlace => ("painted", red, "Red"),
        };
        net.record_events(true);

        let consumed = ids(&net, inbox)[0];
        let Err(NetError::FiringFailed(failure)) = net.fire_and_wait(make) else {
            panic!("one pair names an arc of another transition: {stray:?}")
        };
        assert_eq!(failure.transition, make, "{stray:?}");
        assert_eq!(
            failure.error.downcast_ref::<PlacementError>(),
            Some(&PlacementError::NotAnOutputArc {
                transition: make,
                transition_name: String::from("Make"),
                arc: String::from(arc),
                place,
                name: String::from(name),
                pair: 1,
                output_arcs: vec![String::from("red")],
                also: Vec::new()
            }),
            "{stray:?}"
        );

        assert_eq!(
            net.count(red),
            0,
            "the valid pair was not written: {stray:?}"
        );
        assert_eq!(net.count(elsewhere), 0, "{stray:?}");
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
                    amounts: vec![],
                },
                Event::Failed {
                    firing,
                    transition: make,
                    kind: FailureKind::Unplaced,
                    error: format!(
                        "transition \"Make\" ({make:?}): pair 1 of its placement names {arc:?} into \
                         place {name:?} ({place:?}), which is not an output arc of the transition; \
                         its output arcs are \"red\""
                    ),
                    put_back: vec![placed(0, inbox, consumed)],
                    abandoned: false,
                    amounts: vec![],
                },
            ],
            "{stray:?}"
        );

        // The net is consistent afterwards: the token is back with the
        // other, and the transition fires again (and fails again, which is
        // the placement function's doing, not the engine's).
        assert_eq!(net.count(inbox), 2, "{stray:?}");
        assert!(net.transition_status(make).unwrap().enabled, "{stray:?}");
        assert!(net.fire_and_wait(make).is_err(), "{stray:?}");
        assert_eq!(net.count(inbox), 2, "{stray:?}");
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

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let red = b.place::<Ball>("Red");
    b.seed(inbox, [1]);
    let along = foreign.clone();
    let make = b
        .transition(
            "Make",
            (TakeArc::new(inbox).named("inbox"),),
            (red.named("red"),),
            (|n: Lent<u32>| *n).placement_function("abroad", move |_: u32| {
                Placement::new().along(&along, Ball::new("red"))
            }),
        )
        .id();
    let mut net = b.build().expect("a placement needs no routing table");
    net.record_events(true);

    match net.fire_and_wait(make) {
        Err(NetError::FiringFailed(failure)) => {
            let error = failure.error.downcast_ref::<PlacementError>();
            let error = error.expect("the arc is of another net");
            // Its own arc of that name is left out.
            assert!(
                matches!(error, PlacementError::ForeignArc { transition, transition_name, arc, from, pair: 0, output_arcs, also, .. }
                    if *transition == make && transition_name == "Make" && arc == "red"
                        && output_arcs == &["red"]
                        && *from == foreign.place().net() && also.len() == 1),
                "{error:?}"
            );
            let words = format!(
                "transition \"Make\" ({make:?}): pair 0 of its placement names \"red\" into a place of \
                 another net, which is not an output arc of the transition; its output arcs are \
                 \"red\"; also, output arc \"red\" of transition \"Make\" carries exactly 1 \
                 token, and the firing produced 0: "
            );
            assert!(error.to_string().starts_with(&words), "{error}");
        }
        other => panic!("expected a firing failure, got {other:?}"),
    }
    assert_eq!(net.count(red.id()), 0, "nothing was written to this net");
    assert_eq!(net.count(inbox.id()), 1, "the token taken is back");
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

/// Which pairs of `Weigh`'s `Placement` are at fault.
#[derive(Debug, Clone, Copy)]
enum Faults {
    /// Two along arcs declared on no transition, `two` given before `one`.
    TwoStrays,
    /// New tokens along `b` and then two along `a`, which pass one token on each:
    /// of `a` the first reason alone is told.
    TwoNew,
    /// A new token along `a`, then a pair along `two`.
    NewThenStray,
    /// y along `a`, which passes x on, and x along `b`, which passes y on.
    Crossed,
    /// Nothing at all, where `a` and `b` each pass one token on.
    Nothing,
}

/// `Weigh` takes x from `X` and y from `Y`, and its transition function
/// passes both on; its output arcs `a`, passing x on into `X`, and `b`,
/// passing y on into `Y`, are declared in that order. Each pair at fault
/// is told: an arc that is not the transition's first, in the order
/// of the list; then of each output arc, as declared, a token along it that it
/// does not pass on, or else the number it allows. The firing fails and x and y
/// are back.
#[test]
fn each_pair_at_fault_is_told_in_a_fixed_order() {
    for faults in [
        Faults::TwoStrays,
        Faults::TwoNew,
        Faults::NewThenStray,
        Faults::Crossed,
        Faults::Nothing,
    ] {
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
                (|x: Lent<u32>, y: Lent<u32>| (x.pass_on(), y.pass_on())).placement_function(
                    "at_fault",
                    move |(x, y): (PassOn<u32>, PassOn<u32>)| match faults {
                        Faults::TwoStrays => Placement::new().along(&two, 5).along(&one, 6),
                        Faults::TwoNew => {
                            Placement::new().along(&b_arc, 7).along(&a, 8).along(&a, 9)
                        }
                        Faults::NewThenStray => Placement::new().along(&a, 8).along(&two, 5),
                        Faults::Crossed => Placement::new().along(&b_arc, x).along(&a, y),
                        Faults::Nothing => Placement::new(),
                    },
                ),
            )
            .id();
        let mut net = b.build().expect("a placement needs no routing table");

        let Err(NetError::FiringFailed(failure)) = net.fire_and_wait(weigh) else {
            panic!("two pairs are at fault: {faults:?}")
        };
        assert_eq!(failure.kind, FailureKind::Unplaced, "{faults:?}");
        let stray = |pair: usize, arc: &str| PlacementError::NotAnOutputArc {
            transition: weigh,
            transition_name: String::from("Weigh"),
            arc: String::from(arc),
            place: strays.id(),
            name: String::from("Strays"),
            pair,
            output_arcs: vec![String::from("a"), String::from("b")],
            also: Vec::new(),
        };
        // Its token, and then its number.
        let of =
            |arc: &str, words: &str| format!("output arc {arc:?} of transition \"Weigh\" {words}");
        let token = |arc: &str| of(arc, "passes on");
        let number = |arc: &str| of(arc, "carries as many tokens");
        let expected = match faults {
            Faults::TwoStrays => vec![
                stray(0, "two").to_string(),
                stray(1, "one").to_string(),
                number("a"),
                number("b"),
            ],
            Faults::NewThenStray => vec![stray(1, "two").to_string(), token("a"), number("b")],
            Faults::TwoNew | Faults::Crossed => vec![token("a"), token("b")],
            Faults::Nothing => vec![number("a"), number("b")],
        };
        let told = failure.error.to_string();
        let told: Vec<&str> = told.split("; also, ").collect();
        assert_eq!(told.len(), expected.len(), "{faults:?}: {told:#?}");
        for (told, expected) in told.iter().zip(&expected) {
            assert!(
                told.starts_with(expected),
                "{faults:?}: {told:?}, not {expected:?}"
            );
        }
        // The error is the first's own.
        match failure.error.downcast_ref::<OutputRefused>() {
            Some(first) => assert_eq!((first.arc.as_str(), first.also.len()), ("a", 1)),
            None => assert!(failure.error.is::<PlacementError>(), "{faults:?}"),
        }
        assert_eq!((net.count(xs.id()), net.count(ys.id())), (1, 1));
        assert_eq!(net.count(strays.id()), 0);
    }
}

/// `Sort` declares `kept`, which carries one, and `spare`, which may carry
/// none. Two pairs go along arcs of no transition, and leave `kept` short: each
/// such pair is told, in the order of the list, then `kept`'s number, and
/// nothing of `spare`.
#[test]
fn two_pairs_along_no_output_arc_are_told_with_the_arc_they_leave_short() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    let hall = b.place::<u32>("Hall");
    let bin = b.place::<u32>("Bin");
    b.seed(inbox, [1]);
    let strays = [
        bin.named("floor").arc_ref(),
        shelf.named("spares").arc_ref(),
    ];
    let sort = b
        .transition(
            "Sort",
            (TakeArc::new(inbox).named("inbox"),),
            (
                shelf.named("kept"),
                hall.named("spare").at_least(0).at_most(1),
            ),
            (|n: Lent<u32>| *n).placement_function("astray", move |n: u32| {
                Placement::new().along(&strays[0], n).along(&strays[1], n)
            }),
        )
        .id();
    let mut net = b.build().expect("a placement needs no routing table");
    let Err(NetError::FiringFailed(failure)) = net.fire_and_wait(sort) else {
        panic!("two pairs are at fault")
    };
    let told = failure.error.to_string();
    assert_eq!(
        told.split("; also, ").collect::<Vec<_>>(),
        [
            "transition \"Sort\" (TransitionId(0)): pair 0 of its placement names \"floor\" into place \
             \"Bin\" (PlaceId(3)), which is not an output arc of the transition; its output arcs \
             are \"kept\", \"spare\"",
            "transition \"Sort\" (TransitionId(0)): pair 1 of its placement names \"spares\" into \
             place \"Shelf\" (PlaceId(1)), which is not an output arc of the transition; its output \
             arcs are \"kept\", \"spare\"",
            "output arc \"kept\" of transition \"Sort\" carries exactly 1 token, and the firing \
             produced 0: declare the number it produces on the arc, a count, as_many_as, or a \
             range from at_least to at_most, at_most_any or at_most_as_many_as",
        ]
    );
    assert_eq!((net.count(inbox.id()), net.count(shelf.id())), (1, 0));
    assert_eq!(net.count(bin.id()), 0);
}

/// The arcs told are all of the transition's, an amount's among them, or none;
/// and an arc of the name of one of them, into another place, is told apart by
/// its place.
#[test]
fn a_pair_along_no_output_arc_is_told_with_every_arc_there_is() {
    for with_arcs in [true, false] {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let shelf = b.place::<u32>("Shelf");
        let bin = b.place::<u32>("Bin");
        let ink = b.quantitative_place::<f64>("Ink");
        b.seed(inbox, [1]);
        let kept = shelf.named("kept").at_most(1);
        let (own, stray) = (kept.arc_ref(), bin.named("kept").arc_ref());
        let take = (TakeArc::new(inbox).named("inbox"),);
        let sort = if with_arcs {
            let place = move |n: u32| Placement::new().along(&own, n).along(&stray, n);
            b.transition(
                "Sort",
                take,
                (kept,),
                (|n: Lent<u32>| *n).placement_function("astray", place),
            )
            .amount_arc(ink.put(1.0).named("spilt"))
            .id()
        } else {
            let place = move |n: u32| Placement::new().along(&stray, n);
            b.transition(
                "Sort",
                take,
                (),
                (|n: Lent<u32>| *n).placement_function("astray", place),
            )
            .id()
        };
        let mut net = b.build().expect("a placement needs no routing table");
        let Err(NetError::FiringFailed(failure)) = net.fire_and_wait(sort) else {
            panic!("a pair is at fault")
        };
        let (pair, arcs) = match with_arcs {
            true => (1, "\"kept\", \"spilt\""),
            false => (0, "none"),
        };
        assert_eq!(
            failure.error.to_string(),
            format!(
                "transition \"Sort\" (TransitionId(0)): pair {pair} of its placement names \
                 \"kept\" into place \"Bin\" (PlaceId(2)), which is not an output arc of the \
                 transition; its output arcs are {arcs}"
            )
        );
    }
}

#[test]
fn a_placement_may_name_the_same_arc_twice_and_repeat_a_type() {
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
        (|_: Lent<u32>| ()).placement_function("reds", move |()| {
            Placement::new()
                .along(&red_arc, Ball::new("crimson"))
                .along(&red_arc, Ball::new("scarlet"))
        }),
    );
    let mut net = b.build().expect("same-typed output places are the point");

    net.step_one().expect("this function cannot fail");
    assert_eq!(colors(&net, red.id()), ["crimson", "scarlet"]);
    assert_eq!(
        net.count(blue.id()),
        0,
        "an output arc a Placement never names is not a build error"
    );
}

/// A struct of outputs names each arc by its field, so the handle of each,
/// a bare place's and an `OutputArc`'s alike, is had from the struct by the
/// field, with no name written.
#[test]
fn a_struct_of_outputs_gives_the_handle_of_each_field_s_arc() {
    // The struct is never returned here: its struct of outputs is the
    // transition's outputs, and a placement function gives the results.
    #[allow(dead_code)]
    #[derive(Outputs)]
    struct Weighed {
        heavy: Option<PassOn<u32>>,
        light: Option<PassOn<u32>>,
        log: String,
    }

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
    b.transition(
        "Weigh",
        (TakeArc::new(inbox).named("weight"),),
        arcs,
        (|w: Lent<u32>| {
            let kg = *w;
            (w.pass_on(), kg)
        })
        .placement_function("by_weight", move |(weight, kg): (PassOn<u32>, u32)| {
            let arc = if kg > 10 { &to_heavy } else { &to_light };
            Placement::new()
                .along(&to_log, format!("weighed {kg}"))
                .along(arc, weight)
        }),
    );
    let mut net = b.build().expect("a struct of outputs");
    let before = ids(&net, inbox.id());

    net.step_one().expect("weighs 30");
    net.step_one().expect("weighs 4");
    assert_eq!(values::<u32>(&net, heavy.id()), [30]);
    assert_eq!(values::<u32>(&net, light.id()), [4]);
    assert_eq!(ids(&net, heavy.id()), before[..1], "passed on, with its id");
    assert_eq!(
        values::<String>(&net, log.id()),
        ["weighed 30", "weighed 4"]
    );
}

/// `Split` of one placement function, by its name, beside a guard.
fn split(placement: &str, guard: &str) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let to_out = out.named("out").at_most(1);
    let handle = to_out.arc_ref();
    b.transition(
        "Split",
        (TakeArc::new(inbox).named("inbox"),),
        (to_out,),
        (|n: Lent<u32>| *n)
            .placement_function(placement, move |n: u32| Placement::new().along(&handle, n)),
    )
    .guard(Guard::function(guard, ("inbox",), |n: &u32| *n > 0));
    b.build()
}

/// A placement function's name is what the read API, the wire and a
/// drawing know it by; a transition without one has none.
#[test]
fn a_placement_function_is_known_by_its_name() {
    let net = split("route", "positive").expect("one placement function, one guard");
    let (_, info) = net.transitions().next().expect("Split");
    assert_eq!(info.placement_function, Some("route"));
    assert_eq!(
        net.topology().transitions[0].placement_function.as_deref(),
        Some("route")
    );

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.transition(
        "Plain",
        (TakeArc::new(inbox).named("inbox"),),
        (),
        |_: Lent<u32>| (),
    );
    let net = b.build().expect("no placement function");
    let (_, info) = net.transitions().next().expect("Plain");
    assert_eq!(info.placement_function, None);
}

/// A placement function's name is one of the net's function names: a name
/// another function has is refused when the net is built, as two guards of
/// one name are, and so is the empty string and a standard function's name.
#[test]
fn a_placement_function_s_name_is_refused_as_a_guard_s_would_be() {
    assert_eq!(
        split("check", "check").unwrap_err(),
        BuildError::DuplicateFunctionName {
            name: String::from("check"),
            given: Box::new(FunctionUse::GuardOf {
                transition: String::from("Split")
            }),
            first: Box::new(FunctionUse::PlacementOf {
                transition: String::from("Split")
            }),
            why: String::from("is another function"),
            also: Box::default()
        }
    );
    let empty = split("", "positive").unwrap_err();
    assert_eq!(
        empty,
        BuildError::EmptyName {
            what: Named::PlacementOf {
                transition: String::from("Split")
            },
            also: Box::default()
        }
    );
    assert_eq!(
        empty.to_string(),
        "the placement function of transition \"Split\" is named by the empty string: a name \
         has at least one character"
    );
    assert_eq!(
        split("equal", "positive").unwrap_err(),
        BuildError::StandardFunctionName {
            name: String::from("equal"),
            also: Box::default()
        }
    );

    // Two transitions with placement functions of one name are refused, and
    // one function under its one name, given to both, is not.
    let both = |same: bool| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        let to_out = out.named("out").at_most(1);
        let handle = to_out.arc_ref();
        let route = move |n: u32| Placement::new().along(&handle, n);
        let other = to_out.arc_ref();
        b.transition(
            "First",
            (TakeArc::new(inbox).named("inbox"),),
            (to_out,),
            (|n: Lent<u32>| *n).placement_function("route", route.clone()),
        );
        let to_out = out.named("out").at_most(1);
        if same {
            b.transition(
                "Second",
                (TakeArc::new(inbox).named("inbox"),),
                (to_out,),
                (|n: Lent<u32>| *n).placement_function("route", route),
            );
        } else {
            b.transition(
                "Second",
                (TakeArc::new(inbox).named("inbox"),),
                (to_out,),
                (|n: Lent<u32>| *n)
                    .placement_function("route", move |n: u32| Placement::new().along(&other, n)),
            );
        }
        b.build().map(drop)
    };
    assert!(both(true).is_ok(), "one function under its one name");
    assert_eq!(
        both(false).unwrap_err(),
        BuildError::DuplicateFunctionName {
            name: String::from("route"),
            given: Box::new(FunctionUse::PlacementOf {
                transition: String::from("Second")
            }),
            first: Box::new(FunctionUse::PlacementOf {
                transition: String::from("First")
            }),
            why: String::from("is another function"),
            also: Box::default()
        }
    );
}

/// What the transition function of [`split_by`]'s `Split` returns to its
/// placement function, on a thread or async.
#[derive(Clone, Copy, Debug)]
enum Returns {
    Placement,
    PlacementInOk,
    AsyncPlacement,
    AsyncPlacementInOk,
    Value,
}

/// `Split`, whose transition function returns as `returns` says and whose
/// placement function hands on the `Placement` it is handed, or places the
/// value.
fn split_by(returns: Returns) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [4]);
    let to_out = out.named("out").at_most(1);
    let handle = to_out.arc_ref();
    let inputs = (TakeArc::new(inbox).named("inbox"),);
    let passed = |placement: Placement| placement;
    match returns {
        Returns::Placement => {
            b.transition(
                "Split",
                inputs,
                (to_out,),
                (move |n: Lent<u32>| Placement::new().along(&handle, *n))
                    .placement_function("passed", passed),
            );
        }
        Returns::PlacementInOk => {
            b.transition(
                "Split",
                inputs,
                (to_out,),
                (move |n: Lent<u32>| -> Result<Placement, Refused> {
                    Ok(Placement::new().along(&handle, *n))
                })
                .placement_function("passed", passed),
            );
        }
        Returns::AsyncPlacement => {
            b.transition_async(
                "Split",
                inputs,
                (to_out,),
                (move |n: Loan<u32>| {
                    let handle = handle.clone();
                    async move { Placement::new().along(&handle, *n) }
                })
                .placement_function("passed", passed),
            );
        }
        Returns::AsyncPlacementInOk => {
            b.transition_async(
                "Split",
                inputs,
                (to_out,),
                (move |n: Loan<u32>| {
                    let handle = handle.clone();
                    async move { Ok::<_, Refused>(Placement::new().along(&handle, *n)) }
                })
                .placement_function("passed", passed),
            );
        }
        Returns::Value => {
            b.transition(
                "Split",
                inputs,
                (to_out,),
                (|n: Lent<u32>| *n)
                    .placement_function("placed", move |n: u32| Placement::new().along(&handle, n)),
            );
        }
    }
    b.build()
}

/// Only a placement function gives a `Placement`: a transition function
/// that returns one to a placement function that takes it is refused when
/// the net is built, on a thread or async, on its own or in an `Ok`, and
/// the message says what to do. The transition function that returns the
/// value, placed by the placement function, builds and fires.
#[test]
fn a_transition_function_that_returns_a_placement_to_its_placement_function_is_refused() {
    for returns in [
        Returns::Placement,
        Returns::PlacementInOk,
        Returns::AsyncPlacement,
        Returns::AsyncPlacementInOk,
    ] {
        let refused = split_by(returns).expect_err("only a placement function gives one");
        assert_eq!(
            refused,
            BuildError::TransitionFunctionGivesPlacement {
                transition: String::from("Split"),
                also: Box::default()
            },
            "{returns:?}"
        );
        assert_eq!(
            refused.to_string(),
            "the transition function of transition \"Split\" returns a Placement, which only a \
             placement function gives: have the transition function return what its placement \
             function needs, and the placement function answer the Placement"
        );
    }

    let mut net = split_by(Returns::Value).expect("the value, placed by the placement function");
    assert!(net.step_one().expect("Split fires").is_some());
    assert_eq!(net.counts().landed, 1);
}
