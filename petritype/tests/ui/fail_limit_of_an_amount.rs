//! An arc of an amount moves a fixed one: it declares no limits.

use petritype::NetBuilder;

fn main() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    let _ = vat.take(3).at_least(1);
    let _ = vat.take(3).at_most(5);
}
