//! An input arc in a tuple is named: `TakeArc::new(p)` alone is an arc
//! without its name, which only a struct of inputs takes, whose field names
//! it.

use petritype::{Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.transition("Double", (TakeArc::new(inbox),), (out.named("doubled"),), |n: Lent<u32>| (*n * 2,));
}
