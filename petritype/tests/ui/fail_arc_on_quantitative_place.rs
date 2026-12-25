//! A quantitative place holds a number and no tokens, so no arc of tokens
//! names it: its handle is a `QuantityRef`, which is no `PlaceRef`.

use petritype::{InhibitorArc, Lent, NetBuilder, ReadArc, ResetArc, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<i64>("Inbox");
    let till = b.quantitative_place::<i64>("Till");
    let _ = TakeArc::new(till);
    let _ = ReadArc::new(till);
    let _ = ResetArc::new(till);
    let _ = InhibitorArc::new(till);

    b.transition("Pay", (TakeArc::new(inbox).named("inbox"),), (till.named("till"),), |n: Lent<i64>| (*n,));
}
