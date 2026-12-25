//! The shop net: orders priced with whatever promotions are running.
//!
//! This is the conformance net `shop` of the shared protocol
//! (`../petritype/PROTOCOL.md` §11), hosted 24/7: its places, transitions,
//! arcs, outputs and token types match its Python twin's,
//! `../petritype/examples/arcs_on_empty_places/shop.py`, so that both
//! runners replay the transcript over it. It depends on `petritype` and `serde` only, so that a runner's
//! example binary can include this file as it is.
//!
//! An [`Order`] is a basket with a subtotal and a shipping charge; a
//! [`Promotion`] takes a percentage off, takes an amount off orders over a
//! minimum, or makes shipping free. Amounts are whole pence. Every place is
//! serializable and starts empty; orders and promotions come in from
//! outside, at the net's two ports, `Orders` and `Promotions`: the net is
//! encapsulated, as every net not declared exposed is.
//!
//! `Price Order` takes the front order and *surveys* `Promotions`: it is
//! handed every promotion running, oldest first, zero or more, and they keep
//! running. An empty `Promotions` does not hold it back ([`SurveyArc`] with
//! no least does not require presence), since a shop with no promotion
//! running still sells things. It gives a [`Receipt`] to `Priced` and one
//! [`Saving`] per promotion that applies to `Savings`, so none when nothing
//! applies.
//!
//! The transition function is a library function, [`price_order`], that
//! names no place and no kind of arc: it takes a [`Pricing`] and returns a
//! [`Priced`], and `#[derive(Inputs)]` and `#[derive(Outputs)]` generate
//! `PricingArcs` and `PricedArcs`, the same fields as structs of arcs,
//! which [`build_shop`] fills. Each field names its arc: `order` and
//! `promotions` in, `priced` and `savings` out.

use petritype::{
    BuildError, Inputs, Lent, Net, NetBuilder, OutputArc, Outputs, PlaceRef, SurveyArc, TakeArc,
    TransitionId,
};
use serde::{Deserialize, Serialize};

/// An order: a basket, its subtotal and its shipping charge, in pence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    /// The order's number, which its savings name.
    pub number: i64,
    /// What was bought.
    pub basket: String,
    /// The price of the basket, in pence.
    pub subtotal: i64,
    /// The shipping charge, in pence.
    pub shipping: i64,
}

/// A promotion: a percentage off, an amount off, or free shipping, for
/// orders whose subtotal reaches its minimum. A field left out of its JSON
/// form takes its default, 0 or `false`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Promotion {
    /// What the shop calls it.
    pub name: String,
    /// The percentage taken off the subtotal.
    #[serde(default)]
    pub percent_off: i64,
    /// The amount taken off, in pence.
    #[serde(default)]
    pub amount_off: i64,
    /// The subtotal an order needs before the promotion applies, in pence.
    #[serde(default)]
    pub minimum: i64,
    /// Whether it takes the shipping charge off.
    #[serde(default)]
    pub free_shipping: bool,
}

impl Promotion {
    /// What this promotion takes off `order`, in pence: nothing below its
    /// minimum; the shipping for free shipping; otherwise its percentage of
    /// the subtotal, rounded down, and its amount.
    pub fn saving(&self, order: &Order) -> i64 {
        if order.subtotal < self.minimum {
            0
        } else if self.free_shipping {
            order.shipping
        } else {
            let percentage = order.subtotal.saturating_mul(self.percent_off);
            percentage.div_euclid(100).saturating_add(self.amount_off)
        }
    }
}

/// What one promotion took off one order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saving {
    /// The order's number.
    pub order: i64,
    /// The promotion's name.
    pub promotion: String,
    /// How much it took off, in pence.
    pub amount: i64,
}

/// An order priced: the order, what each promotion that applied took off,
/// oldest promotion first, and what is left to pay, in pence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub order: Order,
    pub savings: Vec<Saving>,
    pub total: i64,
}

/// What pricing an order is handed.
#[derive(Inputs)]
pub struct Pricing<'a> {
    /// The order to price, taken.
    pub order: Lent<'a, Order>,
    /// Every promotion running, oldest first, possibly none: read where
    /// they lie, and left running.
    pub promotions: Vec<&'a Promotion>,
}

/// What pricing an order gives.
#[derive(Outputs)]
pub struct Priced {
    /// The order's receipt: one token.
    pub priced: Receipt,
    /// One saving per promotion that applied, oldest promotion first:
    /// possibly none.
    pub savings: Vec<Saving>,
}

/// `Price Order`'s transition function: each promotion's saving worked out
/// on the order as it stands, independently of the others, and kept where
/// it is above nothing; the receipt's total never comes to less than
/// nothing. The order goes into its receipt, a new token.
pub fn price_order(p: Pricing<'_>) -> Priced {
    let order: Order = (*p.order).clone();
    let savings: Vec<Saving> = p
        .promotions
        .iter()
        .filter_map(|promotion| {
            let amount = promotion.saving(&order);
            (amount > 0).then(|| Saving {
                order: order.number,
                promotion: promotion.name.clone(),
                amount,
            })
        })
        .collect();
    let saved = savings
        .iter()
        .fold(0_i64, |saved, saving| saved.saturating_add(saving.amount));
    let total = order
        .subtotal
        .saturating_add(order.shipping)
        .saturating_sub(saved)
        .max(0);
    Priced {
        priced: Receipt {
            order,
            savings: savings.clone(),
            total,
        },
        savings,
    }
}

/// The net, its places and its transition.
pub struct Shop {
    pub net: Net,
    /// Orders waiting to be priced: a port.
    pub orders: PlaceRef<Order>,
    /// Promotions running right now, usually none: a port.
    pub promotions: PlaceRef<Promotion>,
    /// One receipt per order priced.
    pub priced: PlaceRef<Receipt>,
    /// One per promotion applied to an order.
    pub savings: PlaceRef<Saving>,
    /// `Price Order`.
    pub price_order: TransitionId,
}

/// The shop: empty everywhere, its transition switched on,
/// no parameters, `Orders` and `Promotions` its ports.
pub fn build_shop() -> Result<Shop, BuildError> {
    let mut b = NetBuilder::new();
    let orders = b.place::<Order>("Orders");
    let promotions = b.place::<Promotion>("Promotions");
    let priced = b.place::<Receipt>("Priced");
    let savings = b.place::<Saving>("Savings");
    // Every place's tokens go over the wire as JSON.
    b.serializable(orders);
    b.serializable(promotions);
    b.serializable(priced);
    b.serializable(savings);
    b.port(orders);
    b.port(promotions);

    let price_order = b
        .transition(
            "Price Order",
            (PricingArcs {
                order: TakeArc::new(orders),
                promotions: SurveyArc::new(promotions),
            },),
            PricedArcs {
                priced,
                savings: OutputArc::new(savings).at_most_any(),
            },
            price_order,
        )
        .id();

    Ok(Shop {
        net: b.build()?,
        orders,
        promotions,
        priced,
        savings,
        price_order,
    })
}
