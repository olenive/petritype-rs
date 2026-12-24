//! An inhibitor arc hands the transition function nothing, so it is no
//! input of a tuple: it is added on the transition.

use petritype::{InhibitorArc, Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let alarms = b.place::<u32>("Alarms");
    let out = b.place::<u32>("Out");
    b.transition(
        "Ship",
        (
            TakeArc::new(orders).named("order"),
            InhibitorArc::new(alarms).named("no_alarm"),
        ),
        (out.named("shipped"),),
        |order: Lent<u32>, _alarm: ()| (*order,),
    );
}
