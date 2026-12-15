//! A `TakeArc` with a filter hands over the one token its filter chose, so its
//! parameter is a `T`; asking for a `Vec<T>`, as if it took every match, is
//! the mistake this catches.

use petritype::{Filter, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.key(inbox, "even", |n: &u32| n % 2 == 0);

    b.transition(
        "Every even one",
        (TakeArc::new(inbox).filter(Filter::equal("even", true)).named("inbox"),),
        (out.named("out"),),
        |all: Vec<u32>| (all,),
    );
}
