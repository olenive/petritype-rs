// A guard names what it asks for and takes one argument per name, each by
// shared reference; what a name is, and its type, are checked when the net
// is built. The compiler refuses a bare closure in place of a `Guard`, a
// guard that would be handed the net with nothing named to hand it, a
// guard whose arguments do not match its names in number, and one that
// would change what it is handed.
use petritype::{Guard, Lent, Net, NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let out = b.place::<u32>("Out");

    b.transition("Bare", (TakeArc::new(orders).named("order"),), (out.named("out"),), |order: Lent<u32>| (*order,))
        .guard(|order: &u32| *order < 3);

    b.transition("Handed the net", (TakeArc::new(orders).named("order"),), (out.named("out"),), |order: Lent<u32>| (*order,))
        .guard(Guard::function("busy", (), |net: &Net| net.enabled().is_empty()));

    b.transition("Arity", (TakeArc::new(orders).named("order"),), (out.named("out"),), |order: Lent<u32>| (*order,))
        .guard(Guard::function("small", ("order", "limit"), |order: &u32| *order < 3));

    b.transition("Changes", (TakeArc::new(orders).named("order"),), (out.named("out"),), |order: Lent<u32>| (*order,))
        .guard(Guard::function("grows", ("order",), |order: &mut u32| {
            *order += 1;
            true
        }));
}
