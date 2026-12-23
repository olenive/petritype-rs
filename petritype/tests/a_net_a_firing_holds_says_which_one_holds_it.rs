//! A net that a firing around it holds, with a token it is carried by or at
//! one of its ports, launches nothing (`rules/nets-inside-nets.md` 5, 20).
//! Asked itself, where something is enabled in it, it waits for that firing:
//! the last kind of answer, `Waiting::Held` with no token, which names the
//! firing (`rules/time.md` 20). A Rust net sees no net around it, so the
//! answer is given to a reader that asks from around, as the runner does
//! (`Net::waiting_inside`). A scope is refused on a net so held, so no run
//! begins there. No test sleeps: the clocks stand still, and a function waits
//! at a gate.

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, FiringId, HeldWaiting, HolderState, Lent, Net, NetBuilder, NetError, PlaceId, ReadArc,
    Stepping, TakeArc, Timing, Waiting,
};

mod support;
use support::gate::Gate;
use support::held::{BY_ITS_TOKEN, HOLDS, HOW, Holds, How, MINUTE, What, Yard, nine};

/// The answer that says the net asked is itself held, and the holder's net.
fn itself(around: &Net, asked: &Net) -> Option<(HeldWaiting, Option<petritype::NetId>)> {
    match around.waiting_inside(asked) {
        Some((Waiting::Held(held), whose)) if held.token.is_none() => Some((held, whose)),
        Some(other) => panic!("another answer: {other:?}"),
        None => None,
    }
}

#[test]
fn it_names_the_firing_until_that_lets_go() {
    for holds in HOLDS {
        for how in HOW {
            let case = format!("{holds:?}, {how:?}");
            // `Charge` is enabled, and asked again a minute on.
            let mut yard = Yard::new(holds, What::Recheck);
            assert_eq!(itself(&yard.net, yard.till()), None, "{case}: a run fires");
            let moving = yard.hold(how);
            let (held, whose) = itself(&yard.net, yard.till()).expect("Move holds it");
            assert_eq!(whose, Some(yard.net.id()), "{case}");
            assert_eq!(held.path, [], "{case}");
            let holder = held.holder;
            assert_eq!(
                (holder.firing, holder.transition, holder.name.as_str()),
                (moving.id(), yard.mover, "Move"),
                "{case}"
            );
            assert_eq!((holder.path, holder.cancel_asked), (None, false), "{case}");
            let state = match (holds, how) {
                (Holds::Reads | Holds::ReadsThroughPort, _) => HolderState::Reads,
                (_, How::Reserved) => HolderState::Reserved,
                (_, How::InFlight) => HolderState::InFlight,
            };
            assert_eq!(holder.state, state, "{case}");
            let until = match how {
                How::Reserved => "until it lands or is cancelled",
                How::InFlight => "until it lands",
            };
            assert_eq!(
                held.words,
                format!(
                    "the net has something enabled and is held by firing 1 of transition \"Move\" \
                     of net \"{:?}\", {until}",
                    yard.net.id()
                ),
                "{case}"
            );
            assert_eq!(yard.till().waiting(), None, "{case}: it sees none around");
            yard.let_go(how);
            assert_eq!(itself(&yard.net, yard.till()), None, "{case}: let go");
        }
    }
}

#[test]
fn it_names_the_abandoned_function_that_keeps_its_token() {
    for holds in BY_ITS_TOKEN {
        let mut yard = Yard::with_limit(holds, What::Recheck, MINUTE);
        yard.hold(How::InFlight);
        yard.abandon(MINUTE);
        let (held, _) = itself(&yard.net, yard.till()).expect("Move's function keeps it");
        assert_eq!(held.holder.firing, FiringId::new(1), "{holds:?}");
        assert_eq!(held.holder.state, HolderState::Keeps, "{holds:?}");
        assert_eq!(
            held.words,
            format!(
                "the net has something enabled and is held by the function of firing 1 of \
                 transition \"Move\" of net \"{:?}\", abandoned when its firing ran out of time, \
                 until it returns",
                yard.net.id()
            ),
            "{holds:?}"
        );
        yard.gate.open();
    }
}

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

/// `name`, inline, which takes the one token of its own place.
fn taking<'b>(b: &'b mut NetBuilder, name: &str) -> petritype::TransitionBuilder<'b> {
    let from = b.place::<u32>(format!("In {name}"));
    b.seed(from, [1]);
    let take = (TakeArc::new(from).named("x"),);
    let mut taking = b.transition(name, take, (), |_: Lent<u32>| {});
    taking.inline();
    taking
}

