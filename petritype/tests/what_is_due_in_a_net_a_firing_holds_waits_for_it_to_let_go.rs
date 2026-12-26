//! What is due in a net a firing holds, reserved or in flight, taken or read
//! with its token or held at one of its ports, once a clock that stands
//! still has come to it. A try and a timed transition there launch at no
//! call while the net is held, and the clock is not advanced past them
//! (`rules/firing.md` 27, `rules/nets-inside-nets.md` 5 and 20,
//! `rules/time.md` 15); once the firing has let the net go they do. A
//! deadline between tries waits so too where the net's token is taken or
//! read, or kept by an abandoned function, and fails its firing at the first
//! call that lands once the net is let go (`rules/nets-inside-nets.md` 20);
//! in a net held at a port it fails it at the next call (`rules/firing.md`
//! 2). A recheck is made as the net is read. No test sleeps: a function on a
//! thread waits at a gate.

use std::time::Duration;

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{FailureKind, Firing, Lent, Net, NetBuilder, TakeArc, Timing};

use crate::support;
use support::gate::Gate;
use support::held::{
    BY_ITS_TOKEN, HOLDS, HOW, Holds, How, MINUTE, What, Yard, begin, count, nine, till,
};

/// Each call that lands, made on the yard.
const CALLS: [fn(&mut Net); 4] = [
    |net| drop(net.catch_up().unwrap()),
    |net| drop(net.catch_up_deep().unwrap()),
    |net| drop(net.fire(None).unwrap()),
    |net| drop(net.step().unwrap()),
];

fn failed_by_its_deadline(firing: &Firing) -> bool {
    firing
        .outcome()
        .and_then(|outcome| outcome.failure())
        .is_some_and(|failure| failure.kind == FailureKind::DeadlinePassed)
}

#[test]
fn what_would_launch_in_a_net_a_firing_holds_waits_until_it_lets_go() {
    for holds in HOLDS {
        for what in [What::Try, What::Timed] {
            for how in HOW {
                let case = format!("{holds:?}, {what:?}, {how:?}");
                let mut yard = Yard::new(holds, what);
                yard.held(how);
                for call in CALLS {
                    call(&mut yard.net);
                    assert_eq!(count(yard.till(), "Paid"), 0, "{case}");
                    assert!(!yard.may_go_on(), "{case}");
                    assert_eq!(yard.net.next_due(), Some(nine() + MINUTE), "{case}");
                }
                yard.let_go(how);
                yard.net.catch_up().unwrap();
                if what == What::Timed {
                    fire_charge(&mut yard, how);
                }
                assert_eq!(count(yard.till(), "Paid"), 1, "{case}");
                assert!(yard.may_go_on(), "{case}");
            }
        }
    }
}

/// `Charge` fired by name in the till, let go.
fn fire_charge(yard: &mut Yard, how: How) {
    let fire = |till: &mut Net| {
        let charge = till.transition_named("Charge").unwrap();
        till.fire(charge).unwrap().expect("named");
    };
    if yard.holds.takes() && how == How::InFlight {
        let moved = yard.net.place_named("Moved").unwrap();
        let token = yard.net.tokens(moved).next().unwrap().0;
        yard.net
            .nested_scope(moved, token, |nets| fire(&mut *nets[0].1))
            .unwrap();
    } else {
        yard.at_till(fire);
    }
}

#[test]
fn a_deadline_between_tries_fails_its_firing_in_a_net_held_at_a_port() {
    for how in HOW {
        let mut yard = Yard::new(Holds::AtItsPort, What::Deadline);
        yard.held(how);
        assert!(!yard.may_go_on(), "{how:?}");
        yard.net.catch_up().unwrap();
        assert!(failed_by_its_deadline(yard.firing.as_ref().unwrap()));
        assert_eq!(count(yard.till(), "Orders"), 1, "{how:?}");
        assert!(yard.may_go_on(), "{how:?}");
        yard.let_go(how);
    }
}

/// The clock waits at the deadline, as at a try, whether or not the
/// transition of the firing between tries is switched on.
#[test]
fn a_deadline_between_tries_fails_its_firing_once_the_firing_that_has_the_token_lets_go() {
    for holds in BY_ITS_TOKEN {
        for switched_on in [true, false] {
            for how in HOW {
                let case = format!("{holds:?}, switched on {switched_on}, {how:?}");
                let mut yard = Yard::new(holds, What::Deadline);
                let firing = yard.firing.clone().unwrap();
                if !switched_on {
                    yard.at_till(|till| {
                        let charge = till.transition_named("Charge").unwrap();
                        till.switch_off(charge).unwrap();
                    });
                }
                yard.held(how);
                for call in CALLS {
                    call(&mut yard.net);
                    assert!(firing.is_between_tries(), "{case}");
                    assert!(!yard.may_go_on(), "{case}");
                    assert_eq!(yard.net.next_due(), Some(nine() + MINUTE), "{case}");
                }
                yard.let_go(how);
                if how == How::Reserved {
                    // The cancel had looked before it let the net go.
                    assert!(firing.is_between_tries(), "{case}");
                    yard.net.catch_up().unwrap();
                }
                assert!(failed_by_its_deadline(&firing), "{case}");
                let till = yard.till();
                assert_eq!(
                    (count(till, "Orders"), count(till, "Paid")),
                    (1, 0),
                    "{case}"
                );
                assert!(yard.may_go_on(), "{case}");
            }
        }
    }
}

