//! The `tokio` feature's spawner: an async function on a Tokio runtime.
//! Nothing sleeps: a function waits on a `Signal` the test gives, and the
//! runtime is driven or shut down by the test.

#![cfg(feature = "tokio")]

use std::time::Duration;

use petritype::{FailureKind, Launch, Loan, Net, NetBuilder, NetError, Outcome, PlaceRef, TakeArc};

mod support;
use support::executors::Signal;

/// `Inbox` holding `7`, and `Fetch`, async, which waits for `signal` and
/// puts out its token plus one.
fn shop(signal: &Signal) -> (Net, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [7]);
    let signal = signal.clone();
    b.transition_async(
        "Fetch",
        (TakeArc::new(inbox).named("n"),),
        (out.named("out"),),
        move |n: Loan<u32>| {
            let signal = signal.clone();
            async move {
                signal.wait().await;
                (*n + 1,)
            }
        },
    );
    (b.build().unwrap(), inbox, out)
}

#[test]
fn an_async_function_runs_on_a_multi_thread_runtime_and_lands() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .build()
        .unwrap();
    let signal = Signal::new();
    signal.give();
    let (mut net, _, out) = shop(&signal);
    net.set_spawner(petritype::tokio::from_handle(runtime.handle().clone()))
        .unwrap();
    let firing = net.fire_with(None, Launch::WAIT).unwrap().unwrap();
    assert!(firing.outcome().is_some_and(Outcome::landed));
    assert_eq!(net.count(out.id()), 1);

    // `current` inside the runtime gives the same kind of spawner.
    let spawner = runtime
        .block_on(async { petritype::tokio::current() })
        .unwrap();
    assert!(format!("{spawner:?}").contains("threads of its own"));
}

#[test]
fn a_current_thread_runtime_s_spawner_refuses_a_wait() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let signal = Signal::new();
    signal.give();
    let (mut net, inbox, out) = shop(&signal);
    net.set_spawner(petritype::tokio::from_handle(runtime.handle().clone()))
        .unwrap();
    let refused = net.fire_with(None, Launch::WAIT);
    assert!(
        matches!(refused, Err(NetError::WaitWouldBlock(_))),
        "{refused:?}"
    );
    assert_eq!(net.count(inbox.id()), 1, "refused before it launched");

    // Launched without a wait, it lands once the program drives the
    // runtime, here by a turn of its own.
    let firing = net.fire(None).unwrap().unwrap();
    runtime.block_on(async {
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    });
    assert_eq!(net.catch_up().unwrap(), [firing]);
    assert_eq!(net.count(out.id()), 1);
}

#[test]
fn a_runtime_shut_down_fails_the_firing_as_cancelled() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    let signal = Signal::new();
    let (mut net, inbox, _) = shop(&signal);
    net.set_spawner(petritype::tokio::from_handle(runtime.handle().clone()))
        .unwrap();
    let firing = net.fire(None).unwrap().unwrap();
    signal.arrivals(1);
    runtime.shutdown_timeout(Duration::from_secs(20));
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    let failed = firing.outcome().and_then(Outcome::failure).unwrap();
    assert_eq!(failed.kind, FailureKind::Cancelled);
    assert_eq!(net.count(inbox.id()), 1, "its token is back");
}

#[test]
fn current_outside_a_runtime_is_the_error() {
    assert!(petritype::tokio::current().is_err());
}
