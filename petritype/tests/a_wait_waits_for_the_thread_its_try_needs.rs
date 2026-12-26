//! A wait for a firing whose try is due and waits for a thread goes on
//! waiting until a share is given back (`firing.md` 27), on either clock:
//! it watches every call on a thread in its tree, lands what holds the
//! thread as it comes back, and wakes at the holder's real-time limit, so
//! that it never waits for good. Where nothing it reaches could give a
//! thread back, a net a scope lends whose thread is held around it, or the
//! try's transition is switched off, it answers with the firing between
//! tries.
//!
//! A function a test needs held waits at a [`Gate`], which an observer
//! opens at an event the wait itself tells, so that the function returns
//! only once the wait has looked. Nothing sleeps or polls.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, Event, Firing, Launch, Lent, ManualTime, Net, NetBuilder, NetError, Outcome, PassOn,
    PlaceRef, TakeArc, TransitionId, Waited,
};

use crate::support;
use support::gate::{Gate, Returns, patiently};

/// A launch judged against a thread limit of `threads`, returning at
/// launch.
fn limited(threads: usize) -> Launch {
    Launch {
        threads: NonZeroUsize::new(threads),
        wait: false,
    }
}

/// Whether `firing` has landed.
fn landed(firing: &Firing) -> bool {
    firing.outcome().is_some_and(Outcome::landed)
}

/// 2027-01-15T08:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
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

/// A transition `name` of two tries, taking a `u32` from `from` into `to`,
/// whose first call declines: inline where `inline`, else on a thread.
fn twice(
    b: &mut NetBuilder,
    name: &str,
    (from, to): (PlaceRef<u32>, PlaceRef<u32>),
    inline: bool,
) -> TransitionId {
    let calls = AtomicBool::new(false);
    let mut twice = b.transition(
        name,
        (TakeArc::new(from).named("order"),),
        (to.named("done").passing_on("order"),),
        move |order: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
            if calls.swap(true, Ordering::SeqCst) {
                Ok((order.pass_on(),))
            } else {
                Err(Declined)
            }
        },
    );
    twice.tries(2);
    if inline {
        twice.inline();
    }
    twice.id()
}

/// A net whose `Work`, held at `gate`, takes its one token from `Todo`, of
/// the real-time limit `limit` where given, switched off when its firing
/// fails where `switched_off`.
fn desk_net(gate: &Gate, limit: Option<Duration>, switched_off: bool) -> (Net, TransitionId) {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    let held = gate.clone();
    let mut work = inner.transition(
        "Work",
        (TakeArc::new(todo).named("from"),),
        (done.named("to").passing_on("from"),),
        move |n: Lent<u32>| {
            held.pass();
            (n.pass_on(),)
        },
    );
    if let Some(limit) = limit {
        work.real_time_limit(limit);
    }
    work.switched_off_when_failed(switched_off);
    let work = work.id();
    (inner.build().unwrap(), work)
}

/// `act` on the net in the place `Desk` of `net`, lent by a scope.
fn inside<R>(net: &mut Net, act: impl FnOnce(&mut Net) -> R) -> R {
    let desk = net.place_named("Desk").expect("a desk");
    let (token, _) = net.tokens(desk).next().expect("a net at the desk");
    net.nested_scope(desk, token, |nets| act(&mut *nets[0].1))
        .expect("the desk's net")
}

/// What the net told since it was last asked of a try's launch, a landing
/// or a failure, in order, at any depth: `"landed Work"`, `"try Again"`. The
/// nets inside these tests each have one transition, `Work`.
fn said(net: &mut Net) -> Vec<String> {
    let names: Vec<String> = net.transitions().map(|(_, t)| t.name.to_owned()).collect();
    fn words(event: &Event, names: &[String], inner: bool) -> Option<String> {
        let name = |transition: &TransitionId| {
            if inner {
                String::from("Work")
            } else {
                names[transition.index() as usize].clone()
            }
        };
        match event {
            Event::TryLaunched { transition, .. } => Some(format!("try {}", name(transition))),
            Event::Landed { transition, .. } => Some(format!("landed {}", name(transition))),
            Event::Failed { transition, .. } => Some(format!("failed {}", name(transition))),
            Event::Nested { event, .. } => words(event, names, true),
            _ => None,
        }
    }
    net.drain_events()
        .filter_map(|event| words(&event, &names, false))
        .collect()
}

