//! No transition function changes an amount in a net it took: what it is handed
//! of that net reads the level, and has no call that writes one.

use petritype::{Lent, Net, NetBuilder, TakeArc};

fn main() {
    let mut inner = NetBuilder::new();
    let grain = inner.quantitative_place::<i64>("Grain");
    inner.port(grain);
    let _ = inner.build();

    let mut b = NetBuilder::new();
    let quay = b.place_nested::<Net>("Quay");
    b.transition(
        "Load",
        (TakeArc::new(quay).named("barge"),),
        (),
        move |barge: Lent<Net>| {
            let _ = barge.net().level(grain);
            barge.net().add_amount(grain, 1);
            barge.net().remove_amount(grain, 1);
            barge.net().set_amount(grain, 1);
        },
    );
}
