//! An arc that moves an amount carries a number of its place's own type, and
//! the function that asks for one is handed an `AmountArc` of the type it asks
//! for.

use petritype::{Amount, AmountArc, NetBuilder};

fn main() {
    let mut b = NetBuilder::new();
    let till = b.quantitative_place::<i64>("Till");
    let water = b.quantitative_place::<f64>("Water");
    let _ = till.take(1.5);
    let _ = water.put(1);
    let _ = Amount::<u32>::named("water");

    b.transition("Pour", (Amount::<f64>::named("water"),), (), |_: AmountArc<i64>| ())
        .amount_arc(water.take(0.5).named("water"));
    b.transition("Drink", (Amount::<f64>::named("water"),), (), |_: f64| ())
        .amount_arc(water.take(0.5).named("water"));
}
