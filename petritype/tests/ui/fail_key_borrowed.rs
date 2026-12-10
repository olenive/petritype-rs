//! A key outlives the call that read it, so its function cannot return a
//! `&str` borrowed from the token: it returns an owned `String`.

use petritype::NetBuilder;

#[derive(Debug, Clone)]
struct Order {
    tier: String,
}

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<Order>("Orders");
    b.key(orders, "tier", |o: &Order| o.tier.as_str());
}
