//! An inhibitor arc has no least and no reach, and only an inhibitor arc is
//! added on the transition.

use petritype::{InhibitorArc, Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let alarms = b.place::<u32>("Alarms");
    let out = b.place::<u32>("Out");
    let _ = InhibitorArc::new(alarms).at_least(1);
    let _ = InhibitorArc::new(alarms).reaching(["In"]);
    b.transition("Ship", (TakeArc::new(orders).named("order"),), (out.named("shipped"),), |n: Lent<u32>| (*n,))
        .inhibitor(TakeArc::new(alarms).named("taken"));
}
