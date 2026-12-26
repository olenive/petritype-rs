//! The calls a program launches with: `fire` and `step` return at launch, the
//! result of a transition function that has returned waits with the net
//! until a call lands it, `wait` and `catch_up` land, the thread limit and
//! the hold apply to every launch, and a refusal says why.

use std::num::NonZeroUsize;

use petritype::control::{Control, Pressed, Value};
use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal};
use petritype::{
    Clock, Event, FailureKind, Firing, Launch, Lent, ManualTime, Net, NetBuilder, NetError,
    NotEnabledReason, Outcome, PlaceRef, PressError, Stepping, TakeArc, TieBreak, TransitionId,
    Waited,
};

use crate::support;
use support::gate::{Gate, Returns};

fn threads(n: usize) -> Option<NonZeroUsize> {
    NonZeroUsize::new(n)
}

/// A thread limit of `n`, the call returning at launch.
fn limited(n: usize) -> Launch {
    Launch {
        threads: threads(n),
        wait: false,
    }
}

/// A transition `name` taking a `u32` from `from` into `to`, its transition
/// function on a thread held at `held`.
fn gated(
    b: &mut NetBuilder,
    name: &str,
    from: PlaceRef<u32>,
    to: PlaceRef<u32>,
    held: Gate,
) -> TransitionId {
    b.transition(
        name,
        (TakeArc::new(from).named("in"),),
        (to.named("out").passing_on("in"),),
        move |n: Lent<u32>| {
            held.pass();
            (n.pass_on(),)
        },
    )
    .id()
}

/// A transition `name` taking a `u32` from `from` into `to`, at once.
fn plain(b: &mut NetBuilder, name: &str, from: PlaceRef<u32>, to: PlaceRef<u32>) -> TransitionId {
    b.transition(
        name,
        (TakeArc::new(from).named("in"),),
        (to.named("out").passing_on("in"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .id()
}

fn launched_and_ended(net: &mut Net) -> Vec<(&'static str, TransitionId)> {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Launched { transition, .. } => Some(("launched", transition)),
            Event::Landed { transition, .. } => Some(("landed", transition)),
            Event::Failed { transition, .. } => Some(("failed", transition)),
            _ => None,
        })
        .collect()
}

// ----- returning at launch, and landing at a call --------------------------

/// A named `fire` returns at launch with the firing, its tokens taken; the
/// transition function returns on its thread and its result waits with the
/// net, which does not change until a call lands it.
#[test]
fn a_fire_returns_at_launch_and_the_result_waits_for_a_call() {
    let gate = Gate::new();

    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let work = gated(&mut b, "Work", inbox, out, held);
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);

    let firing = net.fire(work).unwrap().expect("named: launched");
    assert_eq!((firing.transition(), firing.path()), (work, &[][..]));
    assert!(firing.outcome().is_none(), "in flight");
    assert_eq!((net.count(inbox.id()), net.in_flight()), (0, vec![work]));

    gate.open();
    returns.next();
    // The transition function has returned, and nothing has called the net
    // since.
    assert_eq!((net.count(out.id()), net.in_flight()), (0, vec![work]));
    assert!(firing.outcome().is_none(), "its result waits with the net");

    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    assert!(
        matches!(firing.outcome(), Some(Outcome::Landed { produced, .. }) if produced.len() == 1)
    );
    assert_eq!(net.count(out.id()), 1);
    assert!(net.catch_up().unwrap().is_empty(), "nothing more to land");
}