/// The clocks the tests run on: the net's, and the real time it reads.
#[derive(Debug, Clone, Copy)]
enum Clocked {
    /// A simulated clock that stands still, moved by `advance`.
    Still,
    /// A clock that moves with a source of real time moved by hand.
    Moving,
}

/// The net around: `Again` and `Small`, each of two tries whose first call
/// declines, `Again` on a thread and `Small` inline, from one token each;
/// and in its place `Desk` a net whose `Work` is held at `gate`. Real time
/// is `hand`.
fn retrying(clocked: Clocked, hand: &ManualTime, gate: &Gate) -> (Net, [TransitionId; 3]) {
    let (inner, work) = desk_net(gate, None, false);
    let mut b = NetBuilder::new();
    b.clock(match clocked {
        Clocked::Still => Clock::simulated(nine()).source(hand.clone()),
        Clocked::Moving => Clock::real().source(hand.clone()),
    });
    let desk = b.place_nested::<Net>("Desk");
    let retry = b.place::<u32>("Retry");
    let small_in = b.place::<u32>("SmallIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner]);
    b.seed(retry, [1]);
    b.seed(small_in, [2]);
    let again = twice(&mut b, "Again", (retry, out), false);
    let small = twice(&mut b, "Small", (small_in, out), true);
    let mut net = b.build().unwrap();
    net.record_events(true);
    (net, [again, small, work])
}

/// A wait whose due try waits for a thread held by a call in a net inside
/// waits until that call gives it back, on either clock, and then lands it,
/// launches the try and waits for it. With one thread, `Again`'s second try
/// is due, and `Work`, held in the net at `Desk`, holds the thread. The
/// wait's first look launches `Small`'s try, due too, which is inline and
/// takes no thread; an observer lets `Work` go at that launch, after the
/// look has passed the net inside. Bounded only to catch a wait that never
/// ends.
#[test]
fn a_wait_whose_due_try_waits_for_a_thread_held_inside_waits_until_it_is_given_back() {
    for clocked in [Clocked::Still, Clocked::Moving] {
        let hand = ManualTime::new(nine());
        let gate = Gate::new();
        let (mut net, [again, small, work]) = retrying(clocked, &hand, &gate);
        let returns = Returns::of(&mut net);
        let again = net.fire_with(again, limited(1)).unwrap().expect("named");
        returns.next();
        net.catch_up().unwrap();
        let small = net.fire_with(small, limited(1)).unwrap().expect("named");
        assert!(again.is_between_tries() && small.is_between_tries());
        let working = inside(&mut net, |inner| {
            inner.fire_with(work, limited(1)).unwrap().expect("named")
        });
        match clocked {
            Clocked::Still => {
                net.advance().unwrap();
            }
            Clocked::Moving => hand.move_on(Duration::from_secs(1)),
        }
        net.drain_events().for_each(drop);
        let small_id = small.transition();
        let opens = gate.clone();
        let _observing = net.observe(move |event, _, _| {
            if matches!(event, Event::TryLaunched { transition, .. } if *transition == small_id) {
                opens.open();
            }
        });

        let waited = again.clone();
        let answer = patiently("the wait for Again", &mut net, move |net| {
            net.wait(std::slice::from_ref(&waited))
        });
        assert!(
            matches!(
                answer.as_deref(),
                Ok([Waited::Ended(Outcome::Landed { .. })])
            ),
            "{clocked:?}: {answer:?}"
        );
        assert!(landed(&working) && landed(&again), "{clocked:?}");
        assert_eq!(
            said(&mut net),
            [
                "try Small",
                "landed Small",
                "landed Work",
                "try Again",
                "landed Again"
            ],
            "{clocked:?}"
        );
    }
}

/// A wait for a thread a function holds ends at that function's real-time
/// limit, as rule 19 says: with one thread, `Work`, held in the net at
/// `Desk`, runs out of its limit of 5 seconds, and `Again`'s try is due. The
/// wait finds it out of time and abandoned: where `Work` is not switched
/// off when it fails, the wait is refused naming it; where it is, the wait
/// waits for its return, which an observer lets come at `Work`'s failure,
/// however soon, and then tells the return, launches the try and lands it.
#[test]
fn a_wait_for_a_thread_ends_at_the_limit_of_the_function_that_holds_it() {
    const LIMIT: Duration = Duration::from_secs(5);
    for switched_off in [false, true] {
        let hand = ManualTime::new(nine());
        let gate = Gate::new();
        let (inner, work) = desk_net(&gate, Some(LIMIT), switched_off);
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()).source(hand.clone()));
        let desk = b.place_nested::<Net>("Desk");
        let retry = b.place::<u32>("Retry");
        let out = b.place::<u32>("Out");
        b.seed(desk, [inner]);
        b.seed(retry, [1]);
        let again = twice(&mut b, "Again", (retry, out), false);
        let mut net = b.build().unwrap();
        let again = net.fire_with(again, limited(1)).unwrap().expect("named");
        net.wait(std::slice::from_ref(&again)).unwrap();
        inside(&mut net, |inner| {
            inner.fire_with(work, limited(1)).unwrap().expect("named")
        });
        gate.arrivals(1);
        net.advance().unwrap();
        hand.move_on(LIMIT + Duration::from_secs(1));
        let opens = gate.clone();
        let _observing = net.observe(move |event, way, _| {
            if switched_off && !way.is_empty() && matches!(event, Event::Failed { .. }) {
                opens.open();
            }
        });

        let waited = again.clone();
        let answer = patiently("the wait for Again", &mut net, move |net| {
            net.wait(std::slice::from_ref(&waited))
        });
        if switched_off {
            assert!(
                matches!(
                    answer.as_deref(),
                    Ok([Waited::Ended(Outcome::Landed { .. })])
                ),
                "{answer:?}"
            );
            assert!(landed(&again));
        } else {
            match answer {
                Err(NetError::FunctionStillRunning(refused)) => {
                    assert_eq!(refused.name, "Work");
                }
                other => panic!("refused for Work, not {other:?}"),
            }
            assert!(again.is_between_tries());
            gate.open();
        }
    }
}

