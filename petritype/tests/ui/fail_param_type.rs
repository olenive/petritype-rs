//! A transition function parameter whose type is not the one its `Param`
//! position declares.

use petritype::{Lent, NetBuilder, Param, TakeArc};

/// Two parameter types of this crate's own, so that the expected message does
/// not depend on how rustc chooses to spell a standard-library path.
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Rate(u32);

#[derive(Clone)]
struct Scale(u32);

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.param("rate", Rate(1));

    // `Param::<Rate>::named("rate")` hands over an `Rate`, not a `Scale`.
    b.transition(
        "Wrong parameter type",
        (TakeArc::new(inbox).named("inbox"), Param::<Rate>::named("rate")),
        (out.named("out"),),
        |n: Lent<u32>, scale: Scale| (*n * scale.0,),
    );
}
