//! A placement function that changes what it captured, which makes it
//! `FnMut`.
//!
//! It runs with the transition function, wherever the transition function
//! runs, and keeps no state between firings for the same reasons: it is
//! `Fn` too.

use petritype::{Lent, NetBuilder, Placement, PlacementFunction, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let even = b.place::<u32>("Even");
    let odd = b.place::<u32>("Odd");

    let numbers = (even.named("even"), odd.named("odd"));
    let (to_even, to_odd) = (numbers.0.arc_ref(), numbers.1.arc_ref());
    let mut turn = 0_u32;
    b.transition(
        "Take turns",
        (TakeArc::new(inbox).named("inbox"),),
        numbers,
        (|n: Lent<u32>| *n).placement_function("in_turn", move |n: u32| {
            turn += 1;
            Placement::new().along(if turn % 2 == 0 { &to_even } else { &to_odd }, n)
        }),
    );
}
