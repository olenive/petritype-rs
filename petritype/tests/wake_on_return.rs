//! `Net::wake_on_return`: a function the net calls on a transition
//! function's thread each time the transition function of a firing it
//! launched returns, its own or one it launched in a net inside it, a
//! function the engine abandoned among them, once the result is with the
//! net. It only tells: nothing lands until the program calls the net. One
//! function per net, a later one replacing it for the calls in flight too,
//! and
//! `clear_wake_on_return` taking it off.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Event, FailureKind, Launch, Lent, Net, NetBuilder, NetError, Outcome, PlaceRef, TakeArc,
    TransitionId,
};

use crate::support;
use support::gate::{Gate, Returns};

/// A limit a transition function held at a gate runs out of. Its function is
/// abandoned whether or not its thread has called it by then.
const LIMIT: Duration = Duration::from_millis(100);

/// `Inbox -Work-> Out`, `tokens` in the inbox, `Work`'s transition function
/// passing `gate` first, with the real-time limit `limit` when one is
/// given.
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
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    assert!(firing.outcome().is_some_and(Outcome::landed));
    assert_eq!(net.count(out.id()), 1);
}

#[test]
fn a_later_function_replaces_the_first_for_a_transition_function_in_flight() {
    let gate = Gate::new();
    let (mut net, work, _) = work(&gate, 1, None);
    let (first, held) = sentinel();
    let calls = Arc::new(AtomicUsize::new(0));
    net.wake_on_return(counting(first, &calls));

    let firing = net.fire(work).unwrap().expect("named");
    assert!(
        held.upgrade().is_some(),
        "the net and its transition function hold the first"
    );
    let returns = Returns::of(&mut net);
    assert!(
        held.upgrade().is_none(),
        "the first is let go of, by the transition function in flight too"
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
        "let go of by the net and by the transition function in flight: nothing can call it"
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
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty());
    let own = net.id();
    assert!(
        net.drain_events().any(|event| event
            == Event::FunctionReturned {
                firing: id,
                transition: work,
                net: own,
                error: None,
            }),
        "its return is logged at the catch-up"
    );
    assert!(net.fire(work).unwrap().is_some(), "launches again");
}

/// A firing of a token's net that an unnamed `fire` launches and that runs
/// out of time leaves its function abandoned in that net, and its
/// return wakes the function of the net the `fire` was asked of, which the
/// net inside does not have.
#[test]
fn a_firing_inside_that_runs_out_of_time_wakes_the_outer_net_as_its_function_returns() {
    let abandoned = |net: &Net, desk: PlaceRef<Net>, token| {
        net.nested(desk.id(), token).unwrap()[0].1.abandoned().len()
    };
    let gate = Gate::new();
    let (inner, _, _) = work(&gate, 1, Some(LIMIT));
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner]);
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);

    let firing = net.fire_with(None, Launch::WAIT).unwrap();
    let firing = firing.expect("the inner Work");
    assert_eq!(firing.path().len(), 1, "inside");
    let failed = firing
        .outcome()
        .and_then(Outcome::failure)
        .expect("ended, out of time");
    assert_eq!(failed.kind, FailureKind::TimedOut);
    let (token, _) = net.tokens(desk.id()).next().unwrap();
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
        nets[0].1.catch_up().unwrap();
    })
    .unwrap();
    assert_eq!(abandoned(&net), 0, "its return noticed in the inner net");
    let again = net.fire(None).unwrap().expect("its token is back");
    assert!(
        net.wait(&[again]).unwrap()[0].landed(),
        "the net launches again, and the inner Work lands"
    );
}

/// A net that has no function runs its transition functions on a crew's
/// one worker, each one returning before the next is handed over.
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

/// `act` on the net `levels` levels down, through the place `Desk` of each
/// net on the way, lent by a scope at each.
fn down<R>(net: &mut Net, levels: usize, act: impl FnOnce(&mut Net) -> R) -> R {
    if levels == 0 {
        return act(net);
    }
    let desk = net.place_named("Desk").expect("a desk");
    let (token, _) = net.tokens(desk).next().expect("a net at the desk");
    net.nested_scope(desk, token, |nets| down(&mut *nets[0].1, levels - 1, act))
        .expect("the desk's net")
}

