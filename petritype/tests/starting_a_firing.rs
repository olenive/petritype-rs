//! `fire` starts a firing's transition function at its launch and returns
//! at once: on a thread of its own, or, for an inline transition, within
//! the launch. Its result waits with the net until a call lands it. Nothing
//! watches the time meanwhile: the net notices a firing out of time at its
//! next call that lands, and refuses a late result.

use std::thread;
use std::time::Duration;

use petritype::{
    Event, FailureKind, Firing, Lent, Net, NetBuilder, Outcome, PlaceRef, TakeArc, TransitionId,
};

use crate::support;
use support::gate::{Gate, Returns};

/// `Inbox -Work-> Out` with one token, the transition function waiting at
/// `gate`, limited to `limit`.
fn work(gate: Gate, limit: Duration) -> (Net, TransitionId, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [5]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>| {
                gate.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(limit)
        .id();
    (b.build().unwrap(), work, inbox, out)
}

/// The kinds of the `Failed` events and the `FunctionReturned`s the net
/// logged, in order.
fn ends(net: &mut Net) -> Vec<String> {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Failed { kind, .. } => Some(format!("failed {kind:?}")),
            Event::FunctionReturned { .. } => Some("returned".to_owned()),
            _ => None,
        })
        .collect()
}

/// The kind of a firing's failure, if it has failed.
fn failed_kind(firing: &Firing) -> Option<FailureKind> {
    firing
        .outcome()
        .and_then(Outcome::failure)
        .map(|failed| failed.kind)
}

#[test]
fn a_fired_firing_comes_home_at_a_catch_up_once_its_transition_function_has_returned() {
    let gate = Gate::new();
    let (mut net, work, _, out) = work(gate.clone(), Duration::from_secs(10));
    let returns = Returns::of(&mut net);
    let firing = net.fire(work).unwrap().expect("named");
    assert_eq!(net.in_flight(), [work], "in flight while its function runs");
    assert!(net.catch_up().unwrap().is_empty(), "nothing has returned");

    gate.open();
    returns.next();
    let ended = net.catch_up().unwrap();
    assert_eq!(ended, std::slice::from_ref(&firing));
    assert_eq!(ended[0].id(), firing.id());
    assert!(firing.outcome().is_some_and(Outcome::landed));
    assert_eq!(net.count(out.id()), 1);
    assert!(net.in_flight().is_empty());
}

/// A firing out of time fails at the next call that lands, its token back
/// and its function abandoned; the result that comes later is refused, and
/// the function's return is told at the call after it.
#[test]
fn a_late_result_is_refused_and_its_return_told() {
    let limit = Duration::from_millis(30);
    let gate = Gate::new();
    let (mut net, work, inbox, out) = work(gate.clone(), limit);
    net.record_events(true);
    let returns = Returns::of(&mut net);
    let firing = net.fire(work).unwrap().expect("named");
    // The transition function is held at its gate: the sleep only lets its
    // time run out.
    thread::sleep(limit * 2);
    assert_eq!(net.in_flight(), [work], "a read notices nothing");

    let failed = net.catch_up().unwrap();
    assert_eq!(failed, std::slice::from_ref(&firing), "noticed out of time");
    assert_eq!(failed_kind(&firing), Some(FailureKind::TimedOut));
    assert_eq!(ends(&mut net), ["failed TimedOut"]);
    assert_eq!(net.count(inbox.id()), 1, "its token back");
    assert_eq!(net.abandoned().len(), 1);

    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty(), "it returned");
    assert_eq!(ends(&mut net), ["returned"]);
    assert_eq!(net.count(out.id()), 0, "the late result was refused");
    assert_eq!(failed_kind(&firing), Some(FailureKind::TimedOut));
}

/// A late result that comes home before the net noticed fails as timed out
/// when it lands, with nothing left running. That the transition function
/// has returned is heard through `wake_on_return`; its call counts against
/// the thread limit until the failure is recorded.
#[test]
fn a_late_result_landed_before_the_net_noticed_fails_timed_out() {
    let limit = Duration::from_millis(30);
    let gate = Gate::new();
    let (mut net, work, inbox, _) = work(gate.clone(), limit);
    net.record_events(true);
    let returns = Returns::of(&mut net);
    let firing = net.fire(work).unwrap().expect("named");
    // The transition function is held at its gate: the sleep only lets its
    // time run out.
    thread::sleep(limit * 2);
    gate.open();
    returns.next();
    assert_eq!(
        net.threads_in_use().values().sum::<u64>(),
        1,
        "returned, its failure not yet recorded"
    );

    let outcomes = net.wait(&[firing]).unwrap();
    assert!(net.threads_in_use().is_empty(), "its failure is recorded");
    assert_eq!(
        outcomes[0].failure().map(|failed| failed.kind),
        Some(FailureKind::TimedOut)
    );
    assert_eq!(ends(&mut net), ["failed TimedOut"]);
    assert!(net.abandoned().is_empty(), "it returned");
    assert_eq!(net.count(inbox.id()), 1, "its token back");
}
