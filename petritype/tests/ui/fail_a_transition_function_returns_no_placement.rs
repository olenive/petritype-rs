//! A transition function that returns a `Placement` itself.
//!
//! Only a placement function answers a `Placement`: the transition function
//! returns a value and the placement function, declared on it by name, is
//! handed that value. The message says so, naming `placement_function`.

use petritype::{Lent, NetBuilder, Placement, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let even = b.place::<u32>("Even");
    let odd = b.place::<u32>("Odd");

    let numbers = (even.named("even").at_most(1), odd.named("odd").at_most(1));
    let (to_even, to_odd) = (numbers.0.arc_ref(), numbers.1.arc_ref());
    b.transition(
        "Sort",
        (TakeArc::new(inbox).named("inbox"),),
        numbers,
        move |n: Lent<u32>| {
            Placement::new().along(if *n % 2 == 0 { &to_even } else { &to_odd }, *n)
        },
    );
}
