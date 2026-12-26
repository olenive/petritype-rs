//! A firing whose cancel was asked ends as cancelled, never by its deadline
//! (`rules/firing.md` 23). So that deadline is due nowhere, as its next try
//! is: not in `next_due`, in what holds back `advance`, in what a net waits
//! for, nor as an instant a program that drives the net wakes at
//! (`rules/time.md` 17, 24). `deadline_at` still tells it. No test sleeps or
//! polls: the clocks stand still, and a function waits at a gate.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, Event, FailureKind, Firing, Lent, Net, NetBuilder, NetError, ReadArc, Stepping, TakeArc,
    Timing, Waiting,
};

use crate::support;
use support::gate::{Gate, Returns};
use support::held::{MINUTE, nine};

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

fn fire(net: &mut Net, name: &str) -> Firing {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).unwrap().expect("named")
}

/// The net the one token of `Vans` carries.
fn van(net: &Net) -> &Net {
    let vans = net.place_named("Vans").unwrap();
    let (token, _) = net.tokens(vans).next().unwrap();
    net.nested(vans, token).unwrap()[0].1
}

/// `Charge`, between tries in the van's net, its deadline a minute on and
/// its next try nine; beside it, where given, `Ring`, due `rings` on; and
/// `Move`, in flight, which reads the van, its function at the gate.
struct City {
    net: Net,
    charge: Firing,
    gate: Gate,
    returns: Returns,
}

fn city(switched_off: bool, rings: Option<Duration>) -> City {
    let mut depot = exposed();
    let orders = depot.place::<u32>("Orders");
    depot.seed(orders, [7]);
    let take = (TakeArc::new(orders).named("order"),);
    depot
        .transition("Charge", take, (), |_: Lent<u32>| {
            Err::<(), _>(std::io::Error::other("declined"))
        })
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(9 * MINUTE))
        .net_time_deadline(Timing::after(MINUTE));
    if let Some(rings) = rings {
        let bells = depot.place::<u32>("Bells");
        depot.seed(bells, [1]);
        let take = (TakeArc::new(bells).named("bell"),);
        depot
            .transition("Ring", take, (), |_: Lent<u32>| {})
            .inline()
            .timing(Timing::after(rings));
    }
    let mut b = exposed();
    b.clock(Clock::simulated(nine()));
    let vans = b.place_nested::<Net>("Vans");
    b.stepping(vans, Stepping::Passive);
    b.seed(vans, [depot.build().unwrap()]);
    let gate = Gate::new();
    let held = gate.clone();
    let read = (ReadArc::new(vans).named("van"),);
    b.transition("Move", read, (), move |_: &Net| held.pass());
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let (token, _) = net.tokens(vans.id()).next().unwrap();
    let charge = net
        .nested_scope(vans.id(), token, |nets| {
            let depot = &mut *nets[0].1;
            let charge = fire(depot, "Charge");
            if switched_off {
                depot
                    .switch_off(depot.transition_named("Charge").unwrap())
                    .unwrap();
            }
            charge
        })
        .unwrap();
    fire(&mut net, "Move");
    gate.arrivals(1);
    let mover = net.transition_named("Move").unwrap();
    net.switch_off(mover).unwrap();
    City {
        net,
        charge,
        gate,
        returns,
    }
}

#[test]
fn one_between_tries_holds_no_clock_back_and_is_waited_for_by_none() {
    for switched_off in [false, true] {
        let City {
            mut net,
            charge,
            gate,
            returns,
        } = city(switched_off, None);
        let due = |net: &Net| -> [Option<SystemTime>; 4] {
            [
                net.next_due(),
                van(net).next_due(),
                net.next_try_wake(),
                van(net).next_try_wake(),
            ]
        };
        let deadline = nine() + MINUTE;
        assert_eq!(due(&net), [Some(deadline); 4]);
        assert!(matches!(van(&net).waiting(), Some(Waiting::Clock(clock)) if clock.at == deadline));
        assert!(matches!(
            net.advance_by(2 * MINUTE),
            Err(NetError::DueFirst(_))
        ));

        net.cancel_in_flight();
        // Before the deadline, and once it has passed.
        for _look in 0..2 {
            let case = format!("switched off {switched_off}, at {:?}", net.now());
            assert!(charge.is_between_tries() && charge.cancel_asked(), "{case}");
            assert_eq!(charge.deadline_at(), Some(deadline), "{case}: still told");
            assert_eq!(due(&net), [None; 4], "{case}");
            for asked in [&net, van(&net)] {
                let found = net.waiting_inside(asked);
                assert!(
                    !matches!(found, Some((Waiting::Clock(_), _))),
                    "{case}: {found:?}"
                );
            }
            assert!(!van(&net).a_firing_between_tries_would_fail(), "{case}");
            net.advance_by(2 * MINUTE)
                .expect("nothing due holds it back");
        }
        gate.open();
        returns.next();
        net.catch_up_deep().unwrap();
        let failure = charge.outcome().and_then(|outcome| outcome.failure());
        assert_eq!(
            failure.expect("ended").kind,
            FailureKind::Cancelled,
            "not by its deadline, which has passed"
        );
    }
}

/// What else is due in its net is named, at the instant of that deadline and
/// after it.
#[test]
fn what_else_is_due_beside_it_is_what_the_net_waits_for() {
    for rings in [MINUTE, 2 * MINUTE] {
        let City { mut net, gate, .. } = city(false, Some(rings));
        let named = |net: &Net| match van(net).waiting() {
            Some(Waiting::Clock(clock)) => (clock.name, clock.at),
            other => panic!("{rings:?}: {other:?}"),
        };
        assert_eq!(named(&net), ("Charge".into(), nine() + MINUTE));
        net.cancel_in_flight();
        assert_eq!(named(&net), ("Ring".into(), nine() + rings));
        gate.open();
    }
}

/// `Park`, in flight, its deadline a minute on, read by an observer as the
/// cancel that asked both ends `Hold`, reserved before it.
#[test]
fn one_in_flight_is_due_nowhere_as_the_cancel_ends_another() {
    let mut b = exposed();
    b.clock(Clock::simulated(nine()));
    let cars = b.place::<u32>("Cars");
    b.seed(cars, [1, 2]);
    let take = (TakeArc::new(cars).named("car"),);
    b.transition("Hold", take, (), |_: Lent<u32>| {})
        .waits_for_launch();
    let gate = Gate::new();
    let held = gate.clone();
    let take = (TakeArc::new(cars).named("car"),);
    b.transition("Park", take, (), move |_: Lent<u32>| held.pass())
        .net_time_deadline(Timing::after(MINUTE));
    let mut net = b.build().unwrap();
    fire(&mut net, "Hold");
    let park = fire(&mut net, "Park");
    gate.arrivals(1);
    assert_eq!(net.next_due(), Some(nine() + MINUTE));
    let seen: Arc<Mutex<Vec<_>>> = Arc::default();
    let told = Arc::clone(&seen);
    let watched = park.clone();
    net.observe(move |event, _, net| {
        if matches!(event, Event::Failed { .. }) {
            told.lock().unwrap().push((
                watched.cancel_asked(),
                watched.deadline_at(),
                net.next_due(),
            ));
        }
    });
    net.cancel_in_flight();
    assert_eq!(
        seen.lock().unwrap()[0],
        (true, Some(nine() + MINUTE), None),
        "Hold ended, Park still to end"
    );
    gate.open();
}
