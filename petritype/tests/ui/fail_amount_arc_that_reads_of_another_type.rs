//! An arc that reads, surveys or is inhibited by an amount carries a number of
//! its place's own type; only a survey declares a least, before it is named;
//! and an inhibitor arc of an amount is none of tokens.

use petritype::NetBuilder;

fn main() {
    let mut b = NetBuilder::new();
    let till = b.quantitative_place::<i64>("Till");
    let water = b.quantitative_place::<f64>("Water");
    let _ = till.read(1.5);
    let _ = water.inhibit_from(1);
    let _ = till.survey().at_least(0.5);
    let _ = till.read(2).at_least(1);
    let _ = till.inhibit_from(2).at_least(1);
    let _ = till.survey().named("rest").at_least(1);

    let mut look = b.transition("Look", (), (), || ());
    look.amount_arc(till.survey());
    look.inhibitor(till.inhibit_from(1).named("full"));
}
