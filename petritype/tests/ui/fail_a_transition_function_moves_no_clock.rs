//! A transition function moves no clock: a net it reaches through a token
//! it took or reads is lent as a `CarriedNet` or a `&Net`, which tell the
//! clock's reading and cannot advance it, give it a rate or make it again.

use std::time::Duration;

use petritype::{Clock, Lent, Net, NetBuilder, ReadArc, TakeArc};

fn advance(unit: Lent<Net>) {
    let _ = unit.net().now();
    let _ = unit.net().advance();
    let _ = unit.net().advance_by(Duration::from_secs(1));
}

fn rate(unit: Lent<Net>) {
    let _ = unit.net().set_clock_rate(2.0);
    let _ = unit.net().set_clock(Clock::real());
}

fn main() {
    let mut b = NetBuilder::new();
    let units = b.place_nested::<Net>("Units");
    b.transition(
        "Read",
        (ReadArc::new(units).named("unit"),),
        (),
        |unit: &Net| {
            let _ = unit.now();
            let _ = unit.advance();
        },
    );
    b.transition("Take", (TakeArc::new(units).named("unit"),), (), |unit: Lent<Net>| {
        advance(unit);
    });
    let _ = rate;
}
