//! A transition function that captures an `Rc`, which is neither `Send` nor
//! `Sync`.
//!
//! Transition functions may run on another thread and the net itself must
//! stay `Send + Sync`, so the bound is on the function, not on the net that
//! holds it.
//! `Arc`, `Mutex` and the atomics are what a function shares with its host.

use std::rc::Rc;

use petritype::{Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");

    let shared = Rc::new(7_u32);
    b.transition("Not sendable", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), move |n: Lent<u32>| {
        (*n + *shared,)
    });
}
