//! A run in a net a scope lends borrows the net around until it ends: nothing
//! sets the horizon meanwhile, nor the rate of its clock.

use petritype::drivers::{self, Limits, Mode};
use petritype::{HorizonForRunsInside, Net, PlaceId};

fn set_as_a_run_inside_goes(net: &mut Net, level: PlaceId) {
    net.subnet_scope(level, |level| {
        std::thread::scope(|threads| {
            threads.spawn(move || drivers::run(level, Mode::Concurrent, Limits::default()));
            net.set_horizon_for_runs_inside(HorizonForRunsInside::NotAtAll)
        })
    });
}

fn main() {}
