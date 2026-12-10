//! A program that uses the crate cannot set what starts a net's threads: the
//! run's `threads` and a transition's `per_thread` are the one way to shape
//! them. `Net::set_thread_starter` stays for the library's own tests, built
//! inside its workspace (since 2026-12-07).

use petritype::{Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.transition(
        "Double",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        |n: Lent<u32>| (*n * 2,),
    );
    let mut net = b.build().unwrap();
    net.set_thread_starter(|_work| Err(std::io::Error::other("no threads here")));
}
