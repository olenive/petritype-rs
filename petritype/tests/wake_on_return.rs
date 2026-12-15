//! `Net::wake_on_return`: a function the net calls on a body's thread each
//! time the body of a firing it launched returns, its own or one it
//! launched in a net inside it, a function the engine abandoned among
//! them, once the result is with the net. It only tells: nothing lands
//! until the program calls the net. One function per net, a later one
//! replacing it for the bodies in flight too, and
//! `clear_wake_on_return` taking it off.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Event, FailureKind, Lent, Net, NetBuilder, NetError, Outcome, PlaceRef, TakeArc, TransitionId,
};

mod support;
use support::gate::{Gate, Returns};

/// A limit a body held at a gate runs past. Its thread must start the
/// body before the limit for the function to be abandoned while it runs;
/// a test that finds it was not started tries again with a fresh net.
const LIMIT: Duration = Duration::from_millis(100);

/// How many fresh nets a test tries before it gives up on a body's thread
/// starting it within [`LIMIT`].
const TRIES: usize = 10;

/// `Inbox -Work-> Out`, `tokens` in the inbox, `Work`'s body passing
/// `gate` first, with the real-time limit `limit` when one is given.
fn work(gate: &Gate, tokens: u32, limit: Option<Duration>) -> (Net, TransitionId, PlaceRef<u32>) {
    let gate = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, 0..tokens);
    let mut work = b.transition(
        "Work",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        move |n: Lent<u32>| {
            gate.pass();
            (n.pass_on(),)
        },
    );
    if let Some(limit) = limit {
        work.real_time_limit(limit);
    }
    let work = work.id();
    (b.build().expect("one transition"), work, out)
}

/// A function that counts its calls and holds `sentinel`, which lives as
/// long as the function does.
fn counting(sentinel: Arc<()>, calls: &Arc<AtomicUsize>) -> impl Fn() + Send + Sync + 'static {
    let calls = Arc::clone(calls);
    move || {
        let _held = &sentinel;
        calls.fetch_add(1, Ordering::SeqCst);
    }
}

/// A sentinel, and the weak handle that says whether anything still holds
/// it.
fn sentinel() -> (Arc<()>, Weak<()>) {
    let sentinel = Arc::new(());
    let weak = Arc::downgrade(&sentinel);
    (sentinel, weak)
}

#[test]
fn a_return_wakes_the_program_and_the_catch_up_that_follows_lands_it() {
    let gate = Gate::new();
    let (mut net, work, out) = work(&gate, 1, None);
    let returns = Returns::of(&mut net);

    let firing = net.fire(work).unwrap().expect("named");
    assert!(firing.outcome().is_none(), "in flight");
    gate.open();
    returns.next();

    // The result is with the net by the time the function is called: the
    // catch-up that follows finds it, and nothing landed before it.
    assert!(firing.outcome().is_none(), "nothing lands outside a call");
    assert_eq!(net.catch_up(), std::slice::from_ref(&firing));
    assert!(firing.outcome().is_some_and(Outcome::landed));
    assert_eq!(net.count(out.id()), 1);
}

#[test]
fn a_later_function_replaces_the_first_for_a_body_in_flight() {
    let gate = Gate::new();
    let (mut net, work, _) = work(&gate, 1, None);
    let (first, held) = sentinel();
    let calls = Arc::new(AtomicUsize::new(0));
    net.wake_on_return(counting(first, &calls));

    let firing = net.fire(work).unwrap().expect("named");
    assert!(
        held.upgrade().is_some(),
        "the net and its body hold the first"
    );
    let returns = Returns::of(&mut net);
    assert!(
        held.upgrade().is_none(),
        "the first is let go of, by the body in flight too"
    );

    gate.open();
    returns.next();
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    assert_eq!(calls.load(Ordering::SeqCst), 0, "the first is never called");
}

