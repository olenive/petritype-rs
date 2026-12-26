//! A firing reserved whose cancel was asked, and that has not ended, never
//! launches: it ends as cancelled at the first call that lands once its net
//! is let go (`rules/firing.md` 23). So what a net waits for passes over it,
//! to the next kind that holds (`rules/time.md` 20). It stays listed, saying
//! `cancel_asked`. No test sleeps or polls: the clocks stand still, and a
//! function waits at a gate.

use petritype::{
    Clock, Firing, HolderState, Lent, Net, NetBuilder, PlaceId, ReadArc, Stepping, TakeArc, Timing,
    Waiting,
};

use crate::support;
use support::gate::{Gate, Returns};
use support::held::{MINUTE, nine};

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

/// `name`, inline, which has one token of its own to take.
fn taking<'b>(b: &'b mut NetBuilder, name: &str) -> petritype::TransitionBuilder<'b> {
    let from = b.place::<u32>(format!("In {name}"));
    b.seed(from, [1]);
    let take = (TakeArc::new(from).named("x"),);
    let mut taking = b.transition(name, take, (), |_: Lent<u32>| {});
    taking.inline();
    taking
}

fn passive(b: &mut NetBuilder, name: &str, net: NetBuilder) -> petritype::PlaceRef<Net> {
    let place = b.place_nested::<Net>(name);
    b.stepping(place, Stepping::Passive);
    b.seed(place, [net.build().unwrap()]);
    place
}

fn fire(net: &mut Net, name: &str) -> Firing {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).unwrap().expect("named")
}

/// The place `Vans` or `Yards` of `net`, and the net its token carries.
fn carried<'n>(net: &'n Net, place: &str) -> (PlaceId, petritype::TokenId, &'n Net) {
    let place = net.place_named(place).unwrap();
    let (token, _) = net.tokens(place).next().unwrap();
    (place, token, net.nested(place, token).unwrap()[0].1)
}

fn within<R>(net: &mut Net, place: &str, act: impl FnOnce(&mut Net) -> R) -> R {
    let (place, token, _) = carried(net, place);
    net.nested_scope(place, token, |nets| act(&mut *nets[0].1))
        .unwrap()
}

/// `Hold`, reserved in the van's net, which `Move`, its function at the
/// gate, reads; beside the van, what `more` declares. `Work` in the van's net
/// is enabled where it `works`.
struct City {
    net: Net,
    hold: Firing,
    gate: Gate,
    returns: Returns,
}

/// The city before anything fires, and the gate of its `Move`.
fn declared(works: bool) -> (NetBuilder, Gate) {
    let mut van = exposed();
    taking(&mut van, "Hold").waits_for_launch();
    if works {
        taking(&mut van, "Work");
    }
    let mut b = exposed();
    let vans = passive(&mut b, "Vans", van);
    let gate = Gate::new();
    let held = gate.clone();
    let read = (ReadArc::new(vans).named("van"),);
    b.transition("Move", read, (), move |_: &Net| held.pass());
    (b, gate)
}

/// `Hold` reserved in the van of `net`, the city, and `Move` in flight.
fn begin(net: &mut Net, gate: &Gate) -> Firing {
    let hold = within(net, "Vans", |van| fire(van, "Hold"));
    fire(net, "Move");
    let mover = net.transition_named("Move").unwrap();
    net.switch_off(mover).unwrap();
    gate.arrivals(1);
    hold
}

fn city(works: bool, more: impl FnOnce(&mut NetBuilder)) -> City {
    let (mut b, gate) = declared(works);
    b.clock(Clock::simulated(nine()));
    more(&mut b);
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let hold = begin(&mut net, &gate);
    City {
        net,
        hold,
        gate,
        returns,
    }
}

impl City {
    /// The cancel asked, `Hold` left reserved in the kept net.
    fn cancel(&mut self) {
        self.net.cancel_in_flight();
        let [listed] = &carried(&self.net, "Vans").2.firings_reserved()[..] else {
            panic!("still listed");
        };
        assert!(listed.cancel_asked && self.hold.cancel_asked());
    }
}

fn launch_of(waiting: Option<Waiting>) -> (String, usize) {
    match waiting {
        Some(Waiting::Launch(launch)) => (launch.name, launch.path.len()),
        other => panic!("no launch: {other:?}"),
    }
}

/// In the kept net and in the net around it.
#[test]
fn the_next_kind_that_holds_answers() {
    for timed in [false, true] {
        let mut city = city(false, |b| {
            if timed {
                taking(b, "Ring").timing(Timing::after(MINUTE));
            }
        });
        assert_eq!(launch_of(city.net.waiting()), ("Hold".into(), 1));
        assert_eq!(
            launch_of(carried(&city.net, "Vans").2.waiting()),
            ("Hold".into(), 0)
        );
        city.cancel();
        assert_eq!(carried(&city.net, "Vans").2.waiting(), None);
        match city.net.waiting() {
            Some(Waiting::Clock(clock)) if timed => {
                assert_eq!((clock.name.as_str(), clock.at), ("Ring", nine() + MINUTE));
            }
            None if !timed => {}
            other => panic!("timed {timed}: {other:?}"),
        }
        city.gate.open();
        city.returns.next();
        city.net.catch_up_deep().unwrap();
        let failure = city.hold.outcome().and_then(|it| it.failure());
        assert_eq!(
            failure.expect("ended").kind,
            petritype::FailureKind::Cancelled
        );
    }
}

/// The city, a subnet, is cancelled alone: `Load`, reserved in a net further
/// on in the walk, still waits for its launch.
#[test]
fn a_later_reservation_whose_cancel_was_not_asked_is_the_one_named() {
    let (city, gate) = declared(false);
    let mut b = exposed();
    b.clock(Clock::simulated(nine()));
    let town = b.subnet_place("Town", city.build().unwrap()).id();
    let mut yard = exposed();
    taking(&mut yard, "Load").waits_for_launch();
    passive(&mut b, "Yards", yard);
    let mut net = b.build().unwrap();
    within(&mut net, "Yards", |yard| fire(yard, "Load"));
    let hold = net.subnet_scope(town, |city| begin(city, &gate)).unwrap();
    assert_eq!(launch_of(net.waiting()), ("Hold".into(), 2));
    net.subnet_scope(town, |city| drop(city.cancel_in_flight()))
        .unwrap();
    assert!(hold.is_reserved() && hold.cancel_asked());
    assert_eq!(launch_of(net.waiting()), ("Load".into(), 1));
    gate.open();
}

/// Asked itself, the kept net names the abandoned function that keeps it.
#[test]
fn in_a_net_an_abandoned_function_keeps_the_holder_is_named() {
    let mut city = city(true, |_| {});
    city.cancel();
    let (_, _, van) = carried(&city.net, "Vans");
    let Some((Waiting::Held(held), _)) = city.net.waiting_inside(van) else {
        panic!("{:?}", city.net.waiting_inside(van));
    };
    assert_eq!(held.token, None);
    assert_eq!(
        (held.holder.name.as_str(), held.holder.state),
        ("Move", HolderState::Keeps)
    );
    city.gate.open();
}
