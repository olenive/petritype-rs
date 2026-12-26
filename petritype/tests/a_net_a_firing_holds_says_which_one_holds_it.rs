//! A net that a firing around it holds, with a token it is carried by or at
//! one of its ports, launches nothing (`rules/nets-inside-nets.md` 5, 20).
//! Asked itself, where something is enabled in it or a firing is reserved
//! there, it waits for that firing: the first kind of answer, `Waiting::Held`
//! with no token, which names the firing (`rules/time.md` 20). A Rust net sees no net around it, so the
//! answer is given to a reader that asks from around, as the runner does
//! (`Net::waiting_inside`). A scope is refused on a net so held, so no run
//! begins there. No test sleeps: the clocks stand still, and a function waits
//! at a gate.

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, FiringId, HeldWaiting, HolderState, Lent, Net, NetBuilder, NetError, PlaceId, ReadArc,
    Stepping, TakeArc, Timing, TokenId, Waiting,
};

use crate::support;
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

/// What else waits in the van's net: `Ring`, which has a bell to take.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Beside {
    Nothing,
    /// Reserved, waiting for its launch.
    Reserved,
    /// Timed, due in two minutes, and in one.
    TimedLater,
    TimedDue,
    /// Between tries, the next due in two minutes, and in one.
    TryLater,
    TryDue,
    /// Between tries, its transition switched off.
    SwitchedOff,
}

/// How `Move` holds the van's net.
#[derive(Debug, Clone, Copy, PartialEq)]
enum By {
    Reading,
    Taking,
    ItsPort,
}

/// The van's net, `van`, on a clock that stands at nine, in `Vans`, and `Move`,
/// which holds it `by`, its function at the gate: the net around, that place,
/// and the van's token, `None` for a subnet.
fn held_by(van: NetBuilder, by: By) -> (Net, PlaceId, Option<TokenId>, Gate) {
    let mut b = exposed();
    b.clock(Clock::simulated(nine()));
    let gate = Gate::new();
    let held = gate.clone();
    let van = van.build().unwrap();
    let vans = if by == By::ItsPort {
        let vans = b.subnet_place("Vans", van);
        let read = (ReadArc::new(b.port_of::<u32>(vans, "Door")).named("van"),);
        b.transition("Move", read, (), move |_: &u32| held.pass());
        vans.id()
    } else {
        let vans = b.place_nested::<Net>("Vans");
        b.stepping(vans, Stepping::Passive);
        b.seed(vans, [van]);
        if by == By::Reading {
            let read = (ReadArc::new(vans).named("van"),);
            b.transition("Move", read, (), move |_: &Net| held.pass());
        } else {
            let take = (TakeArc::new(vans).cancels_reserved().named("van"),);
            b.transition("Move", take, (), move |_: Lent<Net>| held.pass());
        }
        vans.id()
    };
    let net = b.build().unwrap();
    let token = net.tokens(vans).next().map(|(token, _)| token);
    (net, vans, token, gate)
}

/// `f` in the van's net, which nothing holds.
fn in_van(net: &mut Net, vans: PlaceId, token: Option<TokenId>, f: impl FnOnce(&mut Net)) {
    match token {
        None => net.subnet_scope(vans, f).unwrap(),
        Some(token) => net
            .nested_scope(vans, token, |nets| f(&mut *nets[0].1))
            .unwrap(),
    }
}

/// The van's net, whether `Move` has taken it or not.
fn van_of(net: &Net, vans: PlaceId, token: Option<TokenId>) -> &Net {
    match token {
        None => net.subnet(vans).unwrap(),
        Some(token) => match net.taken_token(vans, token) {
            Some(taken) => taken.nested().unwrap()[0].1,
            None => net.nested(vans, token).unwrap()[0].1,
        },
    }
}