#[test]
fn a_cleared_function_is_let_go_of_at_once_and_no_return_calls_anything() {
    let gate = Gate::new();
    let (mut net, work, out) = work(&gate, 2, None);
    let (function, held) = sentinel();
    let calls = Arc::new(AtomicUsize::new(0));
    net.wake_on_return(counting(function, &calls));

    let firing = net.fire(work).unwrap().expect("named");
    net.clear_wake_on_return();
    assert!(
        held.upgrade().is_none(),
        "let go of by the net and by the body in flight: nothing can call it"
    );
    gate.open();
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    let again = net.fire(work).unwrap().expect("named");
    net.wait(&[again]).unwrap();
    assert_eq!(net.count(out.id()), 2, "the net works as before");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// A function the engine abandoned, here as its firing is cancelled while
/// it runs, wakes the program when it returns; the catch-up that follows
/// logs its return, and the net launches again.
#[test]
fn an_abandoned_function_wakes_the_program_when_it_returns() {
    let gate = Gate::new();
    let (mut net, work, _) = work(&gate, 1, None);
    net.record_events(true);
    let returns = Returns::of(&mut net);

    let firing = net.fire(work).unwrap().expect("named");
    let id = firing.id();
    gate.arrivals(1);
    assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&firing));
    assert_eq!(net.abandoned().len(), 1, "its function runs on");

    gate.open();
    returns.next();
    net.catch_up();
    assert!(net.abandoned().is_empty());
    let own = net.id();
    assert!(
        net.drain_events().any(|event| event
            == Event::FunctionReturned {
                firing: id,
                transition: work,
                net: own,
            }),
        "its return is logged at the catch-up"
    );
    assert!(net.fire(work).unwrap().is_some(), "launches again");
}

/// An unnamed `fire` runs a firing of a token's net within the call; one
/// that runs out of time leaves its function abandoned in that net, and its
/// return wakes the function of the net the `fire` was asked of, which the
/// net inside does not have.
#[test]
fn a_firing_inside_that_runs_out_of_time_wakes_the_outer_net_as_its_function_returns() {
    let abandoned = |net: &Net, desk: PlaceRef<Net>, token| {
        net.nested(desk.id(), token).unwrap()[0].1.abandoned().len()
    };
    // The test thread is inside the unnamed `fire` while the inner body's
    // thread starts it, so it cannot wait for the start: a body its thread
    // started only after the limit never runs and is not abandoned, and the
    // test then tries again on a fresh net.
    let (gate, mut net, desk, token, returns) = (0..TRIES)
        .find_map(|_| {
            let gate = Gate::new();
            let (inner, _, _) = work(&gate, 1, Some(LIMIT));
            let mut b = NetBuilder::new();
            let desk = b.place_nested::<Net>("Desk");
            b.seed(desk, [inner]);
            let mut net = b.build().unwrap();
            let returns = Returns::of(&mut net);

            let firing = net.fire(None).unwrap().expect("the inner Work");
            assert_eq!(firing.path().len(), 1, "inside");
            let failed = firing
                .outcome()
                .and_then(Outcome::failure)
                .expect("ended within the call, out of time");
            assert_eq!(failed.kind, FailureKind::TimedOut);
            let (token, _) = net.tokens(desk.id()).next().unwrap();
            (abandoned(&net, desk, token) == 1).then_some((gate, net, desk, token, returns))
        })
        .expect("a body's thread started it within the limit");
    let abandoned = |net: &Net| abandoned(net, desk, token);
    assert_eq!(abandoned(&net), 1, "abandoned in the inner net");
    assert!(net.abandoned().is_empty(), "not in the outer");
    assert!(matches!(
        net.fire(None),
        Err(NetError::FunctionStillRunning(_))
    ));

    gate.open();
    returns.next();
    net.nested_scope(desk.id(), token, |nets| {
        nets[0].1.catch_up();
    })
    .unwrap();
    assert_eq!(abandoned(&net), 0, "its return noticed in the inner net");
    let again = net.fire(None).unwrap().expect("its token is back");
    assert!(
        again.outcome().is_some_and(Outcome::landed),
        "the net launches again, and the inner Work lands within the call"
    );
}

/// A net that has no function runs its bodies on a crew's one
/// worker, each one returning before the next is handed over.
#[test]
fn a_net_with_no_function_runs_as_before() {
    let gate = Gate::new();
    gate.open();
    let (mut net, _, out) = work(&gate, 6, None);
    let one = Mode::ConcurrentWith {
        threads: NonZeroUsize::MIN,
    };
    let summary = drivers::run(&mut net, one, Limits::default()).expect("quiesces");
    assert_eq!(summary.counts.landed, 6);
    assert_eq!(net.count(out.id()), 6);
}