/// Each `fire` and `step` first lands what has returned, in the order it
/// was launched, before it launches anything.
#[test]
fn a_fire_or_a_step_lands_what_has_returned_first() {
    let first = Gate::new();

    let held_first = first.clone();
    let second = Gate::new();

    let held_second = second.clone();
    let mut b = NetBuilder::new();
    let a_in = b.place::<u32>("AIn");
    let b_in = b.place::<u32>("BIn");
    let c_in = b.place::<u32>("CIn");
    let out = b.place::<u32>("Out");
    b.seed(a_in, [1]);
    b.seed(b_in, [2]);
    b.seed(c_in, [3, 4]);
    let a = gated(&mut b, "A", a_in, out, held_first);
    let bee = gated(&mut b, "B", b_in, out, held_second);
    let c = b
        .transition(
            "C",
            (TakeArc::new(c_in).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let returns = Returns::of(&mut net);

    net.fire_with(a, limited(2)).unwrap().unwrap();
    net.fire_with(bee, limited(2)).unwrap().unwrap();
    second.open();
    returns.next();
    first.open();
    returns.next();
    net.fire(c).unwrap();
    assert_eq!(
        launched_and_ended(&mut net),
        [
            ("launched", a),
            ("launched", bee),
            ("landed", a),
            ("landed", bee),
            ("launched", c),
            ("landed", c),
        ],
        "both came home before the fire of C, and landed in launch order first"
    );
    let firings = net.step().unwrap();
    assert_eq!(firings.len(), 1, "C once more");
    net.wait(&firings).unwrap();
    assert_eq!(net.count(out.id()), 4);
}

/// `wait` blocks until each firing it is given has ended, landing what
/// returns meanwhile; a firing that has ended answers at once; one in
/// flight in another net is refused.
#[test]
fn wait_lands_until_each_has_ended_and_refuses_another_nets_firing() {
    let gate = Gate::new();

    let held = gate.clone();
    let mut b = NetBuilder::new();
    let quick_in = b.place::<u32>("QuickIn");
    let slow_in = b.place::<u32>("SlowIn");
    let out = b.place::<u32>("Out");
    b.seed(quick_in, [1]);
    b.seed(slow_in, [2]);
    let quick = plain(&mut b, "Quick", quick_in, out);
    let slow = gated(&mut b, "Slow", slow_in, out, held);
    let mut net = b.build().unwrap();

    let quick = net.fire_with(quick, limited(2)).unwrap().unwrap();
    let slow = net.fire_with(slow, limited(2)).unwrap().unwrap();
    let outcomes = net.wait(std::slice::from_ref(&quick)).unwrap();
    assert!(outcomes[0].landed());
    assert!(slow.outcome().is_none(), "still in flight");

    let mut other = {
        let mut b = NetBuilder::new();
        b.place::<u32>("Nothing");
        b.build().unwrap()
    };
    let refused = other.wait(std::slice::from_ref(&slow)).unwrap_err();
    assert!(
        matches!(refused, NetError::ForeignFiring { .. }),
        "{refused}"
    );
    assert!(
        other.wait(std::slice::from_ref(&quick)).unwrap()[0].landed(),
        "an ended firing answers anywhere"
    );

    gate.open();
    let outcomes = net.wait(&[quick, slow]).unwrap();
    assert!(outcomes.iter().all(Waited::landed));
    assert_eq!(net.count(out.id()), 2);
}

/// With `wait`, `fire` and `step` return once what they launched has ended.
#[test]
fn fire_and_step_wait_when_asked() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2, 3]);
    let copy = plain(&mut b, "Copy", inbox, out);
    b.transition(
        "Fail",
        (TakeArc::new(inbox).named("in"),),
        (out.named("out"),),
        |_: Lent<u32>| -> Result<(u32,), std::io::Error> { Err(std::io::Error::other("no")) },
    );
    let mut net = b.build().unwrap();

    let fired = net.fire_with(copy, Launch::WAIT).unwrap().unwrap();
    assert!(fired.outcome().unwrap().landed());
    let two = Launch {
        threads: threads(2),
        wait: true,
    };
    let firings = net.step_with(two).unwrap();
    assert_eq!(firings.len(), 2, "Copy and Fail, one token each");
    let failed = firings
        .iter()
        .find_map(|firing| firing.outcome().unwrap().failure())
        .expect("Fail failed, which is its outcome and not the step's error");
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert!(net.in_flight().is_empty());
}

/// A dropped firing is still landed: the net keeps the firing in flight,
/// and nothing of a firing that has ended.
#[test]
fn a_dropped_firing_still_lands() {
    let gate = Gate::new();

    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let work = gated(&mut b, "Work", inbox, out, held);
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);

    let firing = net.fire(work).unwrap().unwrap();
    drop(firing);
    gate.open();
    returns.next();
    let ended = net.catch_up().unwrap();
    assert_eq!(ended.len(), 1);
    assert!(
        ended[0].outcome().unwrap().landed(),
        "landed, not cancelled"
    );
    assert_eq!(net.counts().landed, 1);
}

// ----- the net's own choice, and a maximal step ----------------------------

