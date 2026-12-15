//! A `ResetArc` with `at_least(1)` hands over every token at once, so its parameter is a
//! `Vec<T>`; asking for a single `T` is the mistake this catches.

use petritype::{NetBuilder, ResetArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");

    b.transition("Not a batch", (ResetArc::new(inbox).at_least(1).named("inbox"),), (out.named("out"),), |n: u32| (n,));
}
