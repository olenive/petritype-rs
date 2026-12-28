//! Whole numbers are compared exactly: only a level in reals has an absolute
//! and a relative tolerance, real numbers.

use petritype::Level;

fn main() {
    let _ = Level::of(3_i64).absolute_tolerance(1).build();

    let _ = Level::of(3_i64).relative_tolerance(0.5).build();

    let _ = Level::of(1.5).absolute_tolerance(1_i64).build();
}
