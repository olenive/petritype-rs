//! A transition function with fewer parameters than the transition has
//! input arcs.

use petritype::{Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");

    // Two arcs, one parameter.
    b.transition(
        "Wrong arity",
        (TakeArc::new(inbox).named("inbox"), TakeArc::new(inbox).named("inbox_2")),
        (out.named("out"),),
        |n: Lent<u32>| (*n,),
    );
}
