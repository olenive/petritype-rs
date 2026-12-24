//! A transition function parameter whose type is not what its arc produces.

use petritype::{NetBuilder, TakeArc};

/// A token type of this crate's own, so that the expected message does not
/// depend on how rustc chooses to spell a standard-library path.
#[derive(Debug, Clone)]
struct Note(u32);

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");

    // `TakeArc(inbox)` hands over a `u32`, not a `Note`.
    b.transition("Wrong type", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Note| (n.0,));
}
