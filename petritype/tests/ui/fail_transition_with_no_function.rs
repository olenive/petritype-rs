//! A transition declared with no transition function has none of the options
//! that say how one runs, by when it ends and what its failure leads to, no
//! output arc of tokens, and no input a function alone is handed.

use std::time::Duration;

use petritype::{Amount, AskFiring, NetBuilder, Param, TakeArc, Timing};

fn main() {
    let mut b = NetBuilder::new();
    let well = b.quantitative_place::<i64>("Well");
    let slips = b.place::<u32>("Slips");
    let hour = Duration::from_secs(3600);

    b.transition_no_function("Pump").real_time_limit(hour);
    b.transition_no_function("Pump").net_time_deadline(Timing::after(hour));
    b.transition_no_function("Pump").tries(3);
    b.transition_no_function("Pump").wait_between_tries(Timing::after(hour));
    b.transition_no_function("Pump").switched_off_when_failed(true);
    b.transition_no_function("Pump").per_thread(4);
    b.transition_no_function("Pump").inline();

    b.transition_no_function("Pump").amount_arc(slips.named("slip"));
    b.transition_no_function("Pump").input_arc(TakeArc::new(slips));
    b.transition_no_function("Pump").input_arc(Param::<i64>::named("gain"));
    b.transition_no_function("Pump").input_arc(Amount::<i64>::named("water"));
    b.transition_no_function("Pump").input_arc(AskFiring);
    b.transition_no_function("Pump").input_arc(well.take(1).named("water"));

    // Arcs of tokens stand in the tuple of a transition that has a function.
    b.transition("Pour", (), (), || ()).input_arc(TakeArc::new(slips).named("slip"));
}
