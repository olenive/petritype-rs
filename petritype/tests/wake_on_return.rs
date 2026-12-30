//! `Net::wake_on_return`: a function the net calls on a transition
//! function's thread as the transition function returns, a function the
//! engine abandoned among them, once the result is with the net. The
//! outermost net's is called for every return in its tree, and that of the
//! nearest net that was given one beside it. It only tells: nothing lands
//! until the program calls the net. One function per net, a later one
//! replacing it for the calls in flight too, and `clear_wake_on_return`
//! taking it off.

use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Waker};
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Event, FailureKind, FiringTask, Launch, Lent, Loan, Net, NetBuilder, NetError, Outcome,
    PlaceRef, Spawner, TakeArc, TransitionId,
};

use crate::support;
use support::gate::{Gate, PATIENCE, Returns, patiently};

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

/// A run has one worker, and two firings to give it one after the other. The function that
/// the net was given panics at each return: the worker goes on to the second firing, and both
/// land.
#[test]
fn a_wake_that_panics_does_not_stall_a_concurrent_run() {
    let (mut net, _, out) = work(&Gate::opened(), 2, None);
    let calls = Arc::new(AtomicUsize::new(0));
    let called = Arc::clone(&calls);
    net.wake_on_return(move || {
        called.fetch_add(1, Ordering::SeqCst);
        panic!("the bell is broken");
    });
    let one = Mode::ConcurrentWith {
        threads: NonZeroUsize::MIN,
    };
    let summary = patiently("the run", &mut net, move |net| {
        drivers::run(net, one, Limits::default())
    });
    assert_eq!(summary.expect("quiesces").counts.landed, 2);
    assert_eq!(net.count(out.id()), 2);
    drop(net);
    // The worker may still be on its way to the last call as the run ends.
    assert!(calls.load(Ordering::SeqCst) >= 1);
}

/// `act` on the net `levels` levels down, through the place `Desk` of each
/// net on the way, of tokens or of a subnet, lent by a scope at each.
fn down<R>(net: &mut Net, levels: usize, act: impl FnOnce(&mut Net) -> R) -> R {
    if levels == 0 {
        return act(net);
    }
    let desk = net.place_named("Desk").expect("a desk");
    if net.subnet(desk).is_some() {
        return net
            .subnet_scope(desk, |subnet| down(subnet, levels - 1, act))
            .expect("the desk's subnet");
    }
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
    till_in(levels, false, kind, gate)
}

/// The same, each `Desk` a subnet place where `subnets` says so.
fn till_in(levels: usize, subnets: bool, kind: Kind, gate: &Gate) -> (Net, TransitionId) {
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
        if subnets {
            b.subnet_place("Desk", net);
        } else {
            let desk = b.place_nested::<Net>("Desk");
            b.seed(desk, [net]);
        }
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

/// Which nets' functions were called, each named by the test that gave it.
struct Heard {
    tell: Sender<&'static str>,
    calls: Receiver<&'static str>,
}

impl Heard {
    fn new() -> Heard {
        let (tell, calls) = mpsc::channel();
        Heard { tell, calls }
    }

    /// Gives `net` a function that this hears as `name`.
    fn give(&self, net: &mut Net, name: &'static str) {
        let tell = self.tell.clone();
        net.wake_on_return(move || {
            // A test that has stopped listening has gone: nothing to tell.
            let _ = tell.send(name);
        });
    }

    /// Waits for the next call.
    fn next(&self) -> &'static str {
        self.calls
            .recv_timeout(PATIENCE)
            .expect("a transition function returns, and a function is called")
    }

    /// Every call not waited for yet, in the order of their names: the
    /// `calls` expected, or those that came in time, and then any other.
    /// `nets` are let go of once those have come, so that what a transition
    /// function's thread keeps is the last to hold a function given: the
    /// calls end once it has made its own, and none can come after.
    fn rest(self, nets: impl Sized, calls: usize) -> Vec<&'static str> {
        let expected = calls;
        let Heard { tell, calls } = self;
        let mut heard: Vec<&str> = (0..expected)
            .map_while(|_| calls.recv_timeout(PATIENCE).ok())
            .collect();
        drop((nets, tell));
        loop {
            match calls.recv_timeout(PATIENCE) {
                Ok(name) => heard.push(name),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => panic!("a function given is still held"),
            }
        }
        heard.sort_unstable();
        heard
    }
}

/// The yard, the car in it and the trailer in the car, as [`Heard`] names
/// them, each `Desk` of [`till_at`] a level.
const LEVELS: [&str; 3] = ["yard", "car", "trailer"];

