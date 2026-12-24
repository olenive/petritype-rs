//! A transition function passes a token it was lent on once: `pass_on`
//! takes the loan by value, so passing it on to two outputs does not
//! compile. Two outputs of one value send a copy along one of them.

use petritype::{Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let left = b.place::<u32>("Left");
    let right = b.place::<u32>("Right");

    b.transition(
        "Split",
        (TakeArc::new(inbox).named("n"),),
        (left.named("left"), right.named("right")),
        |n: Lent<u32>| (n.pass_on(), n.pass_on()),
    );
}
