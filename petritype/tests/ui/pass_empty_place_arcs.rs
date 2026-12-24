//! The two arcs that accept an empty place hand the transition function
//! every token there is, possibly none: a `ResetArc` the tokens it took, as
//! `Vec<Lent<T>>`, a `SurveyArc` the tokens where they lie, as `Vec<&T>`.

use petritype::{Lent, ResetArc, NetBuilder, SurveyArc, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    let promotions = b.place::<String>("Promotions");
    let notes = b.place::<u32>("Notes");
    let priced = b.place::<String>("Priced");
    b.port(orders);

    b.transition(
        "Price Order",
        (TakeArc::new(orders).named("orders"), SurveyArc::new(promotions).named("promotions"), ResetArc::new(notes).named("notes")),
        (priced.named("priced"),),
        |order: Lent<String>, running: Vec<&String>, taken: Vec<Lent<u32>>| {
            (format!("{order} with {} and {}", running.len(), taken.len()),)
        },
    );

    let mut net = b.build().unwrap();
    net.put(orders, String::from("Order 1"));
    let firing = net.fire(None).unwrap().expect("Price Order is enabled");
    assert_eq!(firing.transition().index(), 0);
    assert!(net.wait(&[firing]).unwrap()[0].landed());
}
