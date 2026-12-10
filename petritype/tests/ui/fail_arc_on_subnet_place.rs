//! A subnet place holds a net and no tokens, so no arc names it: its handle
//! is a `SubnetRef`, which is no `PlaceRef`. The net around it reaches the
//! subnet through the handles `port_of` gives for its ports.

use petritype::{Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let level = b.subnet_place("Level 3", NetBuilder::new().build().unwrap());

    b.transition("Rob", (TakeArc::new(level).named("level"),), (inbox.named("inbox"),), |n: Lent<u32>| (*n,));
    b.transition("Stuff", (TakeArc::new(inbox).named("inbox"),), (level.named("level"),), |n: Lent<u32>| (*n,));
}
