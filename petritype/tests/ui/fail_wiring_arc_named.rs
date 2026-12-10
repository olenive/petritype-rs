//! In a struct of inputs the field names its arc, so an arc there has no
//! name of its own: a named arc does not fill a field.

use petritype::{Inputs, Lent, NetBuilder, TakeArc};

#[derive(Inputs)]
struct Order<'a> {
    order: Lent<'a, u32>,
}

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let out = b.place::<u32>("Out");
    b.transition(
        "Ship",
        (OrderArcs { order: TakeArc::new(orders).named("order") },),
        (out.named("shipped"),),
        |o: Order<'_>| (*o.order,),
    );
}
