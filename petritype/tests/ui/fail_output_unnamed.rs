//! Every output arc is named: a transition's outputs are places with their
//! names, `out.named("doubled")`, and a bare place handle is no output arc.

use petritype::{Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.transition("Double", (TakeArc::new(inbox).named("n"),), (out,), |n: Lent<u32>| (*n * 2,));
}
