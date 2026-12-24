//! A field of a struct of inputs wired to an input of the wrong shape: a
//! `TakeArc` hands over one token, and the field wants every promotion.

use petritype::{Inputs, Lent, NetBuilder, Param, TakeArc};

#[derive(Debug, Clone)]
struct Order(u32);

#[derive(Debug, Clone)]
struct Promo(u32);

#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Prices(u32);

#[derive(Inputs)]
struct Pricing<'a> {
    order: Lent<'a, Order>,
    promos: Vec<Lent<'a, Promo>>,
    prices: Prices,
}

fn price(p: Pricing<'_>) -> (Order,) {
    let off: u32 = p.promos.iter().map(|promo| promo.0).sum();
    (Order(p.order.0 * p.prices.0 - off),)
}

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<Order>("Orders");
    let promos = b.place::<Promo>("Promotions");
    let priced = b.place::<Order>("Priced");
    b.param("prices", Prices(2));

    b.transition(
        "Price Order",
        (PricingArcs { order: TakeArc::new(orders), promos: TakeArc::new(promos), prices: Param::named("prices") },),
        (priced.named("priced"),),
        price,
    );
}
