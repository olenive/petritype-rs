//! A net is not `Clone`, so a transition function lent one cannot clone it
//! into a second token: the same net at two output places does not
//! compile. A copy of a net is a new net, which `Net::duplicate` builds
//! from the template that built it.

use petritype::{Lent, Net, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let racks = b.place_nested::<Net>("Racks");
    let shelves = b.place_nested::<Net>("Shelves");
    let copies = b.place_nested::<Net>("Copies");

    b.transition(
        "Move",
        (TakeArc::new(racks).named("crate"),),
        (
            shelves.named("shelf").passing_on("crate"),
            copies.named("copy"),
        ),
        |held: Lent<Net>| {
            let copy: Net = Net::clone(&held);
            (held.pass_on(), copy)
        },
    );
}
