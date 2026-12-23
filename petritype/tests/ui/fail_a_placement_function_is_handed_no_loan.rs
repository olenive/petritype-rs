//! A placement function is handed what the transition function returned,
//! never a loan of a token taken, so it reaches no net a token carries: a
//! write into one is the transition function's.

use petritype::{Lent, Net, NetBuilder, Placement, PlacementFunction, TakeArc};

fn hand_on(unit: Lent<'_, Net>) -> Lent<'_, Net> {
    unit
}

fn place(_: Lent<'_, Net>) -> Placement {
    Placement::new()
}

fn main() {
    let mut b = NetBuilder::new();
    let field = b.place_nested::<Net>("Field");
    b.transition(
        "File",
        (TakeArc::new(field).reaching(["Orders"]).named("unit"),),
        (),
        hand_on.placement_function("place", place),
    );
}
