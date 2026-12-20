//! A transition function that changes what it captured, which makes it
//! `FnMut`.
//!
//! A function keeps no state between firings: what it must remember is a
//! token, which a save holds and a drawing shows, so a function is `Fn`.

use petritype::{Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");

    let mut total = 0_u32;
    b.transition("Running total", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), move |n: Lent<u32>| {
        total += *n;
        (total,)
    });
}
