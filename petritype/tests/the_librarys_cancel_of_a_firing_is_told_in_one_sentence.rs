//! The library's own cancel of a firing is told in one sentence, as in the
//! Python library: `the firing was cancelled before it landed`, on the
//! firing's outcome and its `Failed`, true of a firing reserved, in flight
//! on a thread or as a task, or between tries, cancelled by `cancel`, by
//! `cancel_in_flight` or by an arc that cancels what is reserved; that an
//! async function was stopped is said in it, and between tries the try it
//! last failed follows it. Functions wait at gates; no test waits by time.

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use petritype::{
    Event, FailureKind, Firing, Lent, Loan, Net, NetBuilder, Outcome, Stepping, TakeArc, Timing,
    TransitionId,
};
use support::executors::{ByHand, Signal};
use support::gate::{Gate, Returns};

/// What the library's cancel of a firing says.
const CANCELLED: &str = "the firing was cancelled before it landed";

/// What it adds of an async function it stopped.
const STOPPED: &str = ": its async function was stopped, and nothing runs on";

/// How the library comes to cancel a firing of `Dry`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    /// Reserved, cancelled by its transition's name.
    ByName,
    /// Reserved, cancelled by its id.
    ById,
    /// Reserved, cancelled by `cancel_in_flight`.
    Reserved,
    /// In flight on a thread, cancelled by `cancel_in_flight`.
    OnAThread,
    /// In flight as an async task, cancelled by `cancel_in_flight`.
    AsATask,
    /// Between tries, cancelled by its id.
    BetweenTriesById,
    /// Between tries, cancelled by `cancel_in_flight`.
    BetweenTries,
    /// Reserved in the net of a token that an arc which cancels what is
    /// reserved takes.
    CancelsReserved,
}

const WAYS: [Way; 8] = [
    Way::ByName,
    Way::ById,
    Way::Reserved,
    Way::OnAThread,
    Way::AsATask,
    Way::BetweenTriesById,
    Way::BetweenTries,
    Way::CancelsReserved,
];

/// What a declined charge fails with.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// `Rack -Dry-> Shelf`, one pot on the rack, recording its events, `Dry`
/// declared by `declare`: the net and `Dry`.
fn kiln(declare: impl FnOnce(&mut NetBuilder, Rack) -> TransitionId) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let rack = b.place::<u32>("Rack");
    let shelf = b.place::<u32>("Shelf");
    b.seed(rack, [7]);
    let dry = declare(&mut b, (rack, shelf));
    let mut net = b.build().unwrap();
    net.record_events(true);
    (net, dry)
}

type Rack = (petritype::PlaceRef<u32>, petritype::PlaceRef<u32>);

/// `Dry`, inline, waiting for its launch.
fn reserving(b: &mut NetBuilder, (rack, shelf): Rack) -> TransitionId {
    b.transition(
        "Dry",
        (TakeArc::new(rack).named("pot"),),
        (shelf.named("pot"),),
        |pot: Lent<u32>| (*pot,),
    )
    .inline()
    .waits_for_launch()
    .id()
}

