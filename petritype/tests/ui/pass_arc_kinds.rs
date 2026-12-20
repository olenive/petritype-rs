//! Each arc kind hands the transition function the parameter its row of the
//! table promises, including the borrow a read arc lends.

use petritype::{Lent, NetBuilder, ReadArc, ResetArc, SurveyArc, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let one = b.place::<u32>("One");
    let many = b.place::<u32>("Many");
    let read = b.place::<String>("Read");
    let live = b.place::<u32>("Live");

    b.transition(
        "Every kind",
        (TakeArc::new(one).named("one"), ResetArc::new(many).at_least(1).named("many"), SurveyArc::new(read).named("read"), ReadArc::new(live).named("live")),
        (),
        |taken: Lent<u32>, batch: Vec<Lent<u32>>, notes: Vec<&String>, live: &u32| {
            let _ = *live + *taken + batch.len() as u32 + notes.len() as u32;
        },
    );

    let net = b.build().unwrap();
    assert_eq!(net.transitions().count(), 1);
}
