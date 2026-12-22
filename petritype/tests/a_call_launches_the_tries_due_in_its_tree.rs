//! A call that lands launches the tries due in every net of its tree before
//! anything new is chosen (`firing.md` 27): across the tree the earliest due
//! first, since the tree shares one clock, then the net a walk down the
//! tree comes to first, a net before the nets inside it, then the lower
//! firing id. So does a run's round, in either way of running.
//!
//! The clock moves with a source of real time moved by hand, so that every
//! instant is exact and tries come due at different instants; a second call
//! that must stay in flight waits at a [`Gate`]. Nothing sleeps or polls.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Mode, RunSignal};
use petritype::{
    Clock, Event, Firing, Launch, Lent, ManualTime, Net, NetBuilder, NetError, PassOn, PlaceRef,
    TakeArc, Timing, TransitionId,
};

mod support;
use support::gate::{Deadline, Gate, Returns, patiently};

/// A launch judged against a thread limit of `threads`, returning at
/// launch.
fn limited(threads: usize) -> Launch {
    Launch {
        threads: NonZeroUsize::new(threads),
        wait: false,
    }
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

/// A transition `name` of two tries, on a thread, taking a `u32` from
/// `from` into `to`, whose first call declines and whose second passes
/// `gate` first.
fn twice(
    b: &mut NetBuilder,
    name: &str,
    (from, to): (PlaceRef<u32>, PlaceRef<u32>),
    gate: &Gate,
) -> TransitionId {
    let calls = AtomicBool::new(false);
    let gate = gate.clone();
    b.transition(
        name,
        (TakeArc::new(from).named("order"),),
        (to.named("done").passing_on("order"),),
        move |order: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
            if calls.swap(true, Ordering::SeqCst) {
                gate.pass();
                Ok((order.pass_on(),))
            } else {
                Err(Declined)
            }
        },
    )
    .tries(2)
    .id()
}

/// `act` on the net in the place `Desk` of `net`, lent by a scope.
fn inside<R>(net: &mut Net, act: impl FnOnce(&mut Net) -> R) -> R {
    let desk = net.place_named("Desk").expect("a desk");
    let (token, _) = net.tokens(desk).next().expect("a net at the desk");
    net.nested_scope(desk, token, |nets| act(&mut *nets[0].1))
        .expect("the desk's net")
}

/// The net around: `Again`, of two tries, and `Other`, which runs at once;
/// and in its place `Desk` a net whose `Charge` is of two tries. Each runs
/// on a thread with one token; each second call waits at the gate handed
/// back. Real time is `hand`, which the clock moves with.
struct Tills {
    net: Net,
    hand: ManualTime,
    again: TransitionId,
    other: TransitionId,
    charge: TransitionId,
    gate: Gate,
    returns: Returns,
}

