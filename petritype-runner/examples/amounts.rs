//! A runner binary of nets with quantitative places, each of which holds a number in
//! place of tokens.
//!
//! ```text
//! cargo run -p petritype-runner --example amounts
//! {"id":"1","method":"load","params":{"net":"tank"}}
//! {"id":"2","method":"inject","params":{"place":"Tank","amount":0.1}}
//! {"id":"3","method":"fire","params":{}}
//! {"id":"4","method":"get_state","params":{}}
//! {"id":"5","method":"shutdown","params":{}}
//! ```
//!
//! `tank` is a tank of at most 4 litres that holds 1.5, and `Empty`, which drains 1
//! of it at a time. In `reaction` up to 1.0 of the acid reacts at each firing: its gas
//! dissolves in proportion to the room left in the water, and the rest escapes. The
//! runner's tests over real pipes start this binary.

use std::process::ExitCode;

use petritype::{AmountArc, BindingFunction, Net, NetBuilder};
use petritype_runner::{LoadError, NetEntry, Params};

fn tank(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 1.5);
    b.capacity(tank, 4.0);
    let drain = b.quantitative_place::<f64>("Drain");
    b.transition_no_function("Empty")
        .amount_arc(tank.take(1.0).named("water"))
        .amount_arc(drain.put(1.0).named("drain"));
    b.exposed();
    Ok(b.build()?)
}

/// What reacts, what of its gas dissolves and what escapes.
fn share_by_room(acid: &AmountArc<f64>, water: &AmountArc<f64>) -> Option<(f64, f64, f64)> {
    let extent = acid.level.available.min(acid.at_most?);
    if extent <= 0.0 {
        return None;
    }
    let room = water.level.room?;
    let into_water = (extent * room / water.level.capacity?).min(room);
    Some((extent, into_water, extent - into_water))
}

fn reaction(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let acid = b.quantitative_place::<f64>("Acid");
    b.seed_amount(acid, 3.0);
    let water = b.quantitative_place::<f64>("Dissolved");
    b.capacity(water, 2.0);
    let air = b.quantitative_place::<f64>("Escaped");
    b.transition_no_function("React")
        .amount_arc(acid.take_named("extent").at_most(1.0).named("acid"))
        .amount_arc(water.put_named("into_water").named("water"))
        .amount_arc(air.put_named("into_air").named("air"))
        .binding_function(BindingFunction::function(
            "share_by_room",
            ("acid", "water"),
            ("extent", "into_water", "into_air"),
            share_by_room,
        ));
    Ok(b.build()?)
}

fn main() -> ExitCode {
    petritype_runner::main(vec![
        NetEntry::new("tank", tank),
        NetEntry::new("reaction", reaction),
    ])
}
