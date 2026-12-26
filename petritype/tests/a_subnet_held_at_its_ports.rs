//! A firing of the net around with an arc on a subnet's port, reserved or
//! in flight, holds the subnet still: it fires nothing, no scope reaches it
//! and nothing is written at its ports from outside, a control's command
//! included, until that firing ends (`Net::subnet_held_by` names it). The
//! other way round, a firing of the subnet that reads a port's token holds
//! that token: an arc of the net around that takes there waits for a free
//! token, launched or reserved alike, and takes it once that firing ends.

use crate::support;

use petritype::control::{Control, Value};
use petritype::{
    Launch, Lent, Net, NetBuilder, NetError, PressError, ReadArc, SubnetRef, TakeArc, TransitionId,
};
use support::gate::Gate;

/// A level: `Lobby`, its port, holding 1, and `Walk In`, inline, which
/// moves a number to `Hall`.
fn level() -> Net {
    let mut b = NetBuilder::new();
    let lobby = b.place::<u32>("Lobby");
    let hall = b.place::<u32>("Hall");
    b.port(lobby);
    b.seed(lobby, [1]);
    b.transition(
        "Walk In",
        (TakeArc::new(lobby).named("n"),),
        (hall.named("n").passing_on("n"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .inline();
    b.build().unwrap()
}

/// The world: `Door`, holding 7, and `Enter`, which moves it into the
/// level's lobby: reserved, or in flight with its transition function held
/// at `gate`. The control `add` puts 9 into the lobby.
///
/// Declared exposed.
fn world(reserved: bool, gate: &Gate) -> (Net, SubnetRef, TransitionId) {
    world_of(reserved, gate, true)
}

/// [`world`], declared exposed or not.
fn world_of(reserved: bool, gate: &Gate, exposed: bool) -> (Net, SubnetRef, TransitionId) {
    let mut b = NetBuilder::new();
    let door = b.place::<u32>("Door");
    b.seed(door, [7]);
    let level_1 = b.subnet_place("Level 1", level());
    let lobby = b.port_of::<u32>(level_1, "Lobby");
    let held = gate.clone();
    let mut enter = b.transition(
        "Enter",
        (TakeArc::new(door).named("n"),),
        (lobby.named("n").passing_on("n"),),
        move |n: Lent<u32>| {
            held.pass();
            (n.pass_on(),)
        },
    );
    if reserved {
        enter.waits_for_launch().inline();
    }
    let enter = enter.id();
    b.control(Control::inject("add", "Add", lobby, |_, _| 9));
    if exposed {
        b.exposed();
    }
    (b.build().unwrap(), level_1, enter)
}

fn lobby_count(net: &Net, level_1: SubnetRef) -> usize {
    let level = net.subnet(level_1.id()).unwrap();
    level.count(level.place_named("Lobby").unwrap())
}

/// A firing only reserved, with an arc on a subnet's port, holds the subnet
/// still exactly as a launched one does: named by `subnet_held_by`, the
/// subnet takes no turn, a scope into it and a write at its port, by the
/// program or a control, are refused with `SubnetHeld` naming the place
/// and the firing's transition; once the firing ends, all of them go
/// ahead.
#[test]
fn a_firing_reserved_on_a_port_holds_the_subnet_still_as_a_launched_one_does() {
    for reserved in [true, false] {
        let case = format!("reserved {reserved}");
        let gate = Gate::new();
        if reserved {
            gate.open();
        }
        let (mut net, level_1, enter) = world(reserved, &gate);
        let lobby = net.port_ref::<u32>(level_1.id(), "Lobby").unwrap();
        assert_eq!(net.subnet_held_by(level_1.id()), None, "{case}");
        let firing = net.fire(enter).unwrap().expect("named");
        assert_eq!(firing.is_reserved(), reserved, "{case}");

        assert_eq!(net.subnet_held_by(level_1.id()), Some(enter), "{case}");
        let held = |refused: &NetError| {
            matches!(
                refused,
                NetError::SubnetHeld { place, transition, reserved: said, .. }
                    if place == "Level 1" && *transition == enter && *said == reserved
            )
        };
        let scope = net.subnet_scope(level_1.id(), |_| ()).unwrap_err();
        assert!(held(&scope), "{case}: {scope:?}");
        let put = net.try_put(lobby, 8).unwrap_err();
        assert!(held(&put), "{case}: {put:?}");
        match net.press("add", Value::None) {
            Err(PressError::Write(refused)) => assert!(held(&refused), "{case}: {refused:?}"),
            other => panic!("{case}: refused, not {other:?}"),
        }
        assert!(
            net.fire_with(None, Launch::WAIT).unwrap().is_none(),
            "{case}: the level takes no turn"
        );
        if reserved {
            assert!(
                matches!(net.waiting(), Some(petritype::Waiting::Launch(_))),
                "{case}: subnet is held by the reserved port firing, so waiting reports launch"
            );
        }
        assert_eq!(lobby_count(&net, level_1), 1, "{case}: nothing changed");

        if reserved {
            net.launch_with(enter, Value::None, Launch::WAIT).unwrap();
        } else {
            gate.open();
            assert!(net.wait(&[firing]).unwrap()[0].landed(), "{case}");
        }
        assert_eq!(net.subnet_held_by(level_1.id()), None, "{case}");
        net.try_put(lobby, 8).expect("let go");
        net.press("add", Value::None).expect("let go");
        net.subnet_scope(level_1.id(), |_| ()).expect("let go");
        let walked = net.fire_with(None, Launch::WAIT).unwrap().expect("Walk In");
        assert_eq!(walked.path().len(), 1, "{case}: the level's own turn");
    }
}

/// A transition of the net around that takes at a subnet's port waits
/// while a firing of the subnet reads that token, launched and then only
/// reserved: it is enabled and waits for a free token, a fire by name is
/// refused with `TokensBeingRead` naming the reader, and it takes the token
/// once that firing has ended.
#[test]
fn a_take_at_a_port_waits_for_a_firing_of_the_subnet_that_reads_the_token() {
    for reserved in [false, true] {
        let case = format!("reserved {reserved}");
        let gate = Gate::new();
        let held = gate.clone();
        let mut level = NetBuilder::new();
        let lobby = level.place::<u32>("Lobby");
        level.port(lobby);
        level.seed(lobby, [1]);
        let mut look = level.transition(
            "Look",
            (ReadArc::new(lobby).named("n"),),
            (),
            move |_: &u32| held.pass(),
        );
        if reserved {
            look.waits_for_launch();
        }
        let look = look.id();
        let mut b = NetBuilder::new();
        let level_1 = b.subnet_place("Level 1", level.build().unwrap());
        let door = b.port_of::<u32>(level_1, "Lobby");
        let out = b.place::<u32>("Out");
        let leave = b
            .transition(
                "Leave",
                (TakeArc::new(door).named("n"),),
                (out.named("n").passing_on("n"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .inline()
            .id();
        let mut net = b.build().unwrap();
        let looking = net
            .subnet_scope(level_1.id(), |level| level.fire(look))
            .unwrap()
            .unwrap()
            .expect("named");
        assert_eq!(looking.is_reserved(), reserved, "{case}");

        let status = net.transition_status(leave).unwrap();
        assert!(status.enabled, "{case}");
        assert!(status.waiting_for_free_token, "{case}");
        let refused = net.fire(leave).unwrap_err();
        assert!(
            matches!(
                &refused,
                NetError::TokensBeingRead { transition, reader: Some((reader, _)), path, .. }
                    if *transition == leave && *reader == look && path.len() == 1
            ),
            "{case}: {refused:?}"
        );
        assert_eq!(net.count(out.id()), 0, "{case}");

        gate.open();
        net.subnet_scope(level_1.id(), |level| {
            if reserved {
                level.cancel(look).map(drop)
            } else {
                level.wait(&[looking]).map(drop)
            }
        })
        .unwrap()
        .unwrap();
        assert!(
            !net.transition_status(leave).unwrap().waiting_for_free_token,
            "{case}"
        );
        net.fire_with(leave, Launch::WAIT).unwrap().expect("named");
        assert_eq!(net.count(out.id()), 1, "{case}: taken");
    }
}

/// A write from outside an encapsulated net at the port of its subnet, held
/// there, is refused by the rule of encapsulated nets, which holds whether
/// or not the firing ends, and not by the hold; a control's command, inside
/// its net, by the hold.
#[test]
fn a_write_the_rule_refuses_is_not_said_to_wait_for_the_firing() {
    for reserved in [true, false] {
        let gate = Gate::new();
        let (mut net, level_1, enter) = world_of(reserved, &gate, false);
        let lobby = net.port_ref::<u32>(level_1.id(), "Lobby").unwrap();
        let token = net.tokens(lobby.id()).next().expect("a token").0;
        net.fire(enter).unwrap().expect("named");
        let refusals = [
            net.try_put(lobby, 8).map(drop),
            net.try_extend(lobby, [8]).map(drop),
            net.try_set_tokens(lobby, [8]),
            net.try_take(lobby, 1).map(drop),
            net.remove(lobby.id(), token),
            net.replace(lobby, token, 8),
        ];
        for refused in refusals {
            assert!(
                matches!(refused, Err(NetError::EncapsulatedNet { .. })),
                "reserved {reserved}: {refused:?}"
            );
        }
        let pressed = net.press("add", Value::None);
        assert!(
            matches!(pressed, Err(PressError::Write(NetError::SubnetHeld { .. }))),
            "reserved {reserved}: {pressed:?}"
        );
        gate.open();
    }
}
