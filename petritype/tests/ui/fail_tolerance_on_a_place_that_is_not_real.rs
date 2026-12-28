//! Whole numbers are compared exactly, and tokens are not measured: only a
//! real quantitative place has an absolute and a relative tolerance, real
//! numbers.

use petritype::NetBuilder;

fn main() {
    let mut b = NetBuilder::new();
    let bottles = b.quantitative_place::<i64>("Bottles");
    b.absolute_tolerance(bottles, 1.0);
    let shelf = b.place::<u32>("Shelf");
    b.relative_tolerance(shelf, 0.5);

    let syrup = b.quantitative_place::<f64>("Syrup");
    b.absolute_tolerance(syrup, 1_i64);
}
