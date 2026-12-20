//! A take that declares a list hands the transition function a list of its
//! tokens, and a read that declares one a list of borrows: one token is not
//! what it gives.

use petritype::{NetBuilder, ReadArc, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let q = b.place::<u32>("Q");
    let out = b.place::<u32>("Out");
    b.transition(
        "Pair",
        (TakeArc::new(p).list_of(2).named("pair"),),
        (out.named("out"),),
        |pair: u32| (pair,),
    );
    b.transition(
        "Look",
        (ReadArc::new(q).list_of(2).named("pair"),),
        (out.named("out"),),
        |pair: Vec<u32>| (pair[0],),
    );
}
