//! "As much as fits" has no least and no most of its own: the arc it decides
//! declares them.

use petritype::{BindingFunction, Parameter};

fn main() {
    let _ = BindingFunction::as_much_as_fits("parcels").least(1);
    let _ = BindingFunction::as_much_as_fits("parcels").most(Parameter::named("load"));
}
