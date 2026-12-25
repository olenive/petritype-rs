//! A quantitative place holds a number and no tokens: its handle is a
//! `QuantityRef`, which is no `PlaceRef`, so no call that puts, takes or
//! describes tokens takes it.

use petritype::{CarriedNet, Command, NetBuilder, QuantityRef, TokenId};

fn main() {
    let mut b = NetBuilder::new();
    let till = b.quantitative_place::<i64>("Till");
    b.seed(till, [3]);
    b.key(till, "size", |size: &i64| *size);

    let mut net = b.build().unwrap();
    net.put(till, 3);
    let _ = net.try_extend(till, [3]);
    net.set_tokens(till, [3]);
    let _: Vec<i64> = net.take(till, 1);
    let _ = net.replace(till, TokenId::new(1), 3);
    let _ = Command::put(till, 3);
    let _ = Command::remove(till, TokenId::new(1));
}

/// Nor does a net a transition function's token carries.
fn _pay(tavern: CarriedNet<'_>, till: QuantityRef<i64>) {
    let _ = tavern.put(till, 3);
    let _ = tavern.remove(till, TokenId::new(1));
}
