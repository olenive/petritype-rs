//! What this library does where the Python library does otherwise, each a
//! row of `dev-docs/LIBRARY_DIFFERENCES.md` that no other test holds. A
//! test here says what is so, not what is right: change it with its row.

#![cfg(feature = "serde")]

use petritype::{
    BuildError, Counts, Lent, Marking, Net, NetBuilder, Params, TakeArc, Templates, Timing,
};
use serde_json::json;
use std::time::Duration;

/// A subnet's entry in a marking throws each switch it gives, which is every
/// one, and leaves the round robin where it was.
#[test]
fn a_subnet_s_entry_leaves_the_round_robin_where_it_was() {
    let mut templates = Templates::new();
    templates.register("Level", |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let bells = b.place::<u32>("Bells");
        b.serializable(bells);
        b.seed(bells, [1]);
        b.tie_break(petritype::TieBreak::RoundRobin);
        for name in ["A", "B"] {
            b.transition(
                name,
                (TakeArc::new(bells).named("bell"),),
                (bells.named("out").passing_on("bell"),),
                |bell: Lent<u32>| (bell.pass_on(),),
            )
            .inline();
        }
        b.build()
    });
    let level = templates.build("Level", &Params::new()).expect("it builds");
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Level", level);
    let mut net = b.build().expect("it builds");
    let fires = |net: &mut Net| {
        let firing = net.fire(None).expect("it may fire").expect("it fires");
        let subnet = net.subnet(place.id()).expect("a subnet");
        let (_, info) = subnet
            .transitions()
            .nth(firing.transition().index() as usize)
            .expect("one");
        info.name.to_owned()
    };
    assert_eq!(fires(&mut net), "A");
    net.subnet_scope(place.id(), |level| {
        for name in ["A", "B"] {
            let transition = level.transition_named(name).expect("declared");
            level.switch_off(transition).expect("declared");
        }
    })
    .expect("no firing holds it");
    let mut marking = Marking::new();
    marking.insert(
        "Level",
        vec![json!({
            "template": "Level", "marking": {"Bells": [2]}, "params": {},
            "switched_on": {"A": true, "B": false}, "counts": {"A": {"landed": 5, "failed": 1}},
        })],
    );
    net.import_marking(&marking).expect("it loads");
    net.subnet_scope(place.id(), |level| {
        let of = |name| level.transition_named(name).expect("declared");
        let (a, b) = (of("A"), of("B"));
        assert!(level.is_switched_on(a) && !level.is_switched_on(b));
        let Counts { landed, failed, .. } = level.counts();
        assert_eq!((landed, failed), (5, 1));
        level.switch_on(b).expect("declared");
    })
    .expect("no firing holds it");
    assert_eq!(fires(&mut net), "B", "the round robin goes on after A");
}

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

/// An output arc of a least of 2 and a most of as many as an arc of one
/// token took, which no firing could keep to, is refused when the net is
/// built, where Python builds it.
#[test]
fn a_least_above_what_an_arc_of_one_token_takes_is_refused_at_build() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.transition(
        "Copy",
        (TakeArc::new(inbox).named("letter"),),
        (out.named("copies").at_least(2).at_most_as_many_as("letter"),),
        |letter: Lent<u32>| (vec![*letter],),
    );
    let refused = b.build().expect_err("no firing could keep to it");
    assert!(
        matches!(&refused, BuildError::InvalidOutputCount { arc, .. } if arc == "copies"),
        "{refused:?}"
    );
}
