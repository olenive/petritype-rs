//! A net a token carries is carried by that token alone, and a transition
//! function is lent it for its call: it reads the net through the loan,
//! and can neither keep a borrow of it past the call nor move the net out
//! of the loan. The net goes on with its token, passed on.

use petritype::{Lent, Net, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let racks = b.place_nested::<Net>("Racks");

    b.transition(
        "Keep",
        (TakeArc::new(racks).named("crate"),),
        (),
        |held: Lent<Net>| {
            let kept: &'static Net = &held;
            let moved: Net = *held;
            drop((kept, moved));
        },
    );
}
