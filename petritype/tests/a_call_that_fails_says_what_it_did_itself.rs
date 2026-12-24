//! `Net::take_own_change`: what a fire, a step, a launch or a cancel that
//! failed did itself, beside what it found to land and the tries it found
//! due. It is what the protocol runner answers a request by.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use petritype::control::Value;
use petritype::{
    Clock, Event, FiringId, Lent, Net, NetBuilder, NetError, Observing, SystemTime, TakeArc,
    Timing, TransitionId,
};

struct Desk {
    net: Net,
    file: TransitionId,
    post: TransitionId,
    retry: TransitionId,
}

/// `File` waits for its launch, two at once; `Post` is inline; `Retry`,
/// inline, fails its first try, the next due a second after. An observer
/// panics at each event `seen` picks.
fn desk(seen: fn(&Event) -> bool) -> Desk {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    let papers = b.place::<u32>("Papers");
    let letters = b.place::<u32>("Letters");
    let jobs = b.place::<u32>("Jobs");
    b.seed(papers, [1, 2]);
    b.seed(letters, [3]);
    b.seed(jobs, [4]);
    let file = b
        .transition(
            "File",
            (TakeArc::new(papers).named("paper"),),
            (),
            |_: Lent<u32>| {},
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .inline()
        .id();
    let post = b
        .transition(
            "Post",
            (TakeArc::new(letters).named("letter"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .id();
    let failed = AtomicBool::new(false);
    let retry = b
        .transition(
            "Retry",
            (TakeArc::new(jobs).named("job"),),
            (),
            move |_: Lent<u32>| assert!(failed.swap(true, Ordering::SeqCst), "not yet"),
        )
        .tries(2)
        .wait_between_tries(Timing::after(Duration::from_secs(1)))
        .inline()
        .id();
    let mut net = b.build().expect("a desk");
    net.observe_with(
        move |event, _, _| assert!(!seen(event), "the observer broke"),
        Observing {
            stop_on_failure: true,
            ..Observing::default()
        },
    );
    Desk {
        net,
        file,
        post,
        retry,
    }
}

/// The ids of what the last call did itself, where `call` panicked.
fn own<R>(net: &mut Net, call: impl FnOnce(&mut Net) -> R) -> Vec<FiringId> {
    assert!(
        catch_unwind(AssertUnwindSafe(|| call(&mut *net))).is_err(),
        "the observer's panic goes on"
    );
    ids(net)
}

fn ids(net: &mut Net) -> Vec<FiringId> {
    net.take_own_change()
        .iter()
        .map(|firing| firing.id())
        .collect()
}

#[test]
fn a_call_that_fails_gives_the_firings_it_launched_reserved_or_cancelled() {
    let Desk {
        mut net,
        file,
        post,
        ..
    } = desk(|_| true);
    let first = own(&mut net, |net| net.fire(file));
    assert_eq!(first.len(), 1, "reserved by name");
    assert!(ids(&mut net).is_empty(), "taken");
    let second = own(&mut net, |net| net.fire(None));
    assert_eq!(second.len(), 1, "reserved by the net's choice");
    assert_eq!(own(&mut net, |net| net.fire(post)).len(), 1);
    assert_eq!(own(&mut net, |net| net.launch(file, Value::None)), first);
    let cancelled = catch_unwind(AssertUnwindSafe(|| net.cancel(file)));
    assert!(cancelled.is_err());
    let [firing] = &net.take_own_change()[..] else {
        panic!("one firing");
    };
    assert_eq!(firing.id(), second[0]);
    assert!(firing.outcome().is_some(), "it has ended");
}

#[test]
fn a_call_that_does_not_fail_or_did_nothing_itself_gives_none() {
    let Desk { mut net, file, .. } = desk(|_| false);
    net.fire(file).expect("reserved");
    assert!(ids(&mut net).is_empty(), "it did not fail");
    net.cancel(file).expect("cancelled");
    assert!(ids(&mut net).is_empty(), "nor did the cancel");
    assert!(matches!(net.cancel(file), Err(NetError::NotReserved(_))));
    assert!(ids(&mut net).is_empty(), "refused");
}

/// The try due launches, and then the call is refused: that try is not the
/// call's own change. So too of a try whose launch an observer panics at.
#[test]
fn a_try_found_due_is_not_among_them() {
    for seen in [
        |_: &Event| false,
        |event: &Event| matches!(event, Event::TryLaunched { .. }),
    ] {
        for call in [
            |net: &mut Net, file| net.launch(file, Value::None).map(drop),
            |net: &mut Net, file| net.cancel(file).map(drop),
        ] {
            let Desk {
                mut net,
                file,
                retry,
                ..
            } = desk(seen);
            net.fire(retry).expect("its first try fails");
            net.advance().expect("the next is due");
            let called = catch_unwind(AssertUnwindSafe(|| call(&mut net, file)));
            assert!(!matches!(called, Ok(Ok(()))));
            assert_eq!(net.counts().landed, 1, "the try launched and landed");
            assert!(ids(&mut net).is_empty());
        }
    }
}