/// Every way of launching a transition function of the net two levels down,
/// from the outermost net or through scopes; `Charge` is of the kind given.
const WAYS: [(&str, Kind); 10] = [
    ("a fire that leaves the choice to the net", Kind::Plain),
    ("a sequential run", Kind::Plain),
    ("a concurrent run", Kind::Plain),
    ("the same fire of the net between", Kind::Plain),
    ("a concurrent run of the net between", Kind::Plain),
    ("a fire through scopes", Kind::Plain),
    ("a step through scopes", Kind::Plain),
    ("a launch through scopes", Kind::Reserved),
    (
        "a later try, launched from the outermost net",
        Kind::Retried,
    ),
    ("a later try, launched through scopes", Kind::Retried),
];

/// Launches `Charge` of the net two levels down in the way `way` of
/// [`WAYS`], a later try once a function has heard the first call return:
/// which one that was.
fn launch_by(
    way: &str,
    net: &mut Net,
    charge: TransitionId,
    heard: &Heard,
) -> Option<&'static str> {
    let mut first = None;
    match way {
        "a fire that leaves the choice to the net" => {
            assert!(net.fire_with(None, Launch::WAIT).unwrap().is_some());
        }
        "a sequential run" => {
            drivers::run(net, Mode::Sequential, Limits::default()).unwrap();
        }
        "a concurrent run" => {
            drivers::run(net, Mode::Concurrent, Limits::default()).unwrap();
        }
        "the same fire of the net between" => {
            let fired = down(net, 1, |between| between.fire_with(None, Launch::WAIT));
            assert!(fired.unwrap().is_some());
        }
        "a concurrent run of the net between" => {
            down(net, 1, |between| {
                drivers::run(between, Mode::Concurrent, Limits::default()).map(drop)
            })
            .unwrap();
        }
        "a step through scopes" => {
            let stepped = down(net, 2, |till| till.step_with(Launch::WAIT));
            assert_eq!(stepped.unwrap().len(), 1);
        }
        "a fire through scopes" => {
            down(net, 2, |till| {
                till.fire_with(Some(charge), Launch::WAIT).map(drop)
            })
            .unwrap();
        }
        "a launch through scopes" => {
            down(net, 2, |till| {
                let reserved = till.fire(charge).unwrap().expect("named");
                let launched = till.launch(reserved.id(), petritype::control::Value::None);
                till.wait(&[launched.unwrap()]).map(drop)
            })
            .unwrap();
        }
        "a later try, launched from the outermost net" => {
            net.fire(None).unwrap();
            first = Some(heard.next());
            net.catch_up_deep().unwrap();
        }
        "a later try, launched through scopes" => {
            down(net, 2, |till| till.fire(charge).map(drop)).unwrap();
            first = Some(heard.next());
            down(net, 2, Net::catch_up).unwrap();
        }
        other => unreachable!("{other}"),
    }
    let between = down(net, 2, |till| till.firings_between_tries().len());
    assert_eq!(between, 0, "{way}: its last try launched");
    first
}

/// A transition function that returns two levels down calls the function of
/// the outermost net, and that of the nearest net that has one, its own net
/// first and then each net around it, whichever way it was launched, in
/// the nets of tokens and in subnets. Each is called once, also where the
/// nearest is the outermost net.
#[test]
fn a_return_calls_the_function_of_the_outermost_net_and_the_nearest_one() {
    let chains: [(&[usize], &[&str]); 7] = [
        (&[0], &["yard"]),
        (&[1], &["car"]),
        (&[2], &["trailer"]),
        (&[0, 1], &["car", "yard"]),
        (&[0, 2], &["trailer", "yard"]),
        (&[1, 2], &["trailer"]),
        (&[0, 1, 2], &["trailer", "yard"]),
    ];
    let ways = [false, true].map(|subnets| WAYS.map(|(way, kind)| (subnets, way, kind)));
    for (given, expected) in chains {
        for (subnets, way, kind) in ways.into_iter().flatten() {
            let gate = Gate::opened();
            let (mut net, charge) = till_in(2, subnets, kind, &gate);
            let heard = Heard::new();
            for &level in given {
                down(&mut net, level, |net| heard.give(net, LEVELS[level]));
            }
            let first = launch_by(way, &mut net, charge, &heard);
            // Once for each try.
            let tries = if kind == Kind::Retried { 2 } else { 1 };
            let expected: Vec<&str> = expected
                .iter()
                .flat_map(|&name| std::iter::repeat_n(name, tries))
                .collect();
            let mut calls = heard.rest(net, expected.len() - usize::from(first.is_some()));
            calls.extend(first);
            calls.sort_unstable();
            let names: Vec<&str> = given.iter().map(|&level| LEVELS[level]).collect();
            assert_eq!(calls, expected, "{names:?}, subnets {subnets}, {way}");
        }
    }
}

