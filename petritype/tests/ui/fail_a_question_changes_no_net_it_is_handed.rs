//! A guard, a filter, a key, a priority, a binding function and a control
//! are handed a net only by `&`, a token's or, for a control, the net's
//! own, and nothing changes a net through that. A selector, a timing, a
//! deadline and a wait between tries are handed parameters alone, by `&`
//! too. A key, a filter and a control, `Fn` each, change no net they
//! captured either, but one behind a lock.

use std::time::SystemTime;

use petritype::control::Control;
use petritype::{
    BindingFunction, Candidates, Filter, Guard, Net, NetBuilder, Offered, Priority, ResetArc,
    Selector, Timing,
};

fn main() {
    let mut b = NetBuilder::new();
    let units = b.place_nested::<Net>("Units");
    b.key(units, "key", |unit: &Net| unit.step().is_ok());
    let _ = ResetArc::new(units).filter_all("filter over all", |units: &[&Net]| {
        let _ = units[0].step();
        Vec::new()
    });
    let _ = Filter::function("filter", |unit: &Net| unit.step().is_ok());
    let _ = Guard::function("guard", ("unit",), |unit: &Net| unit.step().is_ok());
    let _ = Priority::function("priority", ("unit",), |unit: &Net| {
        let _ = unit.step();
        1.0
    });
    let _ = BindingFunction::function(
        "binding function",
        ("units",),
        (),
        |units: Candidates<'_, Net>| {
            let _ = units[0].step();
            Some(())
        },
    );
    let _ = Control::button("control", "Control", |_, net: &Net| {
        let _ = net.step();
        Ok(None)
    });
    let _ = Selector::function("selector", ("count",), |_: &[Offered<'_>], count: &u32| {
        *count += 1;
        None
    });
    let _ = Timing::function("timing or deadline", ("count",), |start: SystemTime, count: &u32| {
        *count += 1;
        Some(start)
    });
    let _ = Timing::wait_function("wait", ("count",), |start: SystemTime, _: u32, count: &u32| {
        *count += 1;
        Some(start)
    });

    let mut other = NetBuilder::new().build().unwrap();
    b.key(units, "key again", move |_: &Net| other.step().is_ok());
    let mut other = NetBuilder::new().build().unwrap();
    let _ = ResetArc::new(units).filter_all("filter over all again", move |_: &[&Net]| {
        let _ = other.step();
        Vec::new()
    });
    let mut other = NetBuilder::new().build().unwrap();
    let _ = Filter::function("filter again", move |_: &Net| other.step().is_ok());
    let mut other = NetBuilder::new().build().unwrap();
    let _ = Control::button("control again", "Control", move |_, _| {
        let _ = other.step();
        Ok(None)
    });
}