/// What the van's net, held by `Move`, waits for: `Work` enabled in it where
/// it `works`, on a thread where the one there is is `Move`'s, and `beside`
/// it `Ring`; asked a minute past nine where something came due then.
fn asked(works: Option<bool>, beside: Beside, by: By) -> (Net, Option<Waiting>, Gate) {
    let mut van = exposed();
    let door = van.place::<u32>("Door");
    van.port(door);
    van.seed(door, [1]);
    if let Some(on_a_thread) = works {
        let jobs = van.place::<u32>("Jobs");
        van.seed(jobs, [1]);
        let take = (TakeArc::new(jobs).named("job"),);
        let mut work = van.transition("Work", take, (), |_: Lent<u32>| {});
        if !on_a_thread {
            work.inline();
        }
    }
    if beside != Beside::Nothing {
        let bells = van.place::<u32>("Bells");
        van.seed(bells, [1]);
        let take = (TakeArc::new(bells).named("bell"),);
        let mut ring = van.transition("Ring", take, (), |_: Lent<u32>| {
            Err::<(), _>(std::io::Error::other("declined"))
        });
        ring.inline();
        match beside {
            Beside::Reserved => ring.waits_for_launch(),
            Beside::TimedLater => ring.timing(Timing::after(2 * MINUTE)),
            Beside::TimedDue => ring.timing(Timing::after(MINUTE)),
            Beside::TryLater => ring.tries(2).wait_between_tries(Timing::after(2 * MINUTE)),
            _ => ring.tries(2).wait_between_tries(Timing::after(MINUTE)),
        };
    }
    let (mut net, vans, token, gate) = held_by(van, by);
    net.set_thread_limit(1.try_into().unwrap());
    let begins = |van: &mut Net| {
        if !matches!(
            beside,
            Beside::Nothing | Beside::TimedLater | Beside::TimedDue
        ) {
            fire(van, "Ring");
        }
        if beside == Beside::SwitchedOff {
            van.switch_off(van.transition_named("Ring").unwrap())
                .unwrap();
        }
    };
    in_van(&mut net, vans, token, begins);
    fire(&mut net, "Move");
    if matches!(beside, Beside::TimedDue | Beside::TryDue) {
        net.advance_by(MINUTE).unwrap();
    }
    let van = van_of(&net, vans, token);
    let found = net.waiting_inside(van).map(|(found, _)| found);
    (net, found, gate)
}

const BYS: [By; 3] = [By::Reading, By::Taking, By::ItsPort];

/// Nothing in a held net launches, a reservation included, so its holder is
/// the cause, and goes before a firing reserved there, a thread, what is
/// due, a switch and the clock (`rules/time.md` 20).
#[test]
fn the_firing_that_holds_it_goes_before_whatever_else_waits_there() {
    for by in BYS {
        for on_a_thread in [false, true] {
            for beside in [
                Beside::Nothing,
                Beside::Reserved,
                Beside::TimedLater,
                Beside::TimedDue,
                Beside::TryLater,
                Beside::TryDue,
                Beside::SwitchedOff,
            ] {
                let case = format!("{by:?}, {beside:?}, on a thread {on_a_thread}");
                let (net, found, gate) = asked(Some(on_a_thread), beside, by);
                let Some(Waiting::Held(held)) = found else {
                    panic!("{case}: {found:?}");
                };
                assert_eq!((held.token, held.path.len()), (None, 0), "{case}");
                let enabled = "the net has something enabled and is held by firing 1 of ";
                assert!(held.words.starts_with(enabled), "{case}: {}", held.words);
                let holder = held.holder;
                assert_eq!(
                    (holder.firing, holder.name.as_str(), holder.path),
                    (FiringId::new(1), "Move", None),
                    "{case}"
                );
                drop(net);
                gate.open();
            }
        }
    }
}

