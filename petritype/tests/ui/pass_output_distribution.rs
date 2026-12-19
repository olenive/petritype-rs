//! The DESIGN §4.5 coloured-balls shape, with the two corrections the
//! implementation made to the sketch there: `output_distribution` wraps the
//! *body* rather than the `TransitionBuilder` (by the time `transition()`
//! returns, the body's return type has been erased, and the whole point is
//! that the distribution function's return type decides the output form), and
//! a `Distribution` is built from its one constructor,
//! `Distribution::new().along(&arc, token)`, each output arc named by the
//! handle taken from it, or from a struct of outputs by the field.

use petritype::{
    Distribution, Lent, NetBuilder, OutputArc, OutputDistribution, Outputs, Routed, TakeArc,
};

#[derive(Debug, Clone)]
struct Rubber(u32);

#[derive(Debug, Clone)]
struct Paint(&'static str);

#[derive(Debug, Clone)]
struct Ball {
    color: String,
}

#[derive(Debug, Clone, Routed)]
struct Offcut(u32);

/// A struct of outputs, whose fields name its arcs: a bare place for one,
/// an `OutputArc` with what it declares for the other.
#[allow(dead_code)]
#[derive(Outputs)]
struct Sorted {
    ball: Ball,
    offcuts: Vec<Offcut>,
}

/// The domain function, unchanged by the net around it: no `PlaceRef` in
/// sight, and nothing to rewrite when the net is rewired. It is lent what
/// its arcs take.
fn make_a_ball(rubber: Lent<'_, Rubber>, paint: Lent<'_, Paint>) -> Ball {
    let _ = rubber;
    Ball {
        color: String::from(paint.0),
    }
}

fn main() {
    let mut b = NetBuilder::new();
    let rubber = b.place::<Rubber>("Rubber");
    let paint = b.place::<Paint>("Paint");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    let other = b.place::<Ball>("Other");
    let offcuts = b.place::<Offcut>("Offcuts");

    // Each handle is taken from its arc before the arc is handed to the
    // transition.
    let balls = (red.named("red").at_most(1), blue.named("blue").at_most(1), other.named("other").at_most(1));
    let (to_red, to_blue, to_other) = (balls.0.arc_ref(), balls.1.arc_ref(), balls.2.arc_ref());
    b.transition(
        "Make a Ball",
        (TakeArc::new(rubber).named("rubber"), TakeArc::new(paint).named("paint")),
        balls,
        make_a_ball.output_distribution(move |ball: Ball| {
            let arc = match ball.color.as_str() {
                "red" => &to_red,
                "blue" => &to_blue,
                _ => &to_other,
            };
            Distribution::new().along(arc, ball)
        }),
    );

    // A body may also build the `Distribution` itself, when it is written
    // beside the net anyway.
    let balls = (red.named("red").at_most(1), blue.named("blue").at_most(1), other.named("other").at_most(1));
    let (to_red, to_other) = (balls.0.arc_ref(), balls.2.arc_ref());
    b.transition(
        "Make another Ball",
        (TakeArc::new(rubber).named("rubber"), TakeArc::new(paint).named("paint")),
        balls,
        move |_: Lent<Rubber>, paint: Lent<Paint>| {
            let ball = Ball {
                color: String::from(paint.0),
            };
            Distribution::new().along(if paint.0 == "red" { &to_red } else { &to_other }, ball)
        },
    );

    // A struct of outputs gives the handle of each field's arc, by the
    // field.
    let sorted = SortedArcs {
        ball: red,
        offcuts: OutputArc::new(offcuts).at_most_any(),
    };
    let (to_ball, to_offcuts) = (sorted.ball_arc_ref(), sorted.offcuts_arc_ref());
    b.transition(
        "Sort",
        (TakeArc::new(rubber).named("rubber"), TakeArc::new(paint).named("paint")),
        sorted,
        move |rubber: Lent<Rubber>, paint: Lent<Paint>| {
            Distribution::new()
                .along(&to_ball, Ball { color: String::from(paint.0) })
                .along(&to_offcuts, Offcut(rubber.0))
        },
    );

    // The distribution function may return any output form, not only a
    // `Distribution`: a positional tuple ...
    b.transition(
        "Trim",
        (TakeArc::new(rubber).named("rubber"),),
        (offcuts.named("offcuts"),),
        (|rubber: Lent<Rubber>| rubber.0).output_distribution(|size: u32| (Offcut(size),)),
    );

    // ... or a value routed by its type.
    b.transition(
        "Trim again",
        (TakeArc::new(rubber).named("rubber"),),
        (offcuts.named("offcuts"),),
        (|rubber: Lent<Rubber>| rubber.0).output_distribution(|size: u32| Offcut(size)),
    );

    // A fallible body composes too: the function takes what is inside the
    // `Ok`, and an `Err` never reaches it.
    let trimmed = offcuts.named("offcuts");
    let to_offcuts = trimmed.arc_ref();
    b.transition(
        "Trim carefully",
        (TakeArc::new(rubber).named("rubber"),),
        (trimmed,),
        (|rubber: Lent<Rubber>| -> Result<u32, std::num::TryFromIntError> {
            u32::try_from(i64::from(rubber.0))
        })
        .output_distribution(move |size: u32| Distribution::new().along(&to_offcuts, Offcut(size))),
    );

    let net = b.build().unwrap();
    assert_eq!(net.transitions().count(), 6);
}
