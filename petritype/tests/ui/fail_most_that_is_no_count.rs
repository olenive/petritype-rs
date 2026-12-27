//! A limit is a `u32` or a net parameter.

use petritype::{NetBuilder, ResetArc};

fn main() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let _ = ResetArc::new(p).at_most(2.5);
    let _ = ResetArc::new(p).at_most(-2);
    let _ = ResetArc::new(p).at_most("any");
}
