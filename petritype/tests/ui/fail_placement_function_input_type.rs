//! A placement function whose parameter is not what the transition function
//! returns.
//!
//! The two halves are composed before `transition()` sees them, so the
//! mismatch is between `make_a_ball`'s return type and the closure's
//! parameter type, and it is reported where the transition function is
//! declared.
//!
//! Every type in the declaration is this crate's own, so that the expected
//! message does not depend on how rustc chooses to spell a standard-library
//! path, which it does differently once the `serde` feature brings more
//! paths into scope.

use petritype::{Lent, NetBuilder, Placement, PlacementFunction, TakeArc};

#[derive(Debug, Clone)]
struct Paint(u8);

#[derive(Debug, Clone)]
struct Ball(u8);

fn make_a_ball(paint: Lent<'_, Paint>) -> Ball {
    Ball(paint.0)
}

fn main() {
    let mut b = NetBuilder::new();
    let paint = b.place::<Paint>("Paint");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");

    // `make_a_ball` returns a `Ball`, so the placement function is handed a
    // `Ball`, not a `Paint`.
    let balls = (red.named("red"), blue.named("blue"));
    let to_red = balls.0.arc_ref();
    b.transition(
        "Make a Ball",
        (TakeArc::new(paint).named("paint"),),
        balls,
        make_a_ball.placement_function("to_red", move |paint: Paint| {
            Placement::new().along(&to_red, Ball(paint.0))
        }),
    );
}
