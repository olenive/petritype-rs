//! A token that does not fit the output arc it is sent along.
//!
//! This is the half of the `Distribution` form that *is* static: `along`
//! takes an `OutputArcRef<T>` and a `T`, so the handle carries the type of
//! its arc's place and rustc checks the pair like any other argument, for an
//! arc of a tuple of outputs and for one a struct of outputs names alike.
//! What it cannot check is that the arc is one of the transition's output
//! arcs. That is `DistributionError`, at firing time.

use petritype::{Distribution, NetBuilder, Outputs};

#[allow(dead_code)]
#[derive(Outputs)]
struct Counted {
    count: u32,
}

fn main() {
    let mut b = NetBuilder::new();
    let count = b.place::<u32>("Count");
    let arc = count.named("count").arc_ref();
    let field = CountedArcs { count }.count_arc_ref();

    let _ = Distribution::new().along(&arc, "text");
    let mut distribution = Distribution::new();
    distribution.push(&field, "text");
}
