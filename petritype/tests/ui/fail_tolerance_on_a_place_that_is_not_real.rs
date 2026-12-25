//! Whole numbers are compared exactly, and tokens are not measured: only a
//! real quantitative place declares a tolerance, a real number.

use petritype::NetBuilder;

fn main() {
    let mut b = NetBuilder::new();
    let bottles = b.quantitative_place::<i64>("Bottles");
    b.tolerance(bottles, 1.0);
    let shelf = b.place::<u32>("Shelf");
    b.tolerance(shelf, 1.0);

    let syrup = b.quantitative_place::<f64>("Syrup");
    b.tolerance(syrup, 1_i64);
}