/// A transition function that a call on a net inside launches, the net
/// lent by a scope at any depth, a token's net or a subnet, wakes the
/// function of its tree, the outermost net's, when it returns, after the
/// scope has ended: the net inside has none of its own.
#[test]
fn a_function_launched_through_a_scope_wakes_the_tree_s_function_when_it_returns() {
    for (levels, subnet) in [(1, false), (2, false), (1, true)] {
        let gate = Gate::new();
        let (mut inner, work, out) = work(&gate, 1, None);
        let mut level = None;
        for _ in 0..levels {
            let mut b = NetBuilder::new();
            if subnet {
                level = Some(b.subnet_place("Level", inner));
            } else {
                let desk = b.place_nested::<Net>("Desk");
                b.seed(desk, [inner]);
            }
            inner = b.build().unwrap();
        }
        let mut net = inner;
        let returns = Returns::of(&mut net);
        let firing = match level {
            Some(level) => net
                .subnet_scope(level.id(), |inner| inner.fire(work))
                .unwrap(),
            None => down(&mut net, levels, |inner| inner.fire(work)),
        }
        .unwrap()
        .expect("named");

        gate.open();
        returns.next();
        let landed = match level {
            Some(level) => net
                .subnet_scope(level.id(), |inner| inner.catch_up().unwrap().len())
                .unwrap(),
            None => down(&mut net, levels, |inner| inner.catch_up().unwrap().len()),
        };
        assert_eq!(landed, 1, "{levels} {subnet}");
        assert!(firing.outcome().is_some_and(Outcome::landed));
        let counted = match level {
            Some(level) => net.subnet(level.id()).unwrap().count(out.id()),
            None => down(&mut net, levels, |inner| inner.count(out.id())),
        };
        assert_eq!(counted, 1, "{levels} {subnet}");
    }
}

/// What [`till_at`]'s one transition is: a plain one, one that waits for
/// its launch, or one of two tries, due again at once, whose first call
/// declines.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    Reserved,
    Retried,
}

/// What a declined call fails with.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// A till, `levels` nets down through the place `Desk` of each net on the
/// way: `Orders -Charge-> Paid`, one order, `Charge` of `kind`, its
/// function on a thread passing `gate` (with [`Kind::Retried`], its second
/// call); and the transition's id.
fn till_at(levels: usize, kind: Kind, gate: &Gate) -> (Net, TransitionId) {
    let gate = gate.clone();
    let calls = AtomicUsize::new(0);
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid").passing_on("order"),),
        move |order: Lent<u32>| -> Result<_, Declined> {
            if kind == Kind::Retried && calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(Declined);
            }
            gate.pass();
            Ok((order.pass_on(),))
        },
    );
    match kind {
        Kind::Plain => {}
        Kind::Reserved => {
            charge.waits_for_launch();
        }
        Kind::Retried => {
            charge
                .tries(2)
                .wait_between_tries(petritype::Timing::after(Duration::ZERO));
        }
    }
    let charge = charge.id();
    let mut net = b.build().unwrap();
    for _ in 0..levels {
        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        b.seed(desk, [net]);
        net = b.build().unwrap();
    }
    (net, charge)
}

/// Every way a call on a net a scope lends launches a transition function
/// gives it the tree's wake, the outermost net's, which the nets inside
/// lack: the launch of a reservation there; a try due there that a
/// catch-up there launches; one that a deep catch-up of the net around it
/// launches; and a firing there that an unnamed fire of the net around it,
/// or a run of that net, launches, each lent by a scope in turn. Where the
/// call lands the firing within it, the gate is open from the start.
#[test]
fn every_launch_through_a_scope_wakes_the_tree_s_function() {
    let acts: [(&str, Kind, usize); 5] = [
        ("a launch of a reservation", Kind::Reserved, 1),
        ("a try a catch-up launches", Kind::Retried, 1),
        ("a try a deep catch-up around launches", Kind::Retried, 2),
        ("an unnamed fire around", Kind::Plain, 2),
        ("a run around", Kind::Plain, 2),
    ];
    for (act, kind, levels) in acts {
        let gate = Gate::new();
        let (mut net, charge) = till_at(levels, kind, &gate);
        let returns = Returns::of(&mut net);
        match act {
            "a launch of a reservation" => {
                down(&mut net, 1, |till| {
                    let reserved = till.fire(charge).unwrap().expect("named");
                    till.launch(reserved.id(), petritype::control::Value::None)
                        .unwrap();
                });
                gate.open();
            }
            "a try a catch-up launches" | "a try a deep catch-up around launches" => {
                down(&mut net, levels, |till| till.fire(charge).unwrap());
                // The first call declines, and wakes the tree as it returns.
                returns.next();
                if levels == 1 {
                    down(&mut net, 1, Net::catch_up).unwrap();
                } else {
                    down(&mut net, 1, Net::catch_up_deep).unwrap();
                }
                let between = down(&mut net, levels, |till| till.firings_between_tries().len());
                assert_eq!(between, 0, "{act}: the try launched");
                gate.open();
            }
            "an unnamed fire around" => {
                gate.open();
                let fired = down(&mut net, 1, |around| around.fire(None).unwrap());
                let firing = fired.expect("the till's work");
                assert!(net.wait(&[firing]).unwrap()[0].landed());
            }
            _ => {
                gate.open();
                let one = Mode::ConcurrentWith {
                    threads: NonZeroUsize::MIN,
                };
                let ran = down(&mut net, 1, |around| {
                    drivers::run(around, one, Limits::default())
                });
                assert_eq!(ran.unwrap().counts.landed, 1, "{act}");
            }
        }
        returns.next();
        down(&mut net, levels, |till| {
            till.catch_up().unwrap();
            assert_eq!(till.firings_in_flight().len(), 0, "{act}: landed");
        });
    }
}
