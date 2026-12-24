//! A port of a subnet is one place of two nets. Where a net carried by a
//! token resting in it changes, at any depth, what either net worked out
//! about that port is worked out again: the transitions of the subnet, and
//! those of the net around it (`rules/nets-and-tokens.md` 14), whichever of
//! the two the program reached the carried net through.

use std::time::{Duration, SystemTime};

use petritype::{
    Clock, Filter, Guard, Net, NetBuilder, PlaceId, Priority, ReadArc, Timing, TransitionBuilder,
};

/// A net with a port `Bays` of numbers and a port `Deeper` of nets, which
/// holds `inside`.
fn bay(inside: Vec<Net>) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let bays = b.place::<u32>("Bays");
    let deeper = b.place_nested::<Net>("Deeper");
    b.port(bays);
    b.port(deeper);
    b.seed(deeper, inside);
    b.build().expect("a bay")
}

fn place(net: &Net, name: &str) -> PlaceId {
    net.place_named(name).expect("a place of that name")
}

/// Whether the bays of `net`, and of every net inside it, are empty.
fn is_empty(net: &Net) -> bool {
    let deeper = place(net, "Deeper");
    net.count(place(net, "Bays")) == 0
        && net.tokens(deeper).all(|(token, _)| {
            let nets = net.nested(deeper, token).expect("a carrier");
            nets.iter().all(|(_, inner)| is_empty(inner))
        })
}

/// `outer`, whose `O` reads through a window the port `Nets` of its subnet
/// `S`, which `I` of the subnet reads too, both only a net that is empty:
/// `O` by its filter where `filtered`, and as `options` says.
fn around(
    held: Net,
    filtered: bool,
    options: impl FnOnce(&mut TransitionBuilder<'_>),
) -> (Net, PlaceId, PlaceId) {
    let mut b = NetBuilder::new();
    b.exposed();
    let nets = b.place_nested::<Net>("Nets");
    b.port(nets);
    b.seed(nets, [held]);
    let empty = || Filter::function("is_empty", is_empty);
    let arc = ReadArc::new(nets).filter(empty()).named("net");
    b.transition("I", (arc,), (), |_: &Net| ()).inline();
    let subnet = b.build().expect("the subnet");

    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_530_000),
    ));
    let s = b.subnet_place("S", subnet);
    let window = b.port_of::<Net>(s, "Nets");
    let arc = match filtered {
        true => ReadArc::new(window).filter(empty()),
        false => ReadArc::new(window),
    };
    options(
        b.transition("O", (arc.named("net"),), (), |_: &Net| ())
            .inline(),
    );
    let outer = b.build().expect("the net around");
    (outer, s.id(), window.id())
}

/// `f` of the net the first token of `place` carries.
fn within<R>(net: &mut Net, place: PlaceId, f: impl FnOnce(&mut Net) -> R) -> R {
    let (token, _) = net.tokens(place).next().expect("a carrier");
    net.nested_scope(place, token, |nets| f(&mut *nets[0].1))
        .expect("the carrier is at rest")
}

/// `f` of the net in the port, or where `deep` of the net inside that,
/// reached by the net around through its window, or through the subnet.
fn change<R>(
    (outer, subnet, window): (&mut Net, PlaceId, PlaceId),
    (by_the_subnet, deep): (bool, bool),
    f: impl FnOnce(&mut Net) -> R,
) -> R {
    let reach = |held: &mut Net| match deep {
        true => {
            let deeper = place(held, "Deeper");
            within(held, deeper, f)
        }
        false => f(held),
    };
    if by_the_subnet {
        outer
            .subnet_scope(subnet, |inner| {
                let nets = place(inner, "Nets");
                within(inner, nets, reach)
            })
            .expect("the subnet is at rest")
    } else {
        within(outer, window, reach)
    }
}

fn load(net: &mut Net) {
    let bays = net.place_ref::<u32>("Bays").expect("Bays");
    net.put(bays, 1);
}

/// Each way to the net in the port and the net inside it, one after the
/// other, `held` the net the port holds.
fn ways() -> impl Iterator<Item = (bool, bool, Net)> {
    [(false, false), (true, false), (false, true), (true, true)]
        .into_iter()
        .map(|(by_the_subnet, deep)| {
            let inside = if deep { vec![bay(vec![])] } else { vec![] };
            (by_the_subnet, deep, bay(inside))
        })
}

/// Whether `O` of the net around and `I` of the subnet are enabled.
fn enabled(outer: &Net, subnet: PlaceId) -> [bool; 2] {
    let inner = outer.subnet(subnet).expect("the subnet");
    [outer, inner].map(|net| net.transition_statuses()[0].enabled)
}

#[test]
fn a_filter_of_either_net_is_asked_again() {
    for (by_the_subnet, deep, held) in ways() {
        let (mut outer, s, window) = around(held, true, |_| ());
        let way = (by_the_subnet, deep);
        assert_eq!(enabled(&outer, s), [true, true]);
        change((&mut outer, s, window), way, load);
        assert_eq!(enabled(&outer, s), [false, false], "{way:?}, loaded");
        change((&mut outer, s, window), way, |net| {
            let bays = net.place_ref::<u32>("Bays").expect("Bays");
            assert_eq!(net.take(bays, 1), [1]);
        });
        assert_eq!(enabled(&outer, s), [true, true], "{way:?}, empty again");
    }
}

#[test]
fn a_guard_and_a_priority_of_the_net_around_are_asked_again() {
    for (by_the_subnet, deep, held) in ways() {
        let way = (by_the_subnet, deep);
        let (mut outer, s, window) = around(held, false, |t| {
            let asks = ("net",);
            t.guard(Guard::function("is_empty_too", asks, is_empty));
        });
        assert!(outer.transition_statuses()[0].enabled);
        change((&mut outer, s, window), way, load);
        assert!(!outer.transition_statuses()[0].enabled, "{way:?}");
    }
    for (by_the_subnet, deep, held) in ways() {
        let way = (by_the_subnet, deep);
        let (mut outer, s, window) = around(held, false, |t| {
            t.priority(Priority::function("load", ("net",), |net: &Net| {
                f64::from(u8::from(!is_empty(net)))
            }));
        });
        assert_eq!(outer.transition_statuses()[0].priority, Some(0.0));
        change((&mut outer, s, window), way, load);
        let priority = outer.transition_statuses()[0].priority;
        assert_eq!(priority, Some(1.0), "{way:?}");
    }
}

#[test]
fn a_timed_transition_of_the_net_around_is_noted_again() {
    for (by_the_subnet, deep, held) in ways() {
        let way = (by_the_subnet, deep);
        let (mut outer, s, window) = around(held, true, |t| {
            t.timing(Timing::after(Duration::from_secs(5)));
        });
        assert!(outer.transition_statuses()[0].due.is_some());
        change((&mut outer, s, window), way, load);
        assert_eq!(outer.transition_statuses()[0].due, None, "{way:?}");
    }
}