/// A wait whose due try waits for its transition to be switched on answers
/// at once, the firing between tries, though a thread is held as well.
#[test]
fn a_wait_whose_due_try_waits_for_its_transition_to_be_switched_on_answers_at_once() {
    let hand = ManualTime::new(nine());
    let gate = Gate::new();
    let (mut net, [again, _, work]) = retrying(Clocked::Still, &hand, &gate);
    let again = net.fire_with(again, limited(1)).unwrap().expect("named");
    net.wait(std::slice::from_ref(&again)).unwrap();
    assert!(again.is_between_tries());
    inside(&mut net, |inner| {
        inner.fire_with(work, limited(1)).unwrap().expect("named")
    });
    net.advance().unwrap();
    net.switch_off(again.transition()).unwrap();
    let answer = net.wait(std::slice::from_ref(&again)).unwrap();
    assert!(
        matches!(&answer[..], [Waited::BetweenTries(_)]),
        "{answer:?}"
    );
    gate.open();
}

/// A wait on a net a scope lends reaches no net around it, and the count of
/// calls around it stands while the scope lasts: where the thread its due
/// try needs is held only around it, no call it could make gives one back,
/// and it answers at once with the firing between tries, on either clock.
/// With one thread, `Charge`'s second try is due in the net at `Desk`, and
/// `Work`, held in the net around, holds the thread. Bounded only to catch
/// a wait that never ends.
#[test]
fn a_wait_on_a_lent_net_whose_try_waits_for_a_thread_held_around_answers_at_once() {
    for clocked in [Clocked::Still, Clocked::Moving] {
        let hand = ManualTime::new(nine());
        let gate = Gate::new();
        let mut inner = NetBuilder::new();
        let orders = inner.place::<u32>("Orders");
        let paid = inner.place::<u32>("Paid");
        inner.seed(orders, [1]);
        let charge = twice(&mut inner, "Charge", (orders, paid), false);
        let mut b = NetBuilder::new();
        b.clock(match clocked {
            Clocked::Still => Clock::simulated(nine()).source(hand.clone()),
            Clocked::Moving => Clock::real().source(hand.clone()),
        });
        let desk = b.place_nested::<Net>("Desk");
        let work_in = b.place::<u32>("WorkIn");
        let out = b.place::<u32>("Out");
        b.seed(desk, [inner.build().unwrap()]);
        b.seed(work_in, [1]);
        let held = gate.clone();
        let work = b
            .transition(
                "Work",
                (TakeArc::new(work_in).named("from"),),
                (out.named("to").passing_on("from"),),
                move |n: Lent<u32>| {
                    held.pass();
                    (n.pass_on(),)
                },
            )
            .id();
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let charging = inside(&mut net, |inner| {
            inner.fire_with(charge, limited(1)).unwrap().expect("named")
        });
        returns.next();
        inside(&mut net, Net::catch_up).unwrap();
        assert!(charging.is_between_tries(), "{clocked:?}");
        let working = net.fire_with(work, limited(1)).unwrap().expect("named");
        match clocked {
            Clocked::Still => {
                net.advance().unwrap();
            }
            Clocked::Moving => hand.move_on(Duration::from_secs(1)),
        }

        let waited = charging.clone();
        let answer = patiently("the wait for Charge", &mut net, move |net| {
            inside(net, |inner| inner.wait(std::slice::from_ref(&waited)))
        });
        assert!(
            matches!(answer.as_deref(), Ok([Waited::BetweenTries(_)])),
            "{clocked:?}: {answer:?}"
        );
        gate.open();
        net.wait(&[working]).unwrap();
        inside(&mut net, |inner| {
            inner.wait(std::slice::from_ref(&charging)).unwrap();
        });
        assert!(landed(&charging), "{clocked:?}");
    }
}

