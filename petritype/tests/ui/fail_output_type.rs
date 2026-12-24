//! A transition function's value for an output arc whose type is not the
//! type of its place.

use petritype::{Lent, NetBuilder, TakeArc};

/// A token type of this crate's own, so that the expected message does not
/// depend on how rustc chooses to spell a standard-library path.
#[derive(Debug, Clone)]
struct Note(u32);

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let notes = b.place::<Note>("Notes");

    // Output arc 0 feeds a place of `Note`s, so a `u32` does not fit it.
    b.transition("Wrong slot", (TakeArc::new(inbox).named("inbox"),), (notes.named("notes"),), |n: Lent<u32>| (*n,));
}
