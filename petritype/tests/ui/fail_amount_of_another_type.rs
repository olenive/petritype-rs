//! An amount is written to a quantitative place alone, in the type of its
//! number, and by no transition function: a net its token carries has no such
//! call.

use petritype::{CarriedNet, Command, NetBuilder, QuantityRef};

fn main() {
    let mut b = NetBuilder::new();
    let till = b.quantitative_place::<i64>("Till");
    let water = b.quantitative_place::<f64>("Water");
    let shelf = b.place::<i64>("Shelf");
    let mut net = b.build().unwrap();
    let _ = net.add_amount(till, 1.5);
    let _ = net.remove_amount(water, 1);
    let _ = net.set_amount(shelf, 3);
    let _ = Command::set_amount(till, 1.5);
}

fn _pay(tavern: CarriedNet<'_>, till: QuantityRef<i64>) {
    let _ = tavern.add_amount(till, 3);
}
