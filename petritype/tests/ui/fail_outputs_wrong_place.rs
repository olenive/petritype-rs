//! A field of a returned struct wired to a place of another type: a `Note`
//! cannot go to a place of orders.

use petritype::{Lent, NetBuilder, Outputs, PassOn, TakeArc};

#[derive(Debug, Clone)]
struct Order(u32);

#[derive(Debug, Clone)]
struct Note(String);

#[derive(Outputs)]
struct Priced {
    order: PassOn<Order>,
    note: Option<Note>,
}

fn price(order: Lent<'_, Order>) -> Priced {
    let note = (order.0 > 100).then(|| Note(String::from("large order")));
    Priced {
        order: order.pass_on(),
        note,
    }
}

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<Order>("Orders");
    let priced = b.place::<Order>("Priced");
    let held = b.place::<Order>("Held");

    b.transition(
        "Price Order",
        (TakeArc::new(orders).named("orders"),),
        PricedArcs { order: priced, note: held },
        price,
    );
}
