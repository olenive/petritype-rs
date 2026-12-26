//! An output arc that leaves its amount to the transition function declares its
//! limits in numbers of its place's own type, its most among them, and the
//! function gives a number of that type, or an `Option` of one, in its
//! position or its field, never by its type.

use petritype::{NetBuilder, Outputs, Routed};

#[derive(Outputs)]
struct Mixed {
    dissolved: i64,
}

#[derive(Routed)]
struct ByType(f64);

fn main() {
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<f64>("Water");
    let dissolved = || water.put_by_function().at_most(2.0).named("dissolved");

    let _ = water.put_by_function().at_most(2);
    let _ = water.put_by_function().at_least(1).at_most(2.0);
    let _ = water.put_by_function().at_least(1.0).named("dissolved");
    b.transition("NoMost", (), MixedArcs { dissolved: water.put_by_function() }, || Mixed { dissolved: 1 });

    b.transition("Whole", (), (dissolved(),), || (1_i64,));
    b.transition("Several", (), (dissolved(),), || (vec![0.5],));
    b.transition("Nothing", (), (dissolved(),), || ());
    b.transition("Field", (), MixedArcs { dissolved: water.put_by_function().at_most(2.0) }, || Mixed { dissolved: 1 });
    b.transition("Routed", (), (dissolved(),), || ByType(0.5));
    b.transition("Beside", (), (), || ()).amount_arc(dissolved());
}