fn tills() -> Tills {
    let gate = Gate::new();
    let hand = ManualTime::new(nine());
    let mut inner = NetBuilder::new();
    let orders = inner.place::<u32>("Orders");
    let paid = inner.place::<u32>("Paid");
    inner.seed(orders, [1]);
    let charge = twice(&mut inner, "Charge", (orders, paid), &gate);
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let desk = b.place_nested::<Net>("Desk");
    let retry = b.place::<u32>("Retry");
    let other_in = b.place::<u32>("OtherIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner.build().unwrap()]);
    b.seed(retry, [2]);
    b.seed(other_in, [3]);
    let again = twice(&mut b, "Again", (retry, out), &gate);
    let other = b
        .transition(
            "Other",
            (TakeArc::new(other_in).named("from"),),
            (out.named("to").passing_on("from"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    Tills {
        net,
        hand,
        again,
        other,
        charge,
        gate,
        returns,
    }
}

impl Tills {
    /// `Charge`, launched in the net at `Desk` with one thread, its first
    /// call declined and landed: between tries, its next try due a second
    /// on.
    fn charge_declined(&mut self) -> Firing {
        let charge = self.charge;
        let charging = inside(&mut self.net, |inner| {
            inner.fire_with(charge, limited(1)).unwrap().expect("named")
        });
        self.returns.next();
        inside(&mut self.net, Net::catch_up).unwrap();
        assert!(charging.is_between_tries());
        charging
    }

    /// `Again`, launched with one thread, its first call declined and
    /// landed: between tries, its next try due a second on.
    fn again_declined(&mut self) -> Firing {
        let again = self
            .net
            .fire_with(self.again, limited(1))
            .unwrap()
            .expect("named");
        self.returns.next();
        self.net.catch_up().unwrap();
        assert!(again.is_between_tries());
        again
    }
}

#[derive(Debug, Clone, Copy)]
enum Call {
    Named,
    Unnamed,
    Step,
    CatchUp,
    Wait,
}

/// A call on the net around launches a try due in a net inside before it
/// chooses anything new. With one thread, `Charge`'s second try is due in
/// the net at `Desk`: each call launches it there, so that a fire of
/// `Other` is refused for want of the thread it took, and an unnamed fire
/// and a step launch nothing new.
#[test]
fn a_call_launches_a_try_due_in_a_net_inside_before_anything_new() {
    for call in [
        Call::Named,
        Call::Unnamed,
        Call::Step,
        Call::CatchUp,
        Call::Wait,
    ] {
        let mut tills = tills();
        let charging = tills.charge_declined();
        tills.hand.move_on(Duration::from_secs(1));
        let other = tills.other;
        let net = &mut tills.net;
        match call {
            Call::Named => assert!(
                matches!(
                    net.fire_with(other, limited(1)),
                    Err(NetError::WaitingForThread(_))
                ),
                "the try took the one thread"
            ),
            Call::Unnamed => assert_eq!(net.fire_with(None, limited(1)).unwrap(), None),
            Call::Step => assert_eq!(net.step_with(limited(1)).unwrap(), []),
            Call::CatchUp => assert_eq!(net.catch_up().unwrap(), []),
            Call::Wait => assert!(net.wait(&[]).unwrap().is_empty()),
        }
        assert!(
            !charging.is_between_tries(),
            "{call:?}: the try inside launched"
        );
        tills.gate.open();
    }
}

/// Which of the two firings between tries the first call launched the try
/// of: `(Again's, Charge's)`.
fn launched(again: &Firing, charging: &Firing) -> (bool, bool) {
    (!again.is_between_tries(), !charging.is_between_tries())
}

/// The tries due across a tree launch the earliest due first, whatever net
/// they are in. With one thread, `Charge`'s second try, in the net at
/// `Desk`, came due half a second before `Again`'s, in the net around: a
/// catch-up of the net around launches `Charge`'s, and `Again`'s waits for
/// the thread. Due at one instant, the try of the net around goes first.
#[test]
fn the_tries_due_across_a_tree_launch_the_earliest_due_first() {
    for (earlier, call) in [
        (true, "catch_up"),
        (true, "catch_up_deep"),
        (false, "catch_up"),
        (false, "catch_up_deep"),
    ] {
        let mut tills = tills();
        let charging = tills.charge_declined();
        if earlier {
            tills.hand.move_on(Duration::from_millis(500));
        }
        let again = tills.again_declined();
        tills.hand.move_on(Duration::from_secs(1));
        match call {
            "catch_up" => {
                tills.net.catch_up().unwrap();
            }
            _ => {
                tills.net.catch_up_deep().unwrap();
            }
        }
        assert_eq!(
            launched(&again, &charging),
            if earlier {
                (false, true)
            } else {
                (true, false)
            },
            "Charge due earlier: {earlier}; {call}"
        );
        tills.gate.open();
    }
}

/// A run's round launches the tries due across its tree in the same order,
/// in either way of running: with one thread, `Charge`'s try, due earlier
/// in the net at `Desk`, launches in the first round, and `Again`'s waits.
#[test]
fn a_run_launches_the_tries_due_across_its_tree_the_earliest_due_first() {
    for mode in [
        Mode::Sequential,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::MIN,
        },
    ] {
        let mut tills = tills();
        let charging = tills.charge_declined();
        tills.hand.move_on(Duration::from_millis(500));
        let again = tills.again_declined();
        tills.hand.move_on(Duration::from_secs(1));
        let signal = RunSignal::new();
        let _deadline = Deadline::on(&signal);
        let stop = signal.clone();
        let gate = tills.gate.clone();
        let mut seen = Vec::new();
        drivers::run_indefinitely(&mut tills.net, mode, None, &signal, |_| {
            seen.push(launched(&again, &charging));
            if seen.len() == 2 {
                gate.open();
                stop.stop();
            }
        })
        .unwrap();
        assert_eq!(
            seen.get(1),
            Some(&(false, true)),
            "{mode:?}: the first round launched Charge's try: {seen:?}"
        );
    }
}

/// A wait launches a try due inside too, and so waits for it where it waits
/// for that firing. An unnamed fire that waits, on a clock that stands
/// still, falls to `Charge` in the net at `Desk`, whose first call declines
/// within the call, its next try due at once: the fire's wait launches that
/// try, its second call held at a gate an observer opens at the try's
/// launch, waits for it, and answers with the firing landed. Bounded only
/// to catch a wait that never ends.
#[test]
fn a_fire_that_waits_waits_for_a_try_due_inside_that_it_launches() {
    let gate = Gate::new();
    let mut inner = NetBuilder::new();
    let orders = inner.place::<u32>("Orders");
    let paid = inner.place::<u32>("Paid");
    inner.seed(orders, [1]);
    let calls = AtomicBool::new(false);
    let held = gate.clone();
    let charge = inner
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("done").passing_on("order"),),
            move |order: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
                if calls.swap(true, Ordering::SeqCst) {
                    held.pass();
                    Ok((order.pass_on(),))
                } else {
                    Err(Declined)
                }
            },
        )
        .tries(2)
        .wait_between_tries(Timing::after(Duration::ZERO))
        .id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner.build().unwrap()]);
    let mut net = b.build().unwrap();
    let opens = gate.clone();
    let _observing = net.observe(move |event, way, _| {
        if !way.is_empty() && matches!(event, Event::TryLaunched { .. }) {
            opens.open();
        }
    });
    let fired = patiently("the fire that waits", &mut net, |net| {
        net.fire_with(
            None,
            Launch {
                threads: NonZeroUsize::new(1),
                wait: true,
            },
        )
    });
    let fired = fired.unwrap().expect("Charge fired");
    assert_eq!(fired.transition(), charge);
    assert!(
        fired.outcome().is_some_and(petritype::Outcome::landed),
        "its second call landed: {fired:?}"
    );
}

