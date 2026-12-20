//! More output arcs than the transition function returns values.

use petritype::{Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let first = b.place::<u32>("First");
    let second = b.place::<u32>("Second");

    b.transition(
        "Too few slots",
        (TakeArc::new(inbox).named("inbox"),),
        (first.named("first"), second.named("second")),
        |n: Lent<u32>| (*n,),
    );
}
