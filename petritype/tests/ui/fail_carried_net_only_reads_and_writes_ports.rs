//! A transition function reaches a net a token it took carries through a
//! `CarriedNet`, which reads as the net does and writes at the ports its
//! arc reaches, and nothing more: a carried net fires on its own turn,
//! never in a function's, so firing, stepping, waiting on or catching it
//! up, setting its knobs, applying a command or a control to it, writing it
//! but through the loan, and swapping it for another net each need the net
//! itself, and do not compile. A read arc lends `&Net`, which does none of
//! it either.

use petritype::{
    Command, Firing, Lent, Net, NetBuilder, PlaceRef, ReadArc, Stepping, TakeArc, TokenId,
    TransitionId,
};

fn fire(unit: Lent<Net>, transition: TransitionId) {
    let _ = unit.net().fire(transition);
}

fn step(unit: Lent<Net>) {
    let _ = unit.net().step();
}

fn fire_choice(unit: Lent<Net>) {
    let _ = unit.net().fire(None);
}

fn wait(unit: Lent<Net>, firing: Firing) {
    let _ = unit.net().wait(&[firing]);
}

fn catch_up(unit: Lent<Net>) {
    let _ = unit.net().catch_up();
}

fn knobs(unit: Lent<Net>, transition: TransitionId, place: PlaceRef<Net>) {
    let net = unit.net();
    let _ = net.set_param("speed", 2_u32);
    let _ = net.switch_off(transition);
    let _ = net.set_stepping(place.id(), Stepping::Passive);
    let _ = net.drain_events();
    net.set_thread_limit(std::num::NonZeroUsize::MIN);
}

fn command(unit: Lent<Net>, command: Command) {
    let _ = unit.net().apply(command);
}

fn write_round_the_loan(unit: Lent<Net>, place: PlaceRef<u32>, token: TokenId) {
    let net = unit.net();
    Net::put(&mut *net, place, 1);
    let _ = Net::remove(&mut *net, place.id(), token);
    net.set_tokens(place, [1]);
}

fn swap(unit: Lent<Net>) {
    let net = unit.net();
    *net = Net::stand_in();
    let _ = std::mem::replace(&mut *net, Net::stand_in());
}

fn main() {
    let mut b = NetBuilder::new();
    let units = b.place_nested::<Net>("Units");
    b.transition(
        "Read",
        (ReadArc::new(units).named("unit"),),
        (),
        |unit: &Net| {
            let _ = unit.step();
        },
    );
    b.transition("Take", (TakeArc::new(units).named("unit"),), (), |unit: Lent<Net>| {
        step(unit);
    });
}