/// With nothing enabled or reserved there the firing that holds the net keeps
/// nothing from launching: the other kinds answer as they would, what is due
/// with that firing.
#[test]
fn with_nothing_enabled_there_what_waits_there_answers() {
    for by in BYS {
        for beside in [
            Beside::Nothing,
            Beside::TryLater,
            Beside::TryDue,
            Beside::SwitchedOff,
        ] {
            let (_net, found, gate) = asked(None, beside, by);
            let said = match &found {
                None => ("nothing", false),
                Some(Waiting::Clock(clock)) => ("clock", clock.holder.is_some()),
                Some(Waiting::Switch(_)) => ("switch", false),
                Some(other) => panic!("{by:?}, {beside:?}: {other:?}"),
            };
            let expected = match beside {
                Beside::Nothing => ("nothing", false),
                Beside::TryDue => ("clock", true),
                Beside::SwitchedOff => ("switch", false),
                _ => ("clock", false),
            };
            assert_eq!(said, expected, "{by:?}, {beside:?}: {found:?}");
            gate.open();
        }
    }
}

/// The van's net, which `Move` is to hold `by`, with nothing enabled in it and
/// a firing of `Ring` reserved, in it or, where `below`, in a net inside it.
fn ringing(by: By, below: bool) -> (Net, PlaceId, Option<TokenId>, Gate) {
    let mut van = exposed();
    let door = van.place::<u32>("Door");
    van.port(door);
    van.seed(door, [1]);
    let seat = below.then(|| {
        let mut yard = exposed();
        taking(&mut yard, "Ring").waits_for_launch();
        van.subnet_place("Yard", yard.build().unwrap()).id()
    });
    if !below {
        taking(&mut van, "Ring").waits_for_launch();
    }
    let (mut net, vans, token, gate) = held_by(van, by);
    in_van(&mut net, vans, token, |van| match seat {
        Some(seat) => van.subnet_scope(seat, |yard| fire(yard, "Ring")).unwrap(),
        None => fire(van, "Ring"),
    });
    (net, vans, token, gate)
}

/// Nothing is enabled there, and `Ring`'s firing, in the net asked or one
/// inside it, still waits for its launch, which it cannot have while `Move`
/// holds the net.
#[test]
fn a_firing_reserved_there_cannot_launch_either_so_the_holder_answers() {
    for by in BYS {
        for below in [false, true] {
            let case = format!("{by:?}, below {below}");
            let (mut net, vans, token, gate) = ringing(by, below);
            let before = net.waiting_inside(van_of(&net, vans, token));
            assert!(
                matches!(before, Some((Waiting::Launch(_), _))),
                "{case}: {before:?}"
            );
            fire(&mut net, "Move");
            let van = van_of(&net, vans, token);
            let Some((held, whose)) = itself(&net, van) else {
                panic!("{case}: nothing");
            };
            assert_eq!((held.path.len(), whose), (0, Some(net.id())), "{case}");
            assert_eq!(
                held.words,
                format!(
                    "the net has a firing reserved and is held by firing 1 of transition \"Move\" of \
                     net \"{:?}\", until it lands",
                    net.id()
                ),
                "{case}"
            );
            let state = match by {
                By::Reading => HolderState::Reads,
                _ => HolderState::InFlight,
            };
            assert_eq!(
                (held.holder.name.as_str(), held.holder.state),
                ("Move", state),
                "{case}"
            );
            gate.open();
        }
    }
}

/// Once its cancel is asked it never launches, and is no reason to name the
/// holder: `Move`'s function, abandoned, keeps the net.
#[test]
fn one_whose_cancel_was_asked_is_no_reason_to_name_the_holder() {
    let (mut net, vans, token, gate) = ringing(By::Reading, false);
    fire(&mut net, "Move");
    assert!(itself(&net, van_of(&net, vans, token)).is_some());
    net.cancel_in_flight();
    let van = van_of(&net, vans, token);
    let [ringing] = &van.firings_reserved()[..] else {
        panic!("one is reserved");
    };
    assert!(ringing.cancel_asked);
    assert_eq!(net.waiting_inside(van), None);
    gate.open();
}

/// Asked of the net around, a net it holds still is named last.
#[test]
fn a_net_held_inside_the_net_asked_is_still_named_last() {
    let (net, _, gate) = asked(Some(false), Beside::Reserved, By::Reading);
    let found = net.waiting();
    let Some(Waiting::Launch(launch)) = &found else {
        panic!("{found:?}");
    };
    assert_eq!((launch.name.as_str(), launch.path.len()), ("Ring", 1));
    gate.open();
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
