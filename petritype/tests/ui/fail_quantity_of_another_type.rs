//! A quantitative place holds an `i64` or an `f64`, and its number and its
//! limits are of that type.

use petritype::NetBuilder;

fn main() {
    let mut b = NetBuilder::new();
    let _ = b.quantitative_place::<u32>("Crates");
    let _ = b.quantitative_place::<bool>("Open");

    let keg = b.quantitative_place::<f64>("Keg");
    b.seed_amount(keg, 1_i64);
    b.capacity(keg, 2_i64);
    let shelf = b.place::<String>("Shelf");
    b.capacity(shelf, 2.0);
}