/// A firing of `Dry` the library cancels as `way` says, and the net whose
/// events tell it; a function on a thread it abandoned has returned by
/// then.
fn cancelled(way: Way) -> (Net, Firing) {
    match way {
        Way::ByName | Way::ById | Way::Reserved => {
            let (mut net, dry) = kiln(reserving);
            let firing = net.fire(dry).unwrap().expect("named");
            assert!(firing.is_reserved());
            match way {
                Way::ByName => assert_eq!(net.cancel(dry).unwrap(), firing),
                Way::ById => assert_eq!(net.cancel(firing.id()).unwrap(), firing),
                _ => assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&firing)),
            }
            (net, firing)
        }
        Way::OnAThread => {
            let gate = Gate::new();
            let held = gate.clone();
            let (mut net, dry) = kiln(|b, (rack, shelf)| {
                b.transition(
                    "Dry",
                    (TakeArc::new(rack).named("pot"),),
                    (shelf.named("pot"),),
                    move |pot: Lent<u32>| {
                        held.pass();
                        (*pot,)
                    },
                )
                .id()
            });
            let returns = Returns::of(&mut net);
            let firing = net.fire(dry).unwrap().expect("named");
            gate.arrivals(1);
            assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&firing));
            gate.open();
            returns.next();
            net.catch_up().unwrap();
            (net, firing)
        }
        Way::AsATask => {
            let signal = Signal::new();
            let waits = signal.clone();
            let (mut net, dry) = kiln(|b, (rack, shelf)| {
                b.transition_async(
                    "Dry",
                    (TakeArc::new(rack).named("pot"),),
                    (shelf.named("pot"),),
                    move |pot: Loan<u32>| {
                        let waits = waits.clone();
                        async move {
                            waits.wait().await;
                            (*pot,)
                        }
                    },
                )
                .id()
            });
            let by_hand = ByHand::new();
            net.set_spawner(by_hand.spawner()).unwrap();
            let firing = net.fire(dry).unwrap().expect("named");
            by_hand.run_until_stalled();
            assert_eq!(signal.arrived(), 1, "its function has begun");
            assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&firing));
            signal.give();
            by_hand.run_until_stalled();
            net.catch_up().unwrap();
            (net, firing)
        }
        Way::BetweenTriesById | Way::BetweenTries => {
            let calls = Arc::new(AtomicU32::new(0));
            let (mut net, dry) = kiln(|b, (rack, shelf)| {
                b.transition(
                    "Dry",
                    (TakeArc::new(rack).named("pot"),),
                    (shelf.named("pot"),),
                    move |pot: Lent<u32>| {
                        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                            return Err(Declined);
                        }
                        Ok((*pot,))
                    },
                )
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(std::time::Duration::from_secs(3_600)))
                .id()
            });
            let firing = net.fire(dry).unwrap().expect("named");
            assert!(firing.is_between_tries());
            if way == Way::BetweenTriesById {
                assert_eq!(net.cancel(firing.id()).unwrap(), firing);
            } else {
                assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&firing));
            }
            (net, firing)
        }
        Way::CancelsReserved => {
            let (inner, dry) = kiln(reserving);
            let mut b = NetBuilder::new();
            let dock = b.place_nested::<Net>("Dock");
            let gone = b.place::<u32>("Gone");
            b.stepping(dock, Stepping::Passive);
            b.seed(dock, [inner]);
            let eat = b
                .transition(
                    "Eat",
                    (TakeArc::new(dock).cancels_reserved().named("m"),),
                    (gone.named("n"),),
                    |_: Lent<Net>| (1u32,),
                )
                .inline()
                .id();
            let mut outer = b.build().unwrap();
            let token = outer.tokens(dock.id()).next().unwrap().0;
            let firing = outer
                .nested_scope(dock.id(), token, |nets| nets[0].1.fire(dry))
                .unwrap()
                .unwrap()
                .expect("named");
            assert!(firing.is_reserved());
            outer.record_events(true);
            outer.drain_events().for_each(drop);
            outer.fire(eat).unwrap().expect("named");
            (outer, firing)
        }
    }
}

/// The event inside every `Nested` and `Subnet` that wraps it.
fn innermost(event: &Event) -> &Event {
    match event {
        Event::Nested { event, .. } | Event::Subnet { event, .. } => innermost(event),
        other => other,
    }
}

/// The firing's outcome and its `Failed` say the one sentence, whichever
/// way the library cancelled it, which says so of an async function it
/// stopped; between tries, the try it last failed follows it.
#[test]
fn the_librarys_cancel_of_a_firing_is_told_in_one_sentence() {
    for way in WAYS {
        let (mut net, firing) = cancelled(way);
        let failed = match firing.outcome() {
            Some(Outcome::Failed(failed)) => failed.clone(),
            other => panic!("{way:?}: failed, not {other:?}"),
        };
        assert_eq!(failed.kind, FailureKind::Cancelled, "{way:?}");
        let became = if way == Way::AsATask { STOPPED } else { "" };
        let cancel = format!("{CANCELLED}{became}");
        assert_eq!(failed.error.to_string(), cancel, "{way:?}");
        let after = if matches!(way, Way::BetweenTriesById | Way::BetweenTries) {
            "; its try had failed: declined"
        } else {
            ""
        };
        let told = format!("{cancel}{after}");
        assert_eq!(failed.error_text(), told, "{way:?}");
        let failures: Vec<String> = net
            .drain_events()
            .filter_map(|event| match innermost(&event) {
                Event::Failed { kind, error, .. } => {
                    assert_eq!(*kind, FailureKind::Cancelled, "{way:?}");
                    Some(error.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(failures, [told], "{way:?}: its Failed");
    }
}
