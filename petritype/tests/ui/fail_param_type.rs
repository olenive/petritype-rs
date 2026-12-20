//! A transition function parameter whose type is not the one its `Param`
//! position declares.

use petritype::{Lent, NetBuilder, Param, TakeArc};

/// Two parameter types of this crate's own, so that the expected message does
/// not depend on how rustc chooses to spell a standard-library path.
#[derive(Clone)]
struct ApiToken(u32);

#[derive(Clone)]
struct Scale(u32);

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.param("api_token", ApiToken(1));

    // `Param::<ApiToken>::named("api_token")` hands over an `ApiToken`, not a `Scale`.
    b.transition(
        "Wrong parameter type",
        (TakeArc::new(inbox).named("inbox"), Param::<ApiToken>::named("api_token")),
        (out.named("out"),),
        |n: Lent<u32>, scale: Scale| (*n * scale.0,),
    );
}
