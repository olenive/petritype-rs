//! A run in a net a scope lends borrows the net around until it ends: no
//! firing there takes hold of the net it runs.

use petritype::drivers::{self, Limits, Mode};
use petritype::{Net, PlaceId, TransitionId};

fn asleep_as_a_firing_around_launches(net: &mut Net, level: PlaceId, tend: TransitionId) {
    net.subnet_scope(level, |level| {
        std::thread::scope(|threads| {
            threads.spawn(move || drivers::run(level, Mode::Concurrent, Limits::default()));
            net.fire(tend)
        })
    });
}

fn main() {}