/// An unnamed `fire` takes turns as the stepping rules say: an inner net's
/// firing is run and landed within the call and comes back ended with the
/// way down to its net; the net's own returns at launch; nothing to fire is
/// `None`.
#[test]
fn an_unnamed_fire_takes_turns_and_runs_an_inner_firing_within_the_call() {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    let work = plain(&mut inner, "Work", todo, done);
    let inner = inner.build().unwrap();
    let cabin = inner.id();

    let gate = Gate::new();

    let held = gate.clone();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    b.seed(desk, [inner]);
    b.seed(inbox, [7]);
    let forward = gated(&mut b, "Forward", inbox, outbox, held);
    let mut net = b.build().unwrap();

    let first = net.fire(None).unwrap().expect("the inner net goes first");
    assert_eq!(
        (first.transition(), first.nested_ids()),
        (work, &[cabin][..])
    );
    assert!(
        first.outcome().unwrap().landed(),
        "run and landed within the call"
    );

    let second = net.fire(None).unwrap().expect("then Forward");
    assert_eq!((second.transition(), second.path()), (forward, &[][..]));
    assert!(
        second.outcome().is_none(),
        "the net's own returns at launch"
    );
    gate.open();
    net.wait(std::slice::from_ref(&second)).unwrap();
    assert_eq!(net.fire(None).unwrap(), None, "nothing left");
}

