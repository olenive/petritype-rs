//! The DESIGN §4.5 coloured-balls shape, with the corrections the
//! implementation made to the sketch there: `placement_function` wraps the
//! *transition function* rather than the `TransitionBuilder` (by the time
//! `transition()` returns, the transition function's return type has been
//! erased, and the placement function is handed exactly what the transition
//! function returns), it is named, and a `Placement` is built from its one
//! constructor, `Placement::new().along(&arc, token)`, each output arc
//! named by the handle taken from it, or from a struct of outputs by the
//! field.

use petritype::{Lent, NetBuilder, OutputArc, Outputs, Placement, PlacementFunction, TakeArc};

#[derive(Debug, Clone)]
struct Rubber(u32);

#[derive(Debug, Clone)]
struct Paint(&'static str);

#[derive(Debug, Clone)]
struct Ball {
    color: String,
}

#[derive(Debug, Clone)]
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
        make_a_ball.placement_function("by_colour", move |ball: Ball| {
            let arc = match ball.color.as_str() {
                "red" => &to_red,
                "blue" => &to_blue,
                _ => &to_other,
            };
            Placement::new().along(arc, ball)
        }),
    );

    // A struct of outputs gives the handle of each field's arc, by the
    // field; the transition function returns a pair, which the placement
    // function is handed whole.
    let sorted = SortedArcs {
        ball: red,
        offcuts: OutputArc::new(offcuts).at_most_any(),
    };
    let (to_ball, to_offcuts) = (sorted.ball_arc_ref(), sorted.offcuts_arc_ref());
    b.transition(
        "Sort",
        (TakeArc::new(rubber).named("rubber"), TakeArc::new(paint).named("paint")),
        sorted,
        (|rubber: Lent<Rubber>, paint: Lent<Paint>| (Ball { color: String::from(paint.0) }, Offcut(rubber.0)))
            .placement_function("sort", move |(ball, offcut): (Ball, Offcut)| {
                Placement::new().along(&to_ball, ball).along(&to_offcuts, offcut)
            }),
    );

    // A fallible transition function composes too: the placement function
    // takes what is inside the `Ok`, and an `Err` never reaches it.
    let trimmed = offcuts.named("offcuts");
    let to_offcuts = trimmed.arc_ref();
    b.transition(
        "Trim carefully",
        (TakeArc::new(rubber).named("rubber"),),
        (trimmed,),
        (|rubber: Lent<Rubber>| -> Result<u32, std::num::TryFromIntError> {
            u32::try_from(i64::from(rubber.0))
        })
        .placement_function("trim", move |size: u32| Placement::new().along(&to_offcuts, Offcut(size))),
    );

    let net = b.build().unwrap();
    assert_eq!(net.transitions().count(), 3);
}
