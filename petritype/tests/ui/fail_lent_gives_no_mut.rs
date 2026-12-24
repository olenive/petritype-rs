//! A loan lends its token to look at: it derefs to `&T` and never to
//! `&mut T`, so a transition function cannot change what the engine keeps
//! for it, and comparing it as its token opens no way to. A changed token
//! is a new token, built from a clone.

use petritype::{Lent, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");

    b.transition(
        "Bump",
        (TakeArc::new(inbox).named("n"),),
        (out.named("out"),),
        |mut n: Lent<u32>| {
            *n += 1;
            let changed: &mut u32 = &mut n;
            *changed += 1;
            if n == 1 && 1 == n {
                std::mem::swap(&mut *n, &mut 2);
            }
            (n.pass_on(),)
        },
    );
}
