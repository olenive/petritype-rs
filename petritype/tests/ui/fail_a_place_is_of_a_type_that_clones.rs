//! `place` is of a token type that is `Clone`, so that a snapshot or a copy
//! of the net can be made; a type that is not is given to `place_no_clone`.

use petritype::NetBuilder;

#[derive(Debug)]
struct Handle(#[allow(dead_code)] u32);

fn main() {
    let mut b = NetBuilder::new();
    b.place_no_clone::<Handle>("Kept");
    b.place::<Handle>("Handles");
}
