//! A subnet place holds a net and no tokens: its handle is a `SubnetRef`, which
//! is no `PlaceRef`. A read arc made from it reads the whole subnet, which is
//! always one net, so it declares no list. Every other arc reaches the subnet
//! through the handles `port_of` gives for its ports.

use petritype::{InhibitorArc, Lent, NetBuilder, ReadArc, ResetArc, SurveyArc, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let level = b.subnet_place("Level 3", NetBuilder::new().build().unwrap());

    b.transition("Rob", (TakeArc::new(level).named("level"),), (inbox.named("inbox"),), |n: Lent<u32>| (*n,));
    b.transition("Stuff", (TakeArc::new(inbox).named("inbox"),), (level.named("level"),), |n: Lent<u32>| (*n,));
    let _ = ResetArc::new(level);
    let _ = SurveyArc::new(level);
    let _ = InhibitorArc::new(level);
    let _ = ReadArc::new(level).list_of(2);
    b.transition("Look", (ReadArc::new(level).named("level"),), (), |_: &u32| {});
}