/// A wait on a net held still answers at once with the firing between
/// tries: nothing launches there, a try due included, until the hold ends,
/// which no call on that net can end. In the net at `Desk`, `Charge`'s
/// second try is due and a thread is free for it, but `Work` is in flight
/// there, held at a gate, and `Take`, in the net around, waits for the
/// desk's token while it is, holding the net at `Desk` still. Bounded only
/// to catch a wait that never ends.
#[test]
fn a_wait_on_a_net_held_still_whose_try_is_due_answers_at_once() {
    let hand = ManualTime::new(nine());
    let gate = Gate::new();
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let orders = inner.place::<u32>("Orders");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    inner.seed(orders, [2]);
    let held = gate.clone();
    let work = inner
        .transition(
            "Work",
            (TakeArc::new(todo).named("from"),),
            (done.named("to").passing_on("from"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .id();
    let charge = twice(&mut inner, "Charge", (orders, done), false);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).source(hand.clone()));
    let desk = b.place_nested::<Net>("Desk");
    let taken = b.place_nested::<Net>("Taken");
    b.seed(desk, [inner.build().unwrap()]);
    b.stepping(desk, petritype::Stepping::Passive);
    b.stepping(taken, petritype::Stepping::Passive);
    b.transition(
        "Take",
        (TakeArc::new(desk).named("desk"),),
        (taken.named("taken").passing_on("desk"),),
        |desk: Lent<Net>| (desk.pass_on(),),
    );
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let charging = inside(&mut net, |inner| {
        inner.fire_with(charge, limited(2)).unwrap().expect("named")
    });
    returns.next();
    inside(&mut net, Net::catch_up).unwrap();
    assert!(charging.is_between_tries(), "its first call declined");
    let working = inside(&mut net, |inner| {
        inner.fire_with(work, limited(2)).unwrap().expect("named")
    });
    assert_eq!(net.step_with(limited(2)).unwrap(), [], "Take waits");
    net.advance().unwrap();

    let waited = charging.clone();
    let answer = patiently("the wait for Charge", &mut net, move |net| {
        inside(net, |inner| inner.wait(std::slice::from_ref(&waited)))
    });
    assert!(
        matches!(answer.as_deref(), Ok([Waited::BetweenTries(_)])),
        "{answer:?}"
    );
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&working));
}
