//! An arc's name is written last: `named` makes a `NamedArc`, which has
//! none of the arc's other methods, so a filter goes before the name.

use petritype::{Filter, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    b.key(orders, "even", |n: &u32| n % 2 == 0);
    let _ = TakeArc::new(orders).named("order").filter(Filter::equal("even", true));
}
