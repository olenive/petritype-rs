//! An inhibitor arc reads nothing, so it fills no field of a wiring.

use petritype::{InhibitorArc, Inputs, NetBuilder};

#[derive(Inputs)]
struct Order {
    alarm: (),
}

fn main() {
    let mut b = NetBuilder::new();
    let alarms = b.place::<u32>("Alarms");
    let out = b.place::<u32>("Out");
    b.transition(
        "Ship",
        (OrderArcs { alarm: InhibitorArc::new(alarms) },),
        (out.named("shipped"),),
        |_o: Order| (1,),
    );
}