/// The nearest net that has a function may be several levels up: that of the
/// car hears a transition function three levels down return, launched from
/// the outermost net or through scopes, the nets between having none.
#[test]
fn a_return_calls_the_function_of_a_net_several_levels_up() {
    for through_scopes in [false, true] {
        let (mut net, charge) = till_at(3, Kind::Plain, &Gate::opened());
        let heard = Heard::new();
        heard.give(&mut net, "yard");
        down(&mut net, 1, |car| heard.give(car, "car"));
        if through_scopes {
            down(&mut net, 3, |till| till.fire(charge).map(drop)).unwrap();
        } else {
            net.fire(None).unwrap().expect("the innermost net's Charge");
        }
        let calls = heard.rest(net, 2);
        assert_eq!(calls, ["car", "yard"], "through scopes {through_scopes}");
    }
}

/// The yard and the car in it, each with a function, `Charge` of the car
/// in flight at `gate`, launched by the yard.
fn in_flight_in_a_car(gate: &Gate, heard: &Heard) -> Net {
    let (mut net, _) = till_at(1, Kind::Plain, gate);
    heard.give(&mut net, "yard");
    down(&mut net, 1, |car| heard.give(car, "car"));
    net.fire(None).unwrap().expect("the car's Charge");
    net
}

/// A function given or taken off while a transition function is in flight
/// counts for that one too: at the outermost net it leaves alone what the
/// net inside was given, and at the net inside it leaves the outermost
/// net's alone. A net inside whose own was taken off calls the outermost
/// net's once.
#[test]
fn a_function_replaced_or_cleared_counts_for_what_is_in_flight() {
    type Change = fn(&mut Net, &Heard);
    let changes: [(&str, Change, &[&str]); 6] = [
        (
            "the yard's replaced",
            |net, heard| heard.give(net, "another yard"),
            &["another yard", "car"],
        ),
        (
            "the yard's cleared",
            |net, _| net.clear_wake_on_return(),
            &["car"],
        ),
        (
            "the car's replaced",
            |net, heard| down(net, 1, |car| heard.give(car, "another car")),
            &["another car", "yard"],
        ),
        (
            "the car's cleared",
            |net, _| down(net, 1, Net::clear_wake_on_return),
            &["yard"],
        ),
        (
            "both cleared, the car's first",
            |net, _| {
                down(net, 1, Net::clear_wake_on_return);
                net.clear_wake_on_return();
            },
            &[],
        ),
        (
            "both cleared, the yard's given again",
            |net, heard| {
                net.clear_wake_on_return();
                down(net, 1, Net::clear_wake_on_return);
                heard.give(net, "another yard");
            },
            &["another yard"],
        ),
    ];
    for (change, act, expected) in changes {
        let gate = Gate::new();
        let heard = Heard::new();
        let mut net = in_flight_in_a_car(&gate, &heard);
        act(&mut net, &heard);
        gate.open();
        assert_eq!(heard.rest(net, expected.len()), expected, "{change}");
    }
}

/// A net inside whose function is taken off while a transition function of it
/// is in flight has that one call the function of the nearest net around it
/// that was given one, beside the outermost net's.
#[test]
fn a_function_cleared_leaves_that_of_the_next_net_around() {
    let gate = Gate::new();
    let (mut net, _) = till_at(2, Kind::Plain, &gate);
    let heard = Heard::new();
    for (level, name) in LEVELS.into_iter().enumerate() {
        down(&mut net, level, |net| heard.give(net, name));
    }
    net.fire(None).unwrap().expect("the trailer's Charge");
    down(&mut net, 2, Net::clear_wake_on_return);
    gate.open();
    assert_eq!(heard.rest(net, 2), ["car", "yard"]);
}