/// A `step` launches every firing that can start now in the net asked, and
/// nothing in the nets inside; nothing lands while it launches, and its
/// inline firings land in launch order after its last launch, so what one
/// puts out is not seen by the step.
#[test]
fn a_step_is_a_maximal_step_of_the_nets_own_transitions() {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    plain(&mut inner, "Work", todo, done);
    let inner = inner.build().unwrap();

    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let left = b.place::<u32>("Left");
    let right = b.place::<u32>("Right");
    let middle = b.place::<u32>("Middle");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner]);
    b.seed(left, [1]);
    b.seed(right, [2]);
    b.stepping(desk, Stepping::TakeTurns);
    let one = b
        .transition(
            "One",
            (TakeArc::new(left).named("in"),),
            (middle.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let two = b
        .transition(
            "Two",
            (TakeArc::new(right).named("in"),),
            (middle.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let after = b
        .transition(
            "After",
            (TakeArc::new(middle).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);

    let firings = net.step().unwrap();
    assert_eq!(
        firings.iter().map(Firing::transition).collect::<Vec<_>>(),
        [one, two]
    );
    assert!(
        firings
            .iter()
            .all(|firing| firing.outcome().unwrap().landed())
    );
    assert_eq!(
        launched_and_ended(&mut net),
        [
            ("launched", one),
            ("launched", two),
            ("landed", one),
            ("landed", two)
        ],
        "After was not firable when the step began, and nothing landed during it"
    );
    let (token, _) = net.tokens(desk.id()).next().unwrap();
    let inside = net.nested(desk.id(), token).unwrap()[0].1;
    assert_eq!(inside.count(todo.id()), 1, "nothing launched inside");

    let next = net.step().unwrap();
    assert_eq!(
        next.iter().map(Firing::transition).collect::<Vec<_>>(),
        [after],
        "one at a time, its auto-concurrency"
    );
}

/// An inline transition function runs within a `fire`'s launch and lands
/// before it returns.
#[test]
fn an_inline_fire_lands_before_it_returns() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let here = b
        .transition(
            "Here",
            (TakeArc::new(inbox).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(here).unwrap().unwrap();
    assert!(firing.outcome().unwrap().landed());
    assert_eq!(net.count(out.id()), 1);
}

// ----- the thread limit ----------------------------------------------------

/// The threads in use are the net's, whoever launched them: a transition
/// function a `fire` started fills a thread limit of one for the next
/// `fire`, which is refused waiting for a thread, for a `step`, which
/// launches only what needs no thread, and for an unnamed `fire`, to which
/// a transition that does not fit is firable, holds lower ones back, and
/// is not offered.
#[test]
fn the_thread_limit_counts_every_function_on_a_thread_whoever_launched_it() {
    let gate = Gate::new();

    let held = gate.clone();
    let mut b = NetBuilder::new();
    let a_in = b.place::<u32>("AIn");
    let b_in = b.place::<u32>("BIn");
    let c_in = b.place::<u32>("CIn");
    let out = b.place::<u32>("Out");
    b.seed(a_in, [1]);
    b.seed(b_in, [2]);
    b.seed(c_in, [3]);
    let a = gated(&mut b, "A", a_in, out, held);
    let bee = plain(&mut b, "B", b_in, out);
    b.transition(
        "C",
        (TakeArc::new(c_in).named("in"),),
        (out.named("out").passing_on("in"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .inline()
    .priority(-1.0);
    let mut net = b.build().unwrap();

    net.fire_with(a, limited(1)).unwrap();
    let refused = net.fire_with(bee, limited(1)).unwrap_err();
    let NetError::WaitingForThread(waiting) = refused else {
        panic!("{refused}");
    };
    assert_eq!(
        (waiting.transition, waiting.limit.get(), waiting.refused),
        (bee, 1, false)
    );
    assert_eq!(waiting.in_use.values().sum::<u64>(), 1, "A's function");
    assert_eq!(
        net.fire_with(None, limited(1)).unwrap(),
        None,
        "B does not fit and holds C, of lower priority, back"
    );
    assert!(net.step_with(limited(1)).unwrap().is_empty());
    assert!(net.threads_in_use().values().sum::<u64>() == 1 && net.is_waiting_for_thread(bee));
    assert_eq!(
        net.threads().get(),
        1,
        "the thread limit of the last call that launched"
    );

    let two = net
        .fire_with(bee, limited(2))
        .unwrap()
        .expect("a second thread");
    gate.open();
    net.wait(&[two]).unwrap();
}

/// A net counts the functions of the nets inside it: one launched in a net
/// inside fills the thread limit of a `fire` of the net around.
#[test]
fn the_thread_limit_counts_the_functions_of_the_nets_inside() {
    let gate = Gate::new();

    let held = gate.clone();
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    let work = gated(&mut inner, "Work", todo, done, held);
    let inner = inner.build().unwrap();

    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.stepping(desk, Stepping::Passive);
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    b.seed(desk, [inner]);
    b.seed(inbox, [1]);
    let forward = plain(&mut b, "Forward", inbox, outbox);
    let mut net = b.build().unwrap();
    let (token, _) = net.tokens(desk.id()).next().unwrap();

    let inside = net
        .nested_scope(desk.id(), token, |nets| nets[0].1.fire(work))
        .unwrap()
        .unwrap()
        .unwrap();
    let refused = net.fire_with(forward, limited(1)).unwrap_err();
    assert!(
        matches!(refused, NetError::WaitingForThread(_)),
        "{refused}"
    );

    gate.open();
    net.nested_scope(desk.id(), token, |nets| nets[0].1.wait(&[inside]))
        .unwrap()
        .unwrap();
    net.fire_with(
        forward,
        Launch {
            threads: threads(1),
            wait: true,
        },
    )
    .unwrap();
}

fn no_thread(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    Err(std::io::Error::other("no threads here"))
}

/// Where the system refuses a thread below the limit: with a transition
/// function of the net in flight on one it is the limit reached, and with
/// none it is `ThreadUnavailable`; a `step` that launched before the
/// refusal keeps what it launched and hands it back.
#[test]
fn a_thread_the_system_refuses_is_a_wait_or_an_error() {
    let gate = Gate::new();

    let held = gate.clone();
    let mut b = NetBuilder::new();
    let a_in = b.place::<u32>("AIn");
    let b_in = b.place::<u32>("BIn");
    let c_in = b.place::<u32>("CIn");
    let out = b.place::<u32>("Out");
    b.seed(a_in, [1]);
    b.seed(b_in, [2]);
    b.seed(c_in, [3]);
    let here = b
        .transition(
            "Here",
            (TakeArc::new(c_in).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let a = gated(&mut b, "A", a_in, out, held);
    let bee = plain(&mut b, "B", b_in, out);
    let mut net = b.build().unwrap();

    net.set_thread_starter(no_thread);
    let stepped = net.step_with(limited(4)).unwrap();
    assert_eq!(
        stepped.iter().map(Firing::transition).collect::<Vec<_>>(),
        [here],
        "Here launched, then A was refused a thread with nothing in flight on one"
    );
    let refused = net.fire_with(a, limited(4)).unwrap_err();
    assert!(
        matches!(refused, NetError::ThreadUnavailable(_)),
        "{refused}"
    );

    net.set_thread_starter(|work| {
        std::thread::spawn(work);
        Ok(())
    });
    net.fire_with(a, limited(4)).unwrap();
    net.set_thread_starter(no_thread);
    let refused = net.fire_with(bee, limited(4)).unwrap_err();
    assert!(
        matches!(&refused, NetError::WaitingForThread(waiting) if waiting.refused),
        "{refused}"
    );
    gate.open();
}

/// Where a choice was made and the launch was then refused a thread, the
/// round robin's cursor and the ring's turn are put back, so that the
/// refused choice is the next one offered.
#[test]
fn a_choice_refused_a_thread_is_the_next_one_offered() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2, 3]);
    let first = plain(&mut b, "First", inbox, out);
    plain(&mut b, "Second", inbox, out);
    b.tie_break(TieBreak::RoundRobin);
    let mut net = b.build().unwrap();

    net.set_thread_starter(no_thread);
    let refused = net.fire(None).unwrap_err();
    assert!(
        matches!(refused, NetError::ThreadUnavailable(_)),
        "{refused}"
    );
    net.set_thread_starter(|work| {
        std::thread::spawn(work);
        Ok(())
    });
    let next = net.fire_with(None, Launch::WAIT).unwrap().unwrap();
    assert_eq!(
        next.transition(),
        first,
        "the round robin's cursor was put back"
    );

    // The ring: this net's own turn, refused, comes before the net in a
    // take-turns place.
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    plain(&mut inner, "Work", todo, done);
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let wheel = b.place::<u32>("Wheel");
    b.seed(desk, [inner]);
    b.seed(wheel, [0]);
    b.stepping(desk, Stepping::TakeTurns);
    let spin = plain(&mut b, "Spin", wheel, wheel);
    let mut net = b.build().unwrap();

    net.set_thread_starter(no_thread);
    net.fire(None).unwrap_err();
    net.set_thread_starter(|work| {
        std::thread::spawn(work);
        Ok(())
    });
    let next = net.fire_with(None, Launch::WAIT).unwrap().unwrap();
    assert_eq!(
        (next.transition(), next.path()),
        (spin, &[][..]),
        "the ring's turn was put back"
    );
}

// ----- refusals -------------------------------------------------------------

/// A named fire is refused with the first reason that applies: an unknown
/// transition before a function still running; and a transition not
/// enabled says why. The real-time limit counts on a source moved by hand,
/// once the transition function has started, so that no machine is too busy
/// for it.
#[test]
fn a_refusal_gives_the_first_reason_and_says_why_it_is_not_enabled() {
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(60);
    let gate = Gate::new();
    let hand = ManualTime::new(std::time::SystemTime::UNIX_EPOCH);

    let held = gate.clone();
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    let empty = b.place::<u32>("Empty");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(inbox).named("in"),),
            (out.named("out").passing_on("in"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(LIMIT)
        .id();
    let starved = plain(&mut b, "Starved", empty, out);
    let mut net = b.build().unwrap();

    let reason = |net: &mut Net, transition| match net.fire(transition) {
        Err(NetError::NotEnabled { reason, .. }) => *reason,
        other => panic!("{other:?}"),
    };
    assert_eq!(reason(&mut net, starved), NotEnabledReason::NoBinding);
    let firing = net.fire(slow).unwrap().unwrap();
    assert_eq!(
        reason(&mut net, slow),
        NotEnabledReason::AutoConcurrencyReached {
            auto_concurrency: 1
        }
    );
    net.switch_off(starved).unwrap();
    assert_eq!(
        reason(&mut net, starved),
        NotEnabledReason::SwitchedOff { reserved: None }
    );

    // Its limit passes once its transition function has started: it fails,
    // and its function runs on, abandoned.
    gate.arrivals(1);
    hand.move_on(LIMIT);
    assert_eq!(
        net.wait(std::slice::from_ref(&firing)).unwrap()[0]
            .failure()
            .unwrap()
            .kind,
        FailureKind::TimedOut
    );
    let unknown = TransitionId::new(99);
    assert!(matches!(
        net.fire(unknown),
        Err(NetError::UnknownTransition { transition }) if transition == unknown
    ));
    assert!(matches!(
        net.fire(slow),
        Err(NetError::FunctionStillRunning(_))
    ));
    gate.open();
}

/// A press of a fire control is a fire: it returns at launch with the
/// firing, its transition function's failure is the firing's, and a
/// transition that cannot launch is refused with the reason.
#[test]
fn a_press_is_a_fire() {
    let gate = Gate::new();

    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let work = gated(&mut b, "Work", inbox, out, held);
    let jams = b.place::<u32>("Jams");
    b.seed(jams, [1]);
    let jam = b
        .transition(
            "Jam",
            (TakeArc::new(jams).named("in"),),
            (out.named("out"),),
            |_: Lent<u32>| -> Result<(u32,), std::io::Error> {
                Err(std::io::Error::other("jammed"))
            },
        )
        .id();
    b.control(Control::fire("work", "Work", work));
    b.control(Control::fire("jam", "Jam", jam));
    let mut net = b.build().unwrap();

    let Pressed::Fired(firing) = net.press("work", Value::None).unwrap() else {
        panic!("a fire control fires");
    };
    assert!(firing.outcome().is_none(), "the press returned at launch");
    let refused = net.press("work", Value::None).unwrap_err();
    assert!(
        matches!(
            &refused,
            PressError::Fire(NetError::NotEnabled {
                reason,
                ..
            }) if matches!(**reason, NotEnabledReason::AutoConcurrencyReached { .. })
        ),
        "{refused}"
    );
    gate.open();
    net.wait(&[firing]).unwrap();

    let Pressed::Fired(jammed) = net.press("jam", Value::None).unwrap() else {
        panic!("a fire control fires");
    };
    let outcome = net.wait(&[jammed]).unwrap().remove(0);
    assert_eq!(
        outcome.failure().unwrap().kind,
        FailureKind::TransitionFunction,
        "not the press's error"
    );
}

// ----- the hold --------------------------------------------------------------

/// An outer net with `Ship`, which takes the desk's token, and `Paint`; the
/// desk's net with `Work`, gated, and `Rest`.
struct Yard {
    net: Net,
    desk: PlaceRef<Net>,
    token: petritype::TokenId,
    ship: TransitionId,
    paint: TransitionId,
    work: TransitionId,
    rest: TransitionId,
}

fn yard(held: Gate) -> Yard {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    let spare = inner.place::<u32>("Spare");
    inner.seed(todo, [1]);
    inner.seed(spare, [2, 3]);
    let work = gated(&mut inner, "Work", todo, done, held);
    let rest = inner
        .transition(
            "Rest",
            (TakeArc::new(spare).named("in"),),
            (done.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let inner = inner.build().unwrap();

    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.stepping(desk, Stepping::Passive);
    let shipped = b.place_nested::<Net>("Shipped");
    b.stepping(shipped, Stepping::Passive);
    let pots = b.place::<u32>("Pots");
    let painted = b.place::<u32>("Painted");
    b.seed(desk, [inner]);
    b.seed(pots, [1, 2, 3]);
    let ship = b
        .transition(
            "Ship",
            (TakeArc::new(desk).named("desk"),),
            (shipped.named("shipped").passing_on("desk"),),
            |net: Lent<Net>| (net.pass_on(),),
        )
        .id();
    let paint = b
        .transition(
            "Paint",
            (TakeArc::new(pots).named("in"),),
            (painted.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let net = b.build().unwrap();
    let token = net.tokens(desk.id()).next().unwrap().0;
    Yard {
        net,
        desk,
        token,
        ship,
        paint,
        work,
        rest,
    }
}

/// A firable transition that waits for the token that carries a net with a
/// firing in flight holds that net still from a choice of the net around:
/// a fire or a step asked of it is refused `NetHeld`, and so is a run; a
/// named fire around does not end the hold; the next choice at which the
/// transition is no longer firable does.
#[test]
fn a_net_held_still_launches_nothing_until_the_net_around_lets_it_go() {
    let gate = Gate::new();

    let held = gate.clone();
    let Yard {
        mut net,
        desk,
        token,
        ship,
        paint,
        work,
        rest,
    } = yard(held);
    let inside =
        |net: &mut Net, f: &mut dyn FnMut(&mut Net) -> Result<Option<Firing>, NetError>| {
            net.nested_scope(desk.id(), token, |nets| f(nets[0].1))
                .unwrap()
        };

    let working = inside(&mut net, &mut |inner| inner.fire(work))
        .unwrap()
        .unwrap();
    assert!(
        matches!(net.fire(ship), Err(NetError::CarrierBusy { .. })),
        "Ship waits for Work to land"
    );
    inside(&mut net, &mut |inner| inner.fire(rest)).expect("not held yet");

    net.step().unwrap();
    let refused = inside(&mut net, &mut |inner| inner.fire(rest)).unwrap_err();
    assert!(
        matches!(&refused, NetError::NetHeld(held) if held.transition == ship && held.net == net.id()),
        "{refused}"
    );
    assert!(matches!(
        inside(&mut net, &mut |inner| inner.step().map(|_| None)),
        Err(NetError::NetHeld(_))
    ));
    let run = net
        .nested_scope(desk.id(), token, |nets| {
            drivers::run(nets[0].1, Mode::Sequential, Limits::default())
        })
        .unwrap();
    assert!(matches!(run, Err(DriverError::NetHeld { .. })));

    net.fire(paint).unwrap();
    assert!(
        matches!(
            inside(&mut net, &mut |inner| inner.fire(rest)),
            Err(NetError::NetHeld(_))
        ),
        "a named fire around does not end the hold"
    );

    net.switch_off(ship).unwrap();
    net.fire(None).unwrap();
    inside(&mut net, &mut |inner| inner.fire(rest)).expect("Ship is no longer firable");
    gate.open();
    net.nested_scope(desk.id(), token, |nets| nets[0].1.wait(&[working]))
        .unwrap()
        .unwrap();
}

/// Who reads the bay's token while `Eat` waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reader {
    /// `Look`, launched, its transition function held at its gate.
    Launched,
    /// `Look`, reserved, waiting for its launch.
    Reserved,
}

/// A hold begun for a firing in flight goes on, after that firing has
/// landed, while the waiting transition still waits for a token that a
/// launched firing reads: `Eat` takes the dock's carrier, whose `Work` is in
/// flight, and the bay's token, which `Look` reads. Once `Work` has landed,
/// the next step ends the hold where `Look` is only reserved, and keeps it
/// where `Look` is launched, until `Eat` is no longer firable. A binding of
/// one token cannot show it: a token read has its nets frozen by the read.
#[test]
fn a_hold_goes_on_while_its_transition_waits_for_a_token_a_launched_firing_reads() {
    for reader in [Reader::Launched, Reader::Reserved] {
        let case = format!("{reader:?}");
        let (gate, looked) = (Gate::new(), Gate::new());
        // The dock's carrier: `Work`, held at the gate, and `Rest`, inline.
        let mut inner = NetBuilder::new();
        let todo = inner.place::<u32>("Todo");
        let done = inner.place::<u32>("Done");
        let spare = inner.place::<u32>("Spare");
        inner.seed(todo, [1]);
        inner.seed(spare, [2, 3]);
        let work = gated(&mut inner, "Work", todo, done, gate.clone());
        let rest = inner
            .transition(
                "Rest",
                (TakeArc::new(spare).named("in"),),
                (done.named("out").passing_on("in"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .inline()
            .id();
        let inner = inner.build().unwrap();
        let mut b = NetBuilder::new();
        let dock = b.place_nested::<Net>("Dock");
        let bay = b.place::<u32>("Bay");
        let gone = b.place_nested::<Net>("Gone");
        b.stepping(dock, Stepping::Passive);
        b.stepping(gone, Stepping::Passive);
        b.seed(dock, [inner]);
        b.seed(bay, [1]);
        let eat = b
            .transition(
                "Eat",
                (TakeArc::new(dock).named("m"), TakeArc::new(bay).named("n")),
                (gone.named("m").passing_on("m"),),
                |m: Lent<Net>, _: Lent<u32>| (m.pass_on(),),
            )
            .inline()
            .id();
        let held = looked.clone();
        let mut look = b.transition(
            "Look",
            (petritype::ReadArc::new(bay).named("n"),),
            (),
            move |_: &u32| held.pass(),
        );
        if reader == Reader::Reserved {
            look.waits_for_launch();
        }
        let look = look.id();
        let mut net = b.build().unwrap();
        let token = net.tokens(dock.id()).next().unwrap().0;
        let inside =
            |net: &mut Net, f: &mut dyn FnMut(&mut Net) -> Result<Option<Firing>, NetError>| {
                net.nested_scope(dock.id(), token, |nets| f(nets[0].1))
                    .unwrap()
            };

        let working = inside(&mut net, &mut |inner| inner.fire(work))
            .unwrap()
            .unwrap();
        let looking = net.fire_with(look, limited(2)).unwrap().expect("named");
        assert_eq!(looking.is_reserved(), reader == Reader::Reserved, "{case}");
        net.step_with(limited(2)).unwrap();
        let refused = inside(&mut net, &mut |inner| inner.fire(rest));
        assert!(
            matches!(&refused, Err(NetError::NetHeld(held)) if held.transition == eat),
            "{case}: held while Work is in flight"
        );
        let refused = refused.unwrap_err();
        assert!(
            matches!(
                &refused,
                NetError::NetHeld(held) if matches!(
                    held.path[..],
                    [petritype::PathStep::Token { place, token: held_token, .. }]
                        if place == dock.id() && held_token == token
                )
            ),
            "{case}: the way to the net held, by its token: {refused:?}"
        );
        assert_eq!(
            refused.to_string(),
            format!(
                "the net is held still, since transition \"Eat\" of net \"{:?}\" is firable and \
                 waits; it launches nothing until that transition has its turn in its net, is no \
                 longer firable or waits only for firings reserved or \
                 between tries",
                net.id()
            ),
            "{case}: the transition and its net by name"
        );

        gate.open();
        net.nested_scope(dock.id(), token, |nets| nets[0].1.wait(&[working]))
            .unwrap()
            .unwrap();
        net.step_with(limited(2)).unwrap();
        let rested = inside(&mut net, &mut |inner| inner.fire(rest));
        match reader {
            Reader::Launched => assert!(
                matches!(&rested, Err(NetError::NetHeld(held)) if held.transition == eat),
                "{case}: Eat still waits for the bay's token, which Look reads: {rested:?}"
            ),
            Reader::Reserved => assert!(
                rested.is_ok(),
                "{case}: Eat waits only for a firing reserved: {rested:?}"
            ),
        }

        net.switch_off(eat).unwrap();
        net.step_with(limited(2)).unwrap();
        inside(&mut net, &mut |inner| inner.fire(rest))
            .unwrap_or_else(|refused| panic!("{case}: Eat is no longer firable: {refused}"));
        looked.open();
        if reader == Reader::Launched {
            assert!(net.wait(&[looking]).unwrap()[0].landed(), "{case}");
        }
    }
}

// ----- runs -------------------------------------------------------------------

/// A run takes over what is in flight on its net when it starts and lands
/// it, counted as landed and not as launched; a fire made in `each_round`
/// is launched there, counted as reserved and launched, and lands with the
/// run's next round, its landing counted.
#[test]
fn a_run_lands_what_was_in_flight_and_what_its_rounds_fire() {
    let gate = Gate::new();

    let held = gate.clone();
    let mut b = NetBuilder::new();
    let a_in = b.place::<u32>("AIn");
    let b_in = b.place::<u32>("BIn");
    let out = b.place::<u32>("Out");
    b.seed(a_in, [1]);
    b.seed(b_in, [2]);
    let a = gated(&mut b, "A", a_in, out, held);
    let bee = plain(&mut b, "B", b_in, out);
    let mut net = b.build().unwrap();
    net.switch_off(bee).unwrap();

    let before = net.fire(a).unwrap().unwrap();
    let signal = RunSignal::new();
    let mut fired: Option<Firing> = None;
    let two = Mode::ConcurrentWith {
        threads: threads(2).expect("two"),
    };
    let summary = drivers::run_indefinitely(&mut net, two, None, &signal, |net| {
        if fired.is_none() {
            net.switch_on(bee).unwrap();
            fired = net.fire_with(bee, limited(2)).unwrap();
            gate.open();
            signal.stop();
        }
    })
    .unwrap();
    assert!(before.outcome().unwrap().landed(), "taken over and landed");
    assert!(
        fired.unwrap().outcome().unwrap().landed(),
        "landed by the run"
    );
    assert_eq!(
        (summary.counts.reserved, summary.counts.launched),
        (1, 1),
        "the run launched nothing of its own; each_round's fire counts"
    );
    assert_eq!(
        (summary.counts.landed, summary.counts.failed),
        (2, 0),
        "the firing in flight as it started, and the one each_round fired"
    );
    assert!(net.in_flight().is_empty());
}
