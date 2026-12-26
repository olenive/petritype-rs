//! A firing between tries whose deadline passed while another firing, or its
//! abandoned function, held its net with a token fails once the net is let
//! go (`rules/nets-inside-nets.md` 20). Its error and its `Failed` say when
//! the deadline passed and that it failed late, since that firing held its
//! net, the last to let go where several did. One nothing held says nothing
//! of it. No test sleeps: clocks stand still, and a function on a thread
//! waits at a gate.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::{
    Clock, DeadlinePassed, Event, Firing, FiringId, Lent, Net, NetBuilder, ReadArc, Reservation,
    Stepping, TakeArc,
};

use crate::support;
use support::held::{BY_ITS_TOKEN, HOW, Holds, How, MINUTE, What, Yard, begin, nine, till};

const PASSED: &str = "firing 1 of transition \"Charge\" had not landed by its net-time deadline, \
                      2026-12-12T09:01:00.000Z: it was between tries, and its next try never runs";

type Told = Arc<Mutex<Vec<String>>>;

/// The error of each `Failed` of `Charge` told from now on to an observer of
/// `net`.
fn heard(net: &mut Net) -> Told {
    fn failed(event: &Event) -> Option<&str> {
        match event {
            Event::Nested { event, .. } => failed(event),
            Event::Failed { error, .. } => Some(error),
            _ => None,
        }
    }
    let told = Told::default();
    let tell = Arc::clone(&told);
    net.observe(move |event: &Event, _, _: &Net| {
        if let Some(error) = failed(event).filter(|error| error.contains("\"Charge\"")) {
            tell.lock().unwrap().push(error.to_owned());
        }
    });
    told
}

/// `firing` has failed at the next call that lands, its error and event in
/// `words`.
fn ends_with(net: &mut Net, firing: &Firing, told: &Told, words: &str) {
    net.catch_up().unwrap();
    let failed = firing.outcome().unwrap().failure().unwrap().clone();
    let passed = failed.error.downcast_ref::<DeadlinePassed>().unwrap();
    assert_eq!(passed.to_string(), words);
    assert_eq!(passed.deadline_at, nine() + MINUTE);
    let event = format!("{words}; its try had failed: declined");
    assert_eq!(*told.lock().unwrap(), [event]);
}

#[test]
fn a_deadline_told_late_names_the_firing_that_held_the_net() {
    for holds in BY_ITS_TOKEN {
        for how in HOW {
            let mut yard = Yard::new(holds, What::Deadline);
            let firing = yard.firing.clone().unwrap();
            let told = heard(&mut yard.net);
            yard.held(how);
            yard.let_go(how);
            let words = format!(
                "{PASSED}; it failed late, since firing 1 of transition \"Move\" of net \
                 \"{:?}\" held its net",
                yard.net.id()
            );
            ends_with(&mut yard.net, &firing, &told, &words);
        }
    }
}

/// The deadline passes once `Move`'s firing has run out of time, its
/// function keeping the token.
#[test]
fn a_deadline_told_late_names_the_abandoned_function_that_held_the_net() {
    let second = Duration::from_secs(1);
    for holds in BY_ITS_TOKEN {
        let mut yard = Yard::with_limit(holds, What::Deadline, second);
        let firing = yard.firing.clone().unwrap();
        let told = heard(&mut yard.net);
        yard.hold(How::InFlight);
        yard.abandon(second);
        yard.net.advance().unwrap();
        yard.returned();
        let words = format!(
            "{PASSED}; it failed late, since the function of firing 1 of transition \"Move\" of \
             net \"{:?}\", abandoned when its firing ran out of time, held its net",
            yard.net.id()
        );
        ends_with(&mut yard.net, &firing, &told, &words);
    }
}

/// The firing let the net go before the deadline passed, or holds it at a
/// port, where a deadline fails its firing at the next call.
#[test]
fn a_deadline_that_nothing_held_up_names_no_firing() {
    for holds in [Holds::Takes, Holds::AtItsPort] {
        let mut yard = Yard::new(holds, What::Deadline);
        let firing = yard.firing.clone().unwrap();
        let told = heard(&mut yard.net);
        yard.hold(How::Reserved);
        if holds == Holds::Takes {
            yard.let_go(How::Reserved);
        }
        yard.net.advance().unwrap();
        ends_with(&mut yard.net, &firing, &told, PASSED);
    }
}

/// Two firings of `Look` read the token of the net `make` builds around the
/// till, which is as deep as `deep` says; the second lets go first.
#[test]
fn of_two_firings_that_held_the_net_the_last_to_let_it_go_is_named() {
    for deep in [false, true] {
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(nine()));
        let bay = b.place_nested::<Net>("Bay");
        b.stepping(bay, Stepping::Passive);
        let carried = if deep {
            let mut middle = NetBuilder::new();
            middle.exposed();
            middle.subnet_place("Till", till(What::Deadline));
            middle.build().unwrap()
        } else {
            till(What::Deadline)
        };
        b.seed(bay, [carried]);
        let go = b.place::<u32>("Go");
        b.seed(go, [1, 2]);
        let look = b
            .transition(
                "Look",
                (
                    ReadArc::new(bay).named("till"),
                    TakeArc::new(go).named("go"),
                ),
                (),
                |_: &Net, _: Lent<u32>| {},
            )
            .waits_for_launch()
            .auto_concurrency(2)
            .id();
        let mut net = b.build().unwrap();
        let token = net.tokens(bay.id()).next().unwrap().0;
        let firing = net
            .nested_scope(bay.id(), token, |nets| {
                let net = &mut *nets[0].1;
                match net.place_named("Till") {
                    Some(till) => net
                        .subnet_scope(till, |till| begin(till, What::Deadline))
                        .unwrap(),
                    None => begin(net, What::Deadline),
                }
            })
            .unwrap()
            .unwrap();
        let told = heard(&mut net);
        for _ in 0..2 {
            net.fire(look).unwrap();
        }
        net.advance().unwrap();
        for number in [2, 1] {
            net.cancel(Reservation::Firing(FiringId::new(number)))
                .unwrap();
        }
        let words = format!(
            "{PASSED}; it failed late, since firing 1 of transition \"Look\" of net \"{:?}\" \
             held its net",
            net.id()
        );
        ends_with(&mut net, &firing, &told, &words);
    }
}