/// Of two functions that hear one return, the one that panics does not keep
/// the other from being called, whichever it is, and the result is with the
/// net before either.
#[test]
fn a_function_that_panics_keeps_no_other_from_being_called() {
    for panicking in ["yard", "car"] {
        let gate = Gate::new();
        let (mut net, _) = till_at(1, Kind::Plain, &gate);
        let heard = Heard::new();
        for (level, name) in [(0, "yard"), (1, "car")] {
            let tell = heard.tell.clone();
            down(&mut net, level, |net| {
                net.wake_on_return(move || {
                    let _ = tell.send(name);
                    assert_ne!(name, panicking, "this function panics, as the test has it");
                });
            });
        }
        let firing = net.fire(None).unwrap().expect("the car's Charge");
        gate.open();
        heard.next();
        net.catch_up_deep().unwrap();
        assert!(
            firing.outcome().is_some_and(Outcome::landed),
            "{panicking}: with the net by the first call"
        );
        assert_eq!(heard.rest(net, 1).len(), 1, "{panicking}: both were called");
    }
}

/// A net at the place `Desk` of a new tree, whose outermost net has a
/// function heard as `name`.
fn yard_with(car: Net, heard: &Heard, name: &'static str) -> Net {
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.port(desk);
    let mut yard = b.build().unwrap();
    heard.give(&mut yard, name);
    yard.put(desk, car);
    yard
}

/// The function of the net whose tree a transition function was launched in
/// is called as it returns, also where its net has left that tree with its
/// token since; so is that of the outermost net of the tree its net has
/// entered since.
#[test]
fn a_net_that_leaves_and_enters_a_tree_as_its_function_runs_is_heard_in_both() {
    for own in [false, true] {
        for enters in [false, true] {
            let gate = Gate::new();
            let heard = Heard::new();
            let (car, charge) = till_at(0, Kind::Plain, &gate);
            let mut yard = yard_with(car, &heard, "yard");
            let desk = yard.place_ref::<Net>("Desk").unwrap();
            down(&mut yard, 1, |car| {
                if own {
                    heard.give(car, "car");
                }
                car.fire(charge).unwrap().expect("named");
            });
            gate.arrivals(1);
            // Its function abandoned, the car may leave with its token.
            yard.cancel_in_flight();
            let [mut net] = <[Net; 1]>::try_from(yard.take(desk, 1)).unwrap();
            if enters {
                net = yard_with(net, &heard, "another yard");
            }
            let mut expected = vec!["yard"];
            if own {
                expected.insert(0, "car");
            }
            if enters {
                expected.insert(0, "another yard");
            }
            gate.open();
            let calls = heard.rest((yard, net), expected.len());
            assert_eq!(calls, expected, "own {own}, enters {enters}");
        }
    }
}

/// A net taken out of its tree is the outermost net of a tree of its own: a
/// transition function that runs on in a net inside it, which has a function
/// too, calls the taken net's as it returns.
#[test]
fn a_net_taken_out_of_its_tree_hears_the_nets_inside_it_return() {
    let gate = Gate::new();
    let heard = Heard::new();
    let (mut car, charge) = till_at(1, Kind::Plain, &gate);
    heard.give(&mut car, "car");
    down(&mut car, 1, |trailer| heard.give(trailer, "trailer"));
    let mut yard = yard_with(car, &heard, "yard");
    let desk = yard.place_ref::<Net>("Desk").unwrap();
    down(&mut yard, 2, |trailer| trailer.fire(charge).map(drop)).unwrap();
    gate.arrivals(1);
    yard.cancel_in_flight();
    let taken = yard.take(desk, 1);
    gate.open();
    assert_eq!(heard.rest((yard, taken), 3), ["car", "trailer", "yard"]);
}

/// A net put into a tree as its transition function runs, launched before
/// it entered, calls the outermost net's function when that returns, beside
/// its own; one given to the outermost net later counts as well.
#[test]
fn a_function_launched_before_its_net_entered_a_tree_wakes_the_tree() {
    for own in [false, true] {
        let gate = Gate::new();
        let heard = Heard::new();
        let (mut car, charge) = till_at(0, Kind::Plain, &gate);
        if own {
            heard.give(&mut car, "car");
        }
        car.fire(charge).unwrap().expect("named");
        gate.arrivals(1);
        // A net with a firing in flight enters no tree, and one with an
        // abandoned function does.
        car.cancel_in_flight();
        let mut yard = yard_with(car, &heard, "yard");
        heard.give(&mut yard, "the yard's later one");
        gate.open();
        let expected: &[&str] = match own {
            true => &["car", "the yard's later one"],
            false => &["the yard's later one"],
        };
        assert_eq!(heard.rest(yard, expected.len()), expected, "own {own}");
    }
}