/// A city, on a clock that stands at nine, whose `Move` reads the van, which
/// carries `depot`: its function at the gate.
fn city(depot: NetBuilder) -> (Net, PlaceId, Gate) {
    let mut b = exposed();
    b.clock(Clock::simulated(nine()));
    let vans = b.place_nested::<Net>("Vans");
    b.stepping(vans, Stepping::Passive);
    b.seed(vans, [depot.build().unwrap()]);
    let gate = Gate::new();
    let held = gate.clone();
    let read = (ReadArc::new(vans).named("van"),);
    b.transition("Move", read, (), move |_: &Net| held.pass());
    (b.build().unwrap(), vans.id(), gate)
}

fn depot(net: &Net, vans: PlaceId) -> &Net {
    let token = net.tokens(vans).next().unwrap().0;
    net.nested(vans, token).unwrap()[0].1
}

fn fire(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).unwrap().expect("named");
}

/// A net inside the one whose token is read is held too, and no scope reaches
/// it for a run to begin in.
#[test]
fn a_net_inside_a_net_so_held_says_so_too_and_no_run_begins_there() {
    let mut yard = exposed();
    taking(&mut yard, "Work");
    let mut van = exposed();
    let seat = van.subnet_place("Yard", yard.build().unwrap()).id();
    let (mut net, vans, gate) = city(van);
    fire(&mut net, "Move");
    let yard = depot(&net, vans).subnet(seat).unwrap();
    let (held, whose) = itself(&net, yard).expect("held");
    assert_eq!((held.holder.name.as_str(), whose), ("Move", Some(net.id())));
    let token = net.tokens(vans).next().unwrap().0;
    let refused = net.nested_scope(vans, token, |nets| {
        drivers::run(&mut *nets[0].1, Mode::Sequential, Limits::default())
    });
    assert!(matches!(refused, Err(NetError::BeingRead { .. })));
    gate.open();
}

/// The order of `rules/time.md` 20: a firing reserved, and what is due later
/// on the clock, go before it.
#[test]
fn what_the_kinds_before_it_say_goes_first_and_nothing_is_said_where_nothing_is_enabled() {
    let asked = |make: &dyn Fn(&mut NetBuilder), reserves: bool| {
        let mut van = exposed();
        make(&mut van);
        let (mut net, vans, gate) = city(van);
        if reserves {
            let token = net.tokens(vans).next().unwrap().0;
            net.nested_scope(vans, token, |nets| fire(&mut *nets[0].1, "Ring"))
                .unwrap();
        }
        fire(&mut net, "Move");
        let found = net
            .waiting_inside(depot(&net, vans))
            .map(|(found, _)| found);
        gate.open();
        found
    };
    assert_eq!(asked(&|_| {}, false), None);
    let work = |b: &mut NetBuilder| {
        taking(b, "Work");
    };
    assert!(matches!(asked(&work, false), Some(Waiting::Held(_))));
    let reserved = |b: &mut NetBuilder| {
        work(b);
        taking(b, "Ring").waits_for_launch();
    };
    assert!(matches!(asked(&reserved, true), Some(Waiting::Launch(_))));
    let timed = |b: &mut NetBuilder| {
        work(b);
        taking(b, "Ring").timing(Timing::after(MINUTE));
    };
    let Some(Waiting::Clock(clock)) = asked(&timed, false) else {
        panic!("Ring is due in a minute");
    };
    assert_eq!((clock.at, clock.holder), (nine() + MINUTE, None));
}

/// `Tow`, whose cancel was asked, reads the token of a car with something
/// enabled in the van's net, which `Move`'s abandoned function keeps. Where
/// the van's net has something enabled of its own, `Work`, it names who holds
/// it, and else who holds the car.
#[test]
fn it_goes_before_a_net_held_still_inside() {
    for works in [true, false] {
        let mut car = exposed();
        taking(&mut car, "Ring");
        let mut van = exposed();
        if works {
            taking(&mut van, "Work");
        }
        let bay = van.place_nested::<Net>("Bay");
        van.stepping(bay, Stepping::OuterFirst);
        van.seed(bay, [car.build().unwrap()]);
        let read = (ReadArc::new(bay).named("car"),);
        van.transition("Tow", read, (), |_: &Net| {
            Err::<(), _>(std::io::Error::other("declined"))
        })
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(MINUTE));
        let (mut net, vans, gate) = city(van);
        let token = net.tokens(vans).next().unwrap().0;
        net.nested_scope(vans, token, |nets| fire(&mut *nets[0].1, "Tow"))
            .unwrap();
        fire(&mut net, "Move");
        net.cancel_in_flight();
        let Some((Waiting::Held(held), _)) = net.waiting_inside(depot(&net, vans)) else {
            panic!("works {works}: another answer");
        };
        let named = (held.token.is_none(), held.holder.name.as_str());
        let expected = if works {
            (true, "Move")
        } else {
            (false, "Tow")
        };
        assert_eq!(named, expected, "works {works}");
        gate.open();
    }
}
