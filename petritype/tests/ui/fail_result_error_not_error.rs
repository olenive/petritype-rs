//! A transition function that returns `Result<_, E>` where `E` does not
//! implement `std::error::Error`.
//!
//! A `Result` always means failure, and a failure has to be reportable: the
//! engine erases `E` to `Box<dyn Error + Send + Sync>` for the event log.

use petritype::{Lent, NetBuilder, TakeArc};

/// No `Display`, no `Error`.
#[derive(Debug)]
struct Whoops;

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");

    b.transition(
        "Unreportable failure",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        |n: Lent<u32>| -> Result<(u32,), Whoops> { Ok((*n,)) },
    );
}
