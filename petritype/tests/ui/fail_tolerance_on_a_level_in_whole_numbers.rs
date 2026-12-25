//! Whole numbers are compared exactly: only a level in reals has a
//! tolerance, a real number.

use petritype::Level;

fn main() {
    let _ = Level::of(3_i64).tolerance(1).build();

    let _ = Level::of(1.5).tolerance(1_i64).build();
}
