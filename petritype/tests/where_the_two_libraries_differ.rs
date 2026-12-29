//! What this library does where the Python library does otherwise, each a
//! row of `dev-docs/LIBRARY_DIFFERENCES.md` that no other test holds. A
//! test here says what is so, not what is right: change it with its row.

#![cfg(feature = "serde")]

use petritype::{Lent, NetBuilder, TakeArc, Timing};
use std::time::Duration;

/// `Net::recheck_in` is real time: the time left on the net's clock divided
/// by its rate, and none on a clock that stands still; and a timed
/// transition that comes due counts too. Python's is the time left on the
/// clock, of what reads external state alone.
#[test]
fn the_time_until_a_recheck_is_real_time_and_counts_a_timed_transition() {
    use petritype::{Clock, ExternalState, Guard, ManualTime};
    let start = std::time::SystemTime::UNIX_EPOCH;
    let ten = Duration::from_secs(10);
    for timed in [false, true] {
        for (rate, left) in [(1.0, Some(ten)), (2.0, Some(ten / 2)), (0.0, None)] {
            let mut b = NetBuilder::new();
            b.clock(
                Clock::simulated(start)
                    .rate(rate)
                    .source(ManualTime::new(start)),
            );
            let sky = b.place::<u32>("Sky");
            b.seed(sky, [1]);
            let take = (TakeArc::new(sky).named("sky"),);
            let mut look = b.transition("Look", take, (), |_: Lent<u32>| ());
            if timed {
                look.timing(Timing::after(ten));
            } else {
                look.guard(Guard::function("clear", ("sky",), |_: &u32| false))
                    .reads_external_state(ExternalState::new().recheck_every(ten));
            }
            let net = b.build().expect("it builds");
            assert_eq!(net.enabled().len(), usize::from(timed), "asked");
            assert_eq!(net.recheck_in(), left, "timed {timed}, rate {rate}");
        }
    }
}

/// `Net::recheck_in` asks what reads external state, and fails with a guard
/// that panics as it is asked, as every reading that needs its answer does.
/// Python's passes over that transition and tells the next recheck.
#[test]
fn the_time_until_a_recheck_fails_with_the_guard_it_asks() {
    use petritype::{ExternalState, Guard};
    let mut b = NetBuilder::new();
    let sky = b.place::<u32>("Sky");
    b.seed(sky, [1]);
    b.transition(
        "Look",
        (TakeArc::new(sky).named("sky"),),
        (),
        |_: Lent<u32>| (),
    )
    .guard(Guard::function("clear", ("sky",), |_: &u32| -> bool {
        panic!("no view")
    }))
    .reads_external_state(ExternalState::new().recheck_every(Duration::from_secs(10)));
    let net = b.build().expect("it builds");
    let asked = std::panic::AssertUnwindSafe(|| net.recheck_in());
    let panic = std::panic::catch_unwind(asked).expect_err("the guard's failure goes on");
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"no view"));
    assert_eq!(net.next_due(), None, "and ends the recheck");
}
