//! A struct of arcs with every field wired: the transition function takes
//! the struct the wiring was derived from, and the net sees one arc per
//! field, in field order. `fail_inputs_missing_field.rs` leaves one out.

use petritype::{ArcKind, Inputs, Lent, NetBuilder, SurveyArc, TakeArc, Count, Does};

/// A survey arc with no least.
const SURVEY: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::All { at_least: 0, at_most: None },
};
/// A take arc of one token.
const TAKE: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::One,
};

#[derive(Debug, Clone)]
struct Order(u32);

#[derive(Debug, Clone)]
struct Promo(u32);

#[derive(Inputs)]
struct Pricing<'a> {
    order: Lent<'a, Order>,
    promos: Vec<&'a Promo>,
}

fn price(p: Pricing<'_>) -> (Order,) {
    (Order(p.order.0 - p.promos.len() as u32),)
}

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<Order>("Orders");
    let promos = b.place::<Promo>("Promotions");
    let priced = b.place::<Order>("Priced");

    b.transition(
        "Price Order",
        (PricingArcs { order: TakeArc::new(orders), promos: SurveyArc::new(promos) },),
        (priced.named("priced"),),
        price,
    );
    let net = b.build().unwrap();
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(
        info.inputs,
        [(orders.id(), TAKE), (promos.id(), SURVEY)]
    );
}
