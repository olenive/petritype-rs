//! A net's tie-break is part of its definition, fixed when the net is built,
//! as its selector is, so that what its topology sends and a drawing shows
//! stays true: a built net has no setter for it (since 2026-12-07).

use petritype::{NetBuilder, TieBreak};

fn main() {
    let mut b = NetBuilder::new();
    b.tie_break(TieBreak::LastDeclared);
    let mut net = b.build().unwrap();
    net.set_tie_break(TieBreak::RoundRobin);
}
