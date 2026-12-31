//! A completion criterion names a place that holds tokens or an amount, and declares
//! what such a place can hold: these are refused as the net is written, and not as it
//! is built.

use petritype::{Filter, NetBuilder};

fn main() {
    let mut b = NetBuilder::new();
    let delivered = b.place::<u32>("Delivered");
    let tank = b.quantitative_place::<i64>("Tank");
    let trailer = b.subnet_place("Trailer", NetBuilder::new().build().unwrap());
    // A subnet place holds no tokens of its own.
    b.completion_criterion(trailer).at_least(1);
    // A number of tokens is a whole number, 0 or more.
    b.completion_criterion(delivered).at_least(-1);
    b.completion_criterion(delivered).at_most(2.5);
    // An amount of whole numbers is whole.
    b.completion_criterion(tank).at_most(2.5);
    // An amount has no tokens for a filter to choose among.
    b.completion_criterion(tank).at_most(0).filter(Filter::absent("mark"));
}
