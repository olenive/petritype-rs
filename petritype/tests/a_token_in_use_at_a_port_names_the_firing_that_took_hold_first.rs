//! Where firings on both sides of a port hold one token there, the refusal to fire a
//! transition that would take it, and what the net waits for, name the firing that
//! the list of holders puts first (`Net::token_held_by`): the first to take hold, and
//! at one instant the firing of the net around.

use std::time::{Duration, SystemTime};

use petritype::{
    Clock, Lent, Net, NetBuilder, NetError, PlaceId, PlaceRef, ReadArc, SubnetRef, TakeArc, Waiting,
};

use crate::support::gate::Gate;

/// A shed whose port `Door` holds a crate, which `Inside` reads there and `Around`
/// reads from the yard, each in flight until `gate` opens, and `Grab` would take.
fn yard(gate: &Gate) -> (Net, SubnetRef, PlaceRef<u32>) {
    let look = || {
        let gate = gate.clone();
        move |_: &u32| gate.pass()
    };
    let mut b = NetBuilder::new();
    b.exposed();
    let door = b.place::<u32>("Door");
    b.port(door);
    b.seed(door, [1]);
    b.transition("Inside", (ReadArc::new(door).named("crate"),), (), look());
    let shed = b.build().expect("a shed");
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    let shed = b.subnet_place("Shed", shed);
    let door = b.port_of::<u32>(shed, "Door");
    b.transition("Around", (ReadArc::new(door).named("crate"),), (), look());
    b.transition(
        "Grab",
        (TakeArc::new(door).named("crate"),),
        (),
        |_: Lent<u32>| (),
    )
    .inline();
    (b.build().expect("a yard"), shed, door)
}

fn fire(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).expect("declared");
    net.fire(transition).unwrap().expect("in flight");
}

#[track_caller]
fn ensure_named(net: &mut Net, door: PlaceId, name: &str) {
    let (token, _) = net.tokens(door).next().expect("the crate");
    let held_by = net.token_held_by(door, token);
    assert_eq!(held_by.len(), 2, "{held_by:?}");
    let grab = net.transition_named("Grab").expect("declared");
    let refused = net.fire(grab).unwrap_err();
    let NetError::TokensBeingRead {
        reader: Some((reader, named)),
        firing: Some(firing),
        ..
    } = &refused
    else {
        panic!("{refused:?}")
    };
    assert_eq!(&**named, name, "{refused}");
    assert_eq!(
        (*reader, *firing),
        (held_by[0].transition, held_by[0].firing)
    );
    let Some(Waiting::FreeToken(waiting)) = net.waiting() else {
        panic!("{:?}", net.waiting())
    };
    let holder = waiting
        .holder
        .as_ref()
        .expect("the firing that took hold first");
    assert_eq!(
        (holder.firing, holder.name.as_str()),
        (held_by[0].firing, name)
    );
    // One of the subnet is said to be of that net.
    let of = match name {
        "Inside" => " of net \"",
        _ => " reads ",
    };
    assert!(
        waiting.words.contains(&format!("transition {name:?}{of}")),
        "{waiting:?}"
    );
}

#[test]
fn at_one_instant_the_firing_of_the_net_around_is_named() {
    let gate = Gate::new();
    let (mut net, shed, door) = yard(&gate);
    net.subnet_scope(shed.id(), |shed| fire(shed, "Inside"))
        .unwrap();
    fire(&mut net, "Around");
    ensure_named(&mut net, door.id(), "Around");
    gate.open();
}

#[test]
fn at_two_instants_the_first_to_take_hold_is_named() {
    let gate = Gate::new();
    let (mut net, shed, door) = yard(&gate);
    net.subnet_scope(shed.id(), |shed| fire(shed, "Inside"))
        .unwrap();
    net.advance_by(Duration::from_secs(1)).unwrap();
    fire(&mut net, "Around");
    ensure_named(&mut net, door.id(), "Inside");
    gate.open();
}
