//! An arc that names its amount: its limits are of its place's own type or a
//! net parameter, and are declared before the arc's own name; and what a
//! binding function answers for an amount is an `i64` or an `f64`.

use petritype::{AmountArc, BindingFunction, NetBuilder};

fn short(_: &AmountArc<f64>) -> Option<(f32,)> {
    None
}

fn alone(_: &AmountArc<f64>) -> Option<f64> {
    None
}

fn main() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    let _ = vat.take_named("extent").at_most(5);
    let _ = vat.put_named("extent").at_least("any");
    let _ = vat.take_named("extent").named("vat").at_most(5.0);
    let _ = vat.read(5.0).at_most(6.0);
    let _ = BindingFunction::function("short", ("vat",), ("extent",), short);
    let _ = BindingFunction::function("alone", ("vat",), ("extent",), alone);
}
