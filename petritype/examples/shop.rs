//! Shop: a survey arc, which reads a place that may be empty (DESIGN §4.4),
//! and a library function wired into a net by field name (DESIGN §4.4,
//! §4.5).
//!
//! The conformance net `shop` of the shared protocol (`PROTOCOL.md` §11),
//! which lives in [`net`] so that a runner can carry the same file. A shop
//! prices orders as they come in, applying whatever promotions are running;
//! a shop with no promotion running still sells things.
//!
//! `Price Order` reads `Promotions` through a [`SurveyArc`]: every
//! promotion, zero or more, lent where it lies, none consumed. The arc does
//! not hold its transition back on an empty place, which is the point:
//! without it the transition needs an "empty twin" guarded on the place
//! being empty, and a transition reading *k* such places needs 2^*k* of
//! them. A reset arc, which takes every token and also accepts an empty
//! place, is the traffic light's (`examples/traffic_light.rs`).
//!
//! The transition function, [`price_order`](net::price_order), takes a
//! struct of inputs and returns a struct of outputs that name no place and
//! no kind of arc; `#[derive(Inputs)]` and `#[derive(Outputs)]` make the
//! structs of arcs the net fills, and each field names its arc. Its result
//! goes along two arcs: a receipt to `Priced`, and one saving per promotion
//! that applies to `Savings`, so several tokens along one arc, or none,
//! which that arc declares (`OutputArc::new(savings).at_most_any()`).
//!
//! `main` runs the example day of the shared transcript
//! `07_shop.json`: an order priced with nothing running, then
//! three promotions and a second order, which two of them apply to. The
//! tests below hold the day, the net's shape, what the survey
//! does to the event log, and the tokens' JSON forms.
//!
//! [`SurveyArc`]: petritype::SurveyArc

// A crate root's `mod` looks beside it, so the path is spelled out: the net
// lives in `shop/net.rs`, the file a runner's example can include too.
#[path = "shop/net.rs"]
mod net;

use std::error::Error;

use petritype::{Firing, Launch, Net, Outcome, PlaceRef, TransitionId};

use net::{Order, Promotion, Receipt, Shop, build_shop};

/// The promotions the shop knows how to run.
fn promotions() -> [Promotion; 3] {
    let none = Promotion {
        name: String::new(),
        percent_off: 0,
        amount_off: 0,
        minimum: 0,
        free_shipping: false,
    };
    [
        Promotion {
            name: "10% off".to_owned(),
            percent_off: 10,
            ..none.clone()
        },
        Promotion {
            name: "£5 off orders over £30".to_owned(),
            amount_off: 500,
            minimum: 3000,
            ..none.clone()
        },
        Promotion {
            name: "Free shipping".to_owned(),
            free_shipping: true,
            ..none
        },
    ]
}

/// Order `number` of `basket`, priced as the shop prices its baskets, with
/// the shop's shipping charge.
fn order(number: i64, basket: &str) -> Order {
    let subtotal = match basket {
        "Tea for two" => 1200,
        "Teapot" => 2800,
        _ => 4500,
    };
    Order {
        number,
        basket: basket.to_owned(),
        subtotal,
        shipping: 450,
    }
}

/// The values in a place, in queue order.
fn values<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .filter_map(|(token, _)| net.token::<T>(place.id(), token).cloned())
        .collect()
}

/// Whole pence as pounds: `1250` is `£12.50`.
fn money(pence: i64) -> String {
    format!("£{}.{:02}", pence / 100, pence % 100)
}

/// Takes one maximal step of `net` and waits for its firings to end: the
/// transitions it fired, in launch order, and a firing that failed as the
/// error.
fn step(net: &mut Net) -> Result<Vec<TransitionId>, Box<dyn Error>> {
    let firings = net.step_with(Launch::WAIT)?;
    if let Some(failed) = firings
        .iter()
        .find_map(|firing| firing.outcome().and_then(Outcome::failure))
    {
        return Err(failed.clone().into());
    }
    Ok(firings.iter().map(Firing::transition).collect())
}

/// The example day on a fresh shop: an order with nothing running, then
/// the three promotions and a second order. With one order in at a time,
/// every step fires `Price Order` once, and after them nothing is enabled.
fn day(shop: &mut Shop) -> Result<(), Box<dyn Error>> {
    shop.net.put(shop.orders, order(1, "Tea for two"));
    if step(&mut shop.net)? != [shop.price_order] {
        return Err("the first order is not priced".into());
    }
    shop.net.extend(shop.promotions, promotions());
    if !shop.net.enabled().is_empty() {
        return Err("promotions alone made something enabled".into());
    }
    shop.net.put(shop.orders, order(2, "Teapot"));
    if step(&mut shop.net)? != [shop.price_order] {
        return Err("the second order is not priced".into());
    }
    let fired = step(&mut shop.net)?;
    if !fired.is_empty() {
        return Err(format!("nothing should fire, {fired:?} did").into());
    }
    Ok(())
}

