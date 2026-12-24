//! A placement function that answers its outputs in another form: a tuple,
//! one slot per output arc, as a transition function would.
//!
//! A placement function answers a `Placement` and nothing else; results by
//! position, by name or by type are the transition function's, with no
//! placement function.

use petritype::{Lent, NetBuilder, PlacementFunction, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let small = b.place::<u32>("Small");
    let large = b.place::<u32>("Large");

    b.transition(
        "Sort",
        (TakeArc::new(inbox).named("inbox"),),
        (small.named("small").at_most(1), large.named("large").at_most(1)),
        (|n: Lent<u32>| *n).placement_function("by_size", |n: u32| {
            if n < 10 { (Some(n), None) } else { (None, Some(n)) }
        }),
    );
}
