//! An observer is handed the net it is told of by `&`: it reads it, and
//! changes nothing through that, neither writing in it nor firing it.

use petritype::{Event, Inside, NetBuilder, PathStep};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    let mut net = b.build().unwrap();
    net.observe(move |_, _, net| {
        let _ = net.count(inbox.id());
        net.put(inbox, 1);
    });
    net.observe_with(|_: &Event, _: &[PathStep], net| drop(net.step()), Inside::No);
}
