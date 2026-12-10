//! A struct of arcs with a field left out: the ordinary error, which names
//! the field. `pass_inputs_every_field.rs` is the same wiring complete.

use petritype::{Inputs, Lent, NetBuilder, TakeArc};

#[derive(Debug, Clone)]
struct Order(u32);

#[derive(Debug, Clone)]
struct Promo(u32);

#[derive(Inputs)]
struct Pricing<'a> {
    order: Lent<'a, Order>,
    promos: Vec<Promo>,
}

fn price(p: Pricing<'_>) -> (Order,) {
    (Order(p.order.0 - p.promos.len() as u32),)
}

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<Order>("Orders");
    let _promos = b.place::<Promo>("Promotions");
    let priced = b.place::<Order>("Priced");

    b.transition(
        "Price Order",
        (PricingArcs { order: TakeArc::new(orders) },),
        (priced.named("priced"),),
        price,
    );
}