/// A net that takes on the functions of the net it replaces has their
/// returns call what it is given, before it takes them on or after, and no
/// longer what the net replaced and a net inside that one were given. Until
/// it is given anything they call those still.
#[test]
fn a_net_that_takes_functions_on_has_them_call_what_it_was_given_alone() {
    let cases: [(&str, bool, bool, &[&str]); 4] = [
        ("given before", true, false, &["new yard"]),
        ("given after", false, true, &["new yard"]),
        ("given twice", true, true, &["new yard"]),
        ("given nothing", false, false, &["car", "yard"]),
    ];
    for (case, before, after, expected) in cases {
        let gate = Gate::new();
        let heard = Heard::new();
        let replaced = in_flight_in_a_car(&gate, &heard);
        let mut new = NetBuilder::new().build().unwrap();
        if before {
            heard.give(&mut new, "new yard");
        }
        new.continue_abandoned(&replaced);
        if after {
            heard.give(&mut new, "new yard");
        }
        gate.open();
        let calls = heard.rest((replaced, new), expected.len());
        assert_eq!(calls, expected, "{case}");
    }
}

/// So it is of a net inside another that takes functions on: the outermost
/// net of its tree hears them return.
#[test]
fn a_net_inside_that_takes_functions_on_has_them_wake_its_tree() {
    let gate = Gate::new();
    let heard = Heard::new();
    let replaced = in_flight_in_a_car(&gate, &heard);
    let new = NetBuilder::new().build().unwrap();
    let mut around = yard_with(new, &heard, "around");
    down(&mut around, 1, |new| new.continue_abandoned(&replaced));
    gate.open();
    let calls = heard.rest((replaced, around), 3);
    assert_eq!(calls, ["around", "car", "yard"]);
}

/// Once the outermost net is dropped, a transition function still running
/// in a net inside that was given a function calls that one alone.
#[test]
fn a_net_that_is_dropped_is_told_nothing_of_a_net_inside_with_its_own() {
    let gate = Gate::new();
    let heard = Heard::new();
    let net = in_flight_in_a_car(&gate, &heard);
    gate.arrivals(1);
    drop(net);
    gate.open();
    assert_eq!(heard.rest((), 1), ["car"]);
}

/// The yard and the car in it, each with a function, that of the net
/// `panicking` panicking once it has told; and the one task of the car's
/// `Charge`, an async function, which the yard launched.
fn a_task_in_a_car(heard: &Heard, panicking: Option<&'static str>) -> (Net, FiringTask) {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let take = (TakeArc::new(orders).named("n"),);
    let charge = |n: Loan<u32>| async move { (*n,) };
    b.transition_async("Charge", take, (paid.named("paid"),), charge);
    let mut yard = yard_with(b.build().unwrap(), heard, "yard");
    for (level, name) in [(0, "yard"), (1, "car")] {
        let tell = heard.tell.clone();
        down(&mut yard, level, |net| {
            net.wake_on_return(move || {
                let _ = tell.send(name);
                assert_ne!(Some(name), panicking, "it panics, as the test has it");
            });
        });
    }
    let queue: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
    let tasks = Arc::clone(&queue);
    yard.set_spawner(Spawner::on_calling_thread(move |task| {
        tasks.lock().unwrap().push(task);
        Ok(())
    }))
    .unwrap();
    yard.fire(None).unwrap().expect("the car's Charge");
    let task = queue.lock().unwrap().pop().unwrap();
    (yard, task)
}

/// An async function of a net inside calls both functions, each once, in
/// the step of its task that returns, on the thread that polls it. Where one
/// of them panics, the other is called all the same, the step ends as it does
/// without a panic, and the firing lands.
#[test]
fn an_async_function_inside_calls_both_functions() {
    for panicking in [None, Some("car"), Some("yard")] {
        let heard = Heard::new();
        let (mut yard, mut task) = a_task_in_a_car(&heard, panicking);
        assert!(heard.calls.try_recv().is_err(), "it has not returned");
        let mut cx = Context::from_waker(Waker::noop());
        let polled = catch_unwind(AssertUnwindSafe(|| Pin::new(&mut task).poll(&mut cx)));
        let calls: Vec<&str> = heard.calls.try_iter().collect();
        assert_eq!(calls, ["car", "yard"], "{panicking:?}");
        assert!(
            polled.is_ok_and(|polled| polled.is_ready()),
            "{panicking:?}"
        );
        assert_eq!(yard.catch_up_deep().unwrap().len(), 1, "{panicking:?}");
    }
}
