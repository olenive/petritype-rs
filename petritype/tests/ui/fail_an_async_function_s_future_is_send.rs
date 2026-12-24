//! The future an async function returns is `Send`, on every target: one
//! that holds an `Rc` across a wait is refused.

use std::rc::Rc;

use petritype::{Loan, NetBuilder, TakeArc};

async fn later() {}

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.transition_async(
        "Not sendable",
        (TakeArc::new(inbox).named("n"),),
        (out.named("out"),),
        |n: Loan<u32>| async move {
            let kept = Rc::new(*n);
            later().await;
            (*kept,)
        },
    );
}