/// An inline try that fails with its next try due at once is tried again
/// within the same call, wherever in the tree it is, until a try lands or
/// none is due. In the net at `Desk`, `Charge`, inline, of three tries and
/// no wait between them, declines its first two calls: the fire inside
/// makes the first, and one catch-up of the net around the other two.
#[test]
fn a_call_tries_an_inline_firing_again_while_its_next_try_is_due_at_once() {
    let mut inner = NetBuilder::new();
    let orders = inner.place::<u32>("Orders");
    let paid = inner.place::<u32>("Paid");
    inner.seed(orders, [1]);
    let calls = std::sync::atomic::AtomicU32::new(0);
    let charge = inner
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("done").passing_on("order"),),
            move |order: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
                if calls.fetch_add(1, Ordering::SeqCst) < 2 {
                    Err(Declined)
                } else {
                    Ok((order.pass_on(),))
                }
            },
        )
        .inline()
        .tries(3)
        .wait_between_tries(Timing::after(Duration::ZERO))
        .id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner.build().unwrap()]);
    let mut net = b.build().unwrap();
    let charging = inside(&mut net, |inner| {
        inner.fire(charge).unwrap().expect("named")
    });
    assert!(charging.is_between_tries(), "its first call declined");
    net.catch_up().unwrap();
    assert!(
        charging.outcome().is_some_and(petritype::Outcome::landed),
        "its third call landed: {charging:?}"
    );
}
