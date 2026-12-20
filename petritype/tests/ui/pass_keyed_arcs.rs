//! The two keyed arcs hand the transition function what their plain
//! counterparts do: a `TakeArc` with a filter a `Lent<T>`, a `ReadArc` with
//! a filter a `&T`, each the token its filter chose.

use petritype::{Filter, Lent, NetBuilder, ReadArc, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let tally = b.place::<u32>("Tally");
    for place in [inbox, tally] {
        b.key(place, "even", |n: &u32| n % 2 == 0);
    }
    b.seed(inbox, [1, 2]);
    b.seed(tally, [3, 4]);

    b.transition(
        "Count an even one into an odd one",
        (
            TakeArc::new(inbox).filter(Filter::equal("even", true)).named("inbox"),
            ReadArc::new(tally).filter(Filter::equal("even", false)).named("tally"),
        ),
        (),
        |even: Lent<u32>, odd: &u32| {
            let _ = *odd + *even;
        },
    );

    let mut net = b.build().unwrap();
    let firing = net.fire(None).unwrap().expect("an even one and an odd one");
    assert_eq!(firing.transition().index(), 0);
    assert!(net.wait(&[firing]).unwrap()[0].landed());
}