/// `Move` runs out of time: its firing has ended, and its function, which
/// may read the till yet, keeps it until it returns.
#[test]
fn a_deadline_waits_for_the_abandoned_function_that_was_handed_the_token() {
    let second = Duration::from_secs(1);
    for holds in BY_ITS_TOKEN {
        let mut yard = Yard::with_limit(holds, What::Deadline, second);
        let firing = yard.firing.clone().unwrap();
        yard.held(How::InFlight);
        yard.abandon(second);
        for call in [CALLS[0], CALLS[1]] {
            call(&mut yard.net);
            assert!(firing.is_between_tries(), "{holds:?}");
            assert!(!yard.may_go_on(), "{holds:?}");
        }
        yard.returned();
        yard.net.catch_up().unwrap();
        assert!(failed_by_its_deadline(&firing), "{holds:?}");
        assert!(yard.may_go_on(), "{holds:?}");
    }
}

/// Once the net is let go the next run fails the firing first, which ends
/// it.
#[test]
fn a_run_given_an_instant_ends_at_a_deadline_in_a_net_a_reservation_holds() {
    let limits = Limits {
        until: Some(nine() + 5 * MINUTE),
        ..Limits::default()
    };
    for holds in BY_ITS_TOKEN {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            let case = format!("{holds:?}, {mode:?}");
            let mut yard = Yard::new(holds, What::Deadline);
            let firing = yard.firing.clone().unwrap();
            yard.hold(How::Reserved);
            let summary = drivers::run(&mut yard.net, mode, limits).unwrap();
            assert!(firing.is_between_tries(), "{case}");
            assert_eq!(yard.net.now(), nine() + MINUTE, "{case}");
            assert!(!summary.quiesced, "{case}");
            yard.let_go(How::Reserved);
            let failed = drivers::run(&mut yard.net, mode, limits);
            assert!(
                matches!(failed, Err(DriverError::FiringFailed { .. })),
                "{case}: {failed:?}"
            );
            assert!(failed_by_its_deadline(&firing), "{case}");
        }
    }
}

/// `Move`, inline, between tries, holds the till: its last try, due with the
/// deadline, lands in the call, which had found the deadline passed as it
/// looked.
#[test]
fn a_deadline_in_a_net_let_go_as_a_call_launches_the_tries_due_fails_in_that_call() {
    for call in CALLS {
        let calls = std::sync::atomic::AtomicU32::new(0);
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(petritype::Clock::simulated(nine()));
        let bay = b.place_nested::<Net>("Bay");
        let moved = b.place_nested::<Net>("Moved");
        for place in [bay, moved] {
            b.stepping(place, petritype::Stepping::Passive);
        }
        b.seed(bay, [till(What::Deadline)]);
        let mover = b
            .transition(
                "Move",
                (TakeArc::new(bay).named("till"),),
                (moved.named("moved").passing_on("till"),),
                move |till: Lent<Net>| {
                    if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                        Err(std::io::Error::other("not yet"))
                    } else {
                        Ok((till.pass_on(),))
                    }
                },
            )
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(MINUTE))
            .id();
        let mut net = b.build().unwrap();
        let token = net.tokens(bay.id()).next().unwrap().0;
        let firing = net
            .nested_scope(bay.id(), token, |nets| begin(nets[0].1, What::Deadline))
            .unwrap()
            .unwrap();
        let moving = net.fire(mover).unwrap().expect("named");
        assert!(moving.is_between_tries());
        net.advance().unwrap();
        call(&mut net);
        assert!(moving.outcome().is_some_and(|outcome| outcome.landed()));
        assert!(failed_by_its_deadline(&firing));
    }
}

#[test]
fn a_recheck_in_a_net_a_firing_holds_is_made_as_the_net_is_read() {
    for holds in HOLDS {
        for how in HOW {
            let case = format!("{holds:?}, {how:?}");
            let mut yard = Yard::new(holds, What::Recheck);
            yard.held(how);
            assert!(!yard.may_go_on(), "{case}");
            let charge = yard.till().transition_named("Charge").unwrap();
            yard.till().transition_status(charge);
            assert!(yard.may_go_on(), "{case}");
            yard.let_go(how);
        }
    }
}

/// A net with a firing in flight is taken and read by none
/// (`rules/nets-inside-nets.md` 21), so only a port holds one: its deadline
/// fails the firing at the next call, its function abandoned.
#[test]
fn the_deadline_of_a_firing_in_flight_in_a_net_held_at_a_port_fails_it() {
    for how in HOW {
        let gate = Gate::new();
        let held = gate.clone();
        let mut inner = NetBuilder::new();
        inner.exposed();
        let door = inner.place::<u32>("Door");
        inner.port(door);
        inner.seed(door, [1]);
        let orders = inner.place::<u32>("Orders");
        inner.seed(orders, [7]);
        let charge = inner
            .transition(
                "Charge",
                (TakeArc::new(orders).named("order"),),
                (),
                move |_: Lent<u32>| held.pass(),
            )
            .net_time_deadline(Timing::after(MINUTE))
            .id();
        let looks = gate.clone();
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(petritype::Clock::simulated(nine()));
        let desk = b.subnet_place("Desk", inner.build().unwrap());
        let window = b.port_of::<u32>(desk, "Door");
        let look = b
            .transition(
                "Look",
                (petritype::ReadArc::new(window).named("door"),),
                (),
                move |_: &u32| looks.pass(),
            )
            .waits_for_launch()
            .id();
        let mut net = b.build().unwrap();
        let firing = net
            .subnet_scope(desk.id(), |desk| desk.fire(charge).unwrap().unwrap())
            .unwrap();
        net.fire(look).unwrap().expect("named");
        if how == How::InFlight {
            net.launch(look, petritype::control::Value::None).unwrap();
        }
        gate.arrivals(if how == How::InFlight { 2 } else { 1 });
        net.advance().unwrap();
        net.catch_up().unwrap();
        assert!(failed_by_its_deadline(&firing), "{how:?}");
        gate.open();
    }
}
