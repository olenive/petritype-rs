//! Each function a net asks is `Fn`: a guard, a priority, a selector, a
//! binding function, a placement function, a timing, a deadline and a wait
//! between tries change no net they captured, but one behind a lock. So with
//! a filter, a key and a control, in
//! `fail_a_question_changes_no_net_it_is_handed.rs`, which the compiler
//! refuses at a later stage.

use std::time::SystemTime;

use petritype::{
    BindingFunction, Guard, Lent, Net, NetBuilder, Offered, Placement, PlacementFunction, Priority,
    Selector, TakeArc, Timing,
};

fn another() -> Net {
    NetBuilder::new().build().unwrap()
}

fn main() {
    let mut b = NetBuilder::new();
    let n = b.place::<u32>("N");
    let mut net = another();
    let _ = Guard::function("guard", ("n",), move |_: &u32| net.step().is_ok());
    let mut net = another();
    let _ = Priority::function("priority", ("n",), move |_: &u32| {
        let _ = net.step();
        1.0
    });
    let mut net = another();
    let _ = Selector::function("selector", (), move |_: &[Offered<'_>]| {
        let _ = net.step();
        None
    });
    let mut net = another();
    let _ = BindingFunction::function("binding function", ("n",), (), move |_: &u32| {
        let _ = net.step();
        Some(())
    });
    let mut net = another();
    b.transition(
        "Place",
        (TakeArc::new(n).named("n"),),
        (),
        (|n: Lent<'_, u32>| *n).placement_function("placement function", move |_: u32| {
            let _ = net.step();
            Placement::new()
        }),
    );
    let mut net = another();
    let _ = Timing::function("timing or deadline", (), move |start: SystemTime| {
        let _ = net.step();
        Some(start)
    });
    let mut net = another();
    let _ = Timing::wait_function("wait", (), move |start: SystemTime, _: u32| {
        let _ = net.step();
        Some(start)
    });
}
