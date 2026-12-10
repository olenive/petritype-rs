//! An inhibitor arc beside a wiring, and weighted arcs filling the fields of
//! one: `Vec<Lent<T>>` from a weighted take, `Vec<&T>` from a weighted read,
//! with a filter and a count written in either order.

use petritype::{Filter, InhibitorArc, Inputs, Lent, NetBuilder, ReadArc, SurveyArc, TakeArc};

#[derive(Inputs)]
struct Batch<'a> {
    orders: Vec<Lent<'a, u32>>,
    rates: Vec<&'a u32>,
    notes: Vec<&'a u32>,
}

fn batch(b: Batch<'_>) -> (u32,) {
    (b.orders.iter().map(|n| **n).sum::<u32>() + b.rates.len() as u32 + b.notes.len() as u32,)
}

fn main() {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let rates = b.place::<u32>("Rates");
    let notes = b.place::<u32>("Notes");
    let alarms = b.place::<u32>("Alarms");
    let out = b.place::<u32>("Out");
    b.key(rates, "n", |n: &u32| i64::from(*n));
    b.key(alarms, "n", |n: &u32| i64::from(*n));
    b.seed(orders, [1, 2]);
    b.seed(rates, [3, 4]);
    let t = b
        .transition(
            "Batch",
            (BatchArcs {
                orders: TakeArc::new(orders).count(2),
                rates: ReadArc::new(rates).count(2).filter(Filter::present("n")),
                notes: SurveyArc::new(notes).at_least(0),
            },),
            (out.named("out"),),
            batch,
        )
        .inhibitor(InhibitorArc::new(alarms).filter(Filter::present("n")).count(2).named("calm"))
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(None).unwrap().expect("Batch is enabled");
    assert_eq!(firing.transition(), t);
    assert!(net.wait(&[firing]).unwrap()[0].landed());
}
