//! The three counts: each transition's firings launched, landed and
//! failed, and a net's, the sums over its own transitions. In flight is
//! what is left.

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{Counts, Lent, Net, NetBuilder, Outcome, PlaceRef, TakeArc, TransitionId};

use crate::support;
use support::Waiting;

/// A transition function's own failure.
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// `Inbox` holding `seeds`, `Copy` passing each on to `Out`; `Bad` holding
/// `bad`, and `Fail`, whose transition function refuses each.
fn net(seeds: &[u32], bad: &[u32]) -> (Net, PlaceRef<u32>, TransitionId, TransitionId) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let bad_place = b.place::<u32>("Bad");
    let out = b.place::<u32>("Out");
    b.seed(inbox, seeds.iter().copied());
    b.seed(bad_place, bad.iter().copied());
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let fail = b
        .transition(
            "Fail",
            (TakeArc::new(bad_place).named("bad"),),
            (out.named("out"),),
            |_: Lent<u32>| -> Result<(u32,), Refused> { Err(Refused) },
        )
        .id();
    (b.build().expect("builds"), inbox, copy, fail)
}

fn counts(launched: u64, landed: u64, failed: u64) -> Counts {
    Counts {
        reserved: launched,
        launched,
        landed,
        failed,
    }
}

#[test]
fn launched_moves_at_the_launch_landed_at_the_landing_and_failed_at_a_failure() {
    let (mut net, _, copy, fail) = net(&[1, 2], &[7]);
    assert_eq!(net.counts(), Counts::default());

    let firing = net.fire(copy).expect("enabled").expect("named");
    assert_eq!(net.transition_counts(copy), counts(1, 0, 0));
    assert_eq!(net.counts().unended(), 1);
    assert!(net.wait(&[firing]).expect("its own")[0].landed());
    assert_eq!(net.transition_counts(copy), counts(1, 1, 0));

    let firing = net.fire(fail).expect("enabled").expect("named");
    assert_eq!(net.transition_counts(fail), counts(1, 0, 0));
    assert!(
        net.wait(&[firing]).expect("its own")[0].failure().is_some(),
        "the function refuses"
    );
    assert_eq!(net.transition_counts(fail), counts(1, 0, 1));
    net.step_one().expect("Copy").expect("fires");

    assert_eq!(net.transition_counts(copy), counts(2, 2, 0));
    assert_eq!(
        net.counts(),
        counts(3, 2, 1),
        "the sums over its transitions"
    );
    assert_eq!(net.counts().unended(), 0);
    let read: Vec<(&str, Counts)> = net
        .transitions()
        .map(|(_, info)| (info.name, info.counts))
        .collect();
    assert_eq!(read, [("Copy", counts(2, 2, 0)), ("Fail", counts(1, 0, 1))]);
    assert_eq!(
        net.transition_counts(TransitionId::new(9)),
        Counts::default(),
        "an unknown transition counts zero"
    );
}

#[test]
fn a_snapshot_holds_the_counts_of_its_moment() {
    let (mut net, _, copy, fail) = net(&[1, 2], &[7]);
    net.step_one().expect("Copy").expect("fires");
    let flying = net.fire(copy).expect("enabled").expect("named");
    let before = net.snapshot().expect("copies");
    net.wait(&[flying]).expect("its own");

    assert_eq!(before.counts(), counts(2, 1, 0));
    assert_eq!(before.counts().unended(), 1);
    assert_eq!(before.transition_counts(copy), counts(2, 1, 0));
    assert_eq!(before.transition_counts(fail), Counts::default());
    assert!(
        before
            .transitions()
            .any(|(id, info)| id == copy && info.counts == counts(2, 1, 0))
    );
    assert_eq!(net.counts(), counts(2, 2, 0), "the net moved on");
}

#[test]
fn a_net_counts_its_own_transitions_and_a_net_inside_counts_its_own() {
    let (inner, _, _, _) = net(&[5], &[]);
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(desks, [inner]);
    b.seed(inbox, [1, 2]);
    b.transition(
        "Copy",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.stepping(desks, petritype::Stepping::OuterFirst);
    let mut net = b.build().expect("builds");

    for _ in 0..3 {
        net.fire_choice_and_wait()
            .expect("nothing fails")
            .expect("enabled");
    }
    assert_eq!(net.counts(), counts(2, 2, 0), "the outer net's own two");
    let desk = net.tokens(desks.id()).next().expect("a desk").0;
    let inner_counts = net.nested(desks.id(), desk).expect("a desk's net")[0]
        .1
        .counts();
    assert_eq!(inner_counts, counts(1, 1, 0), "the inner net's one");
}

#[test]
fn a_net_rebuilt_in_place_of_another_counts_from_zero_and_its_firing_ids_go_on() {
    let (mut net, _, copy, _) = net(&[1, 2], &[]);
    net.fire_and_wait(copy).expect("fires");
    net.fire_and_wait(copy).expect("fires");

    let (mut rebuilt, _, copy, _) = self::net(&[1], &[]);
    rebuilt.continue_firing_ids(&net);
    assert_eq!(
        rebuilt.counts(),
        Counts::default(),
        "counts are not carried"
    );
    rebuilt.fire_and_wait(copy).expect("fires");
    assert_eq!(rebuilt.counts(), counts(1, 1, 0));
    assert_eq!(rebuilt.next_firing_id(), petritype::FiringId::new(4));
}

/// A run's summary counts what that run launched, landed and failed. A
/// firing in flight when the run starts is the run's to land: here `Copy`'s
/// first, launched by `fire` before the run. It counts in the summary as
/// landed and not as launched, and in the net as launched before the run.
#[test]
fn a_run_counts_what_it_launched_landed_and_failed() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (mut net, _, copy, _) = net(&[1, 2, 3], &[7]);
        let before = net.fire(copy).expect("enabled").expect("named");
        let summary = match drivers::run(&mut net, mode, Limits::default()) {
            Err(DriverError::FiringFailed { summary, .. }) => summary,
            other => panic!("{mode:?}: the run stops on Fail, not {other:?}"),
        };
        assert_eq!(summary.counts.failed, 1, "{mode:?}: Fail's alone");
        assert!(
            before.outcome().is_some_and(Outcome::landed),
            "{mode:?}: landed within the run"
        );
        assert_eq!(
            summary.counts.launched + 1,
            summary.counts.landed + summary.counts.failed,
            "{mode:?}: everything ended in the run, Copy's first launched before it"
        );
        assert_eq!(net.counts().failed, 1, "{mode:?}");
        assert_eq!(
            net.counts().launched,
            summary.counts.launched + 1,
            "{mode:?}: the net counts the firing launched before the run"
        );
        assert_eq!(net.counts().unended(), 0, "{mode:?}");
    }

    let (mut net, _, _, _) = net(&[1, 2, 3], &[]);
    let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).expect("quiesces");
    assert_eq!(summary.counts, counts(3, 3, 0));
}
