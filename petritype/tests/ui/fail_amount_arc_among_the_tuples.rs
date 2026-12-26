//! An arc that moves an amount stands beside a transition's tuples and not in
//! them, has a name, declares nothing that goes with tokens, and is no arc of
//! tokens; and no result goes along it.

use petritype::{NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<i64>("Orders");
    let till = b.quantitative_place::<i64>("Till");
    b.transition("Pay", (till.take(1).named("coin"),), (), |_: i64| ());
    b.transition("Earn", (), (till.put(1).named("coin"),), || (1_i64,));

    let mut pay = b.transition("Take", (), (), || ());
    pay.amount_arc(till.take(1));
    pay.amount_arc(TakeArc::new(orders).named("order"));
    pay.amount_arc(till.take(1).named("coin").at_least(1));
    pay.amount_arc(till.take(1).named("coin").list_of(2));

    b.transition("Give", (), (), || (1_i64,))
        .amount_arc(till.put(1).named("coin"));
}