/// A receipt in one line.
fn describe(receipt: &Receipt) -> String {
    let order = &receipt.order;
    let savings: Vec<String> = receipt
        .savings
        .iter()
        .map(|saving| format!("{} −{}", saving.promotion, money(saving.amount)))
        .collect();
    let savings = if savings.is_empty() {
        String::from("no promotion")
    } else {
        savings.join(", ")
    };
    format!(
        "Order {} ({} {} + {} shipping): {savings}; total {}",
        order.number,
        order.basket,
        money(order.subtotal),
        money(order.shipping),
        money(receipt.total)
    )
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut shop = build_shop()?;
    println!("{}", petritype_dot::dot(&shop.net));
    day(&mut shop)?;
    for receipt in values(&shop.net, shop.priced) {
        println!("{}", describe(&receipt));
    }
    println!(
        "Savings, one per promotion applied: {}",
        shop.net.count(shop.savings.id())
    );
    println!(
        "Quiescent, the promotions still running: {}",
        shop.net.enabled().is_empty() && shop.net.count(shop.promotions.id()) == 3
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use net::Saving;
    use petritype::serde_json::{self, json};
    use petritype::{ArcKind, Count, Does, Event, InputToken, JsonCommand};

    /// A survey arc with no least.
    const SURVEY: ArcKind = ArcKind {
        does: Does::Read,
        count: Count::All {
            at_least: 0,
            at_most: None,
        },
    };

    /// A take arc of one token.
    const TAKE: ArcKind = ArcKind {
        does: Does::Take,
        count: Count::One,
    };

    fn saving(order: i64, promotion: &str, amount: i64) -> Saving {
        Saving {
            order,
            promotion: promotion.to_owned(),
            amount,
        }
    }

    #[test]
    fn the_net_is_the_conformance_net_of_protocol_section_11() {
        let shop = build_shop().expect("the net builds");
        let net = &shop.net;
        let places: Vec<(&str, bool, bool)> = net
            .places()
            .map(|(_, info)| (info.name, info.serializable, info.port))
            .collect();
        assert_eq!(
            places,
            [
                ("Orders", true, true),
                ("Promotions", true, true),
                ("Priced", true, false),
                ("Savings", true, false),
            ],
            "orders and promotions come in at the ports"
        );
        assert!(
            net.places().all(|(place, _)| net.count(place) == 0),
            "empty everywhere"
        );
        assert!(net.is_encapsulated());

        let transitions: Vec<_> = net
            .transitions()
            .map(|(_, info)| {
                (
                    info.name,
                    info.inputs.to_vec(),
                    info.outputs.to_vec(),
                    info.switched_on,
                    info.params.is_empty(),
                )
            })
            .collect();
        assert_eq!(
            transitions,
            [(
                "Price Order",
                vec![(shop.orders.id(), TAKE), (shop.promotions.id(), SURVEY)],
                vec![shop.priced.id(), shop.savings.id()],
                true,
                true
            )]
        );
        assert!(net.enabled().is_empty(), "nothing to take");

        // Each arc by the field that names it, on the core's own serialised
        // arcs, with what it does and how many: an input arc's list, none
        // for one token, and `savings` none or more.
        let topology = serde_json::to_value(net.topology()).unwrap();
        let arcs: Vec<_> = topology["arcs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arc| {
                (
                    arc["name"].clone(),
                    arc["does"].clone(),
                    arc["list_of"].clone(),
                    arc["count"].clone(),
                )
            })
            .collect();
        assert_eq!(
            arcs,
            [
                (json!("order"), json!("take"), json!(null), json!(null)),
                (
                    json!("promotions"),
                    json!("read"),
                    json!("all"),
                    json!(null)
                ),
                (json!("priced"), json!(null), json!(null), json!(null)),
                (
                    json!("savings"),
                    json!(null),
                    json!(null),
                    json!({"at_least": 0, "at_most": "any"})
                ),
            ]
        );
    }

    /// The first order gets a receipt and no saving; the second, with three
    /// promotions running, a receipt with two savings, `£5 off orders over
    /// £30` needing a subtotal it does not reach; the promotions run on.
    #[test]
    fn the_example_day() {
        let mut shop = build_shop().expect("the net builds");
        day(&mut shop).expect("every step fires what it should");
        let savings = vec![saving(2, "10% off", 280), saving(2, "Free shipping", 450)];
        assert_eq!(
            values(&shop.net, shop.priced),
            [
                Receipt {
                    order: order(1, "Tea for two"),
                    savings: vec![],
                    total: 1650,
                },
                Receipt {
                    order: order(2, "Teapot"),
                    savings: savings.clone(),
                    total: 2520,
                },
            ]
        );
        assert_eq!(values(&shop.net, shop.savings), savings);
        assert_eq!(values(&shop.net, shop.promotions), promotions());
        assert_eq!(shop.net.count(shop.orders.id()), 0, "every order priced");
        assert_eq!(
            describe(&values(&shop.net, shop.priced)[1]),
            "Order 2 (Teapot £28.00 + £4.50 shipping): 10% off −£2.80, \
             Free shipping −£4.50; total £25.20"
        );
    }

    /// A saving is worked out on the order as it stands, and a receipt
    /// never comes to less than nothing.
    #[test]
    fn savings_never_take_a_receipt_below_nothing() {
        let mut shop = build_shop().expect("the net builds");
        let everything = Promotion {
            name: "Everything off".to_owned(),
            percent_off: 100,
            amount_off: 0,
            minimum: 0,
            free_shipping: false,
        };
        shop.net.extend(shop.promotions, promotions());
        shop.net.put(shop.promotions, everything);
        shop.net.put(shop.orders, order(3, "Hamper"));
        step(&mut shop.net).unwrap();
        let [receipt] = &values(&shop.net, shop.priced)[..] else {
            panic!("one receipt")
        };
        assert_eq!(
            receipt.savings,
            [
                saving(3, "10% off", 450),
                saving(3, "£5 off orders over £30", 500),
                saving(3, "Free shipping", 450),
                saving(3, "Everything off", 4500),
            ]
        );
        assert_eq!(receipt.total, 0);
    }

    /// `Price Order` is absent from `enabled()` while `Orders` is empty,
    /// whatever `Promotions` holds, and present once an order is there,
    /// whatever `Promotions` holds.
    #[test]
    fn price_order_waits_for_an_order_and_nothing_else() {
        let mut shop = build_shop().expect("the net builds");
        for promotion in promotions() {
            shop.net.put(shop.promotions, promotion);
            assert!(!shop.net.enabled().contains(&shop.price_order));
        }
        shop.net.put(shop.orders, order(1, "Teapot"));
        assert_eq!(shop.net.enabled(), [shop.price_order]);

        let mut empty = build_shop().expect("the net builds");
        empty.net.put(empty.orders, order(1, "Teapot"));
        assert_eq!(empty.net.enabled(), [empty.price_order], "no promotions");
    }

    /// A survey leaves the promotions where they are, under their ids; the
    /// firing consumes the order alone and produces the receipt first, then
    /// the savings.
    #[test]
    fn the_events_of_a_survey() {
        let mut shop = build_shop().expect("the net builds");
        shop.net.record_events(true);
        let running = shop.net.extend(shop.promotions, promotions());
        let order = shop.net.put(shop.orders, order(2, "Teapot"));
        shop.net.drain_events().for_each(drop);

        step(&mut shop.net).unwrap();
        let events: Vec<Event> = shop.net.drain_events().collect();
        let [
            Event::Launched {
                tokens: Some(tokens),
                ..
            },
            Event::Landed { produced, .. },
        ] = &events[..]
        else {
            panic!("one firing: {events:?}")
        };
        // The order taken, and every promotion read where it lies.
        let mut expected = vec![InputToken {
            arc: 0,
            place: shop.orders.id(),
            id: order,
            does: Does::Take,
        }];
        expected.extend(running.iter().map(|&id| InputToken {
            arc: 1,
            place: shop.promotions.id(),
            id,
            does: Does::Read,
        }));
        assert_eq!(tokens, &expected);
        let places: Vec<_> = produced
            .iter()
            .map(|token| (token.arc, token.place))
            .collect();
        assert_eq!(
            places,
            [
                (0, shop.priced.id()),
                (1, shop.savings.id()),
                (1, shop.savings.id())
            ]
        );
        let still: Vec<_> = shop
            .net
            .tokens(shop.promotions.id())
            .map(|(id, _)| id)
            .collect();
        assert_eq!(still, running);
    }

    /// The wire's `inject` is a JSON `extend` into a port. A promotion given
    /// some of its fields takes the defaults for the rest and is written
    /// back whole; a receipt's savings are a list, empty for none.
    #[test]
    fn the_tokens_json_forms() {
        let mut shop = build_shop().expect("the net builds");
        let inject = |shop: &mut Shop, place: &str, token: serde_json::Value| {
            shop.net
                .apply_json(JsonCommand::Extend {
                    place: place.to_owned(),
                    tokens: vec![token],
                })
                .expect("a serializable port");
        };
        inject(
            &mut shop,
            "Orders",
            json!({"number": 1, "basket": "Tea for two", "subtotal": 1200, "shipping": 450}),
        );
        step(&mut shop.net).unwrap();
        inject(
            &mut shop,
            "Promotions",
            json!({"name": "10% off", "percent_off": 10}),
        );
        let json_of = |net: &Net, place: petritype::PlaceId| -> Vec<serde_json::Value> {
            net.tokens(place)
                .map(|(token, _)| net.json(place, token).unwrap().unwrap())
                .collect()
        };
        assert_eq!(
            json_of(&shop.net, shop.promotions.id()),
            [
                json!({"name": "10% off", "percent_off": 10, "amount_off": 0,
                    "minimum": 0, "free_shipping": false})
            ]
        );
        assert_eq!(
            json_of(&shop.net, shop.priced.id()),
            [
                json!({"order": {"number": 1, "basket": "Tea for two", "subtotal": 1200,
                              "shipping": 450},
                    "savings": [], "total": 1650})
            ]
        );
    }
}
