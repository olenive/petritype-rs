//! The key `quiescent` of a token that carries nets: after any actions on a
//! scrapyard, on its cars and on their trailers, the key that a query reads,
//! and the answer kept of the transition whose filter reads it, are what the
//! rule gives when it is worked out from nothing (`rules/nets-inside-nets.md`
//! 24). Every function is inline and the clock moves only when an action
//! moves it.

use std::collections::HashMap;
use std::time::Duration;

use petritype::timing::Timing;
use petritype::{
    Clock, Filter, Guard, Lent, Net, NetBuilder, NetError, NetId, QuantityRef, Query, Stepping,
    TakeArc, TokenId,
};
use proptest::prelude::*;

use super::common::{config, start_time};

#[derive(Debug, Clone)]
enum Op {
    /// An action on the car this many places from the oldest.
    Car(u8, Inside),
    /// An action on the trailer of that car.
    Trailer(u8, Inside),
    SetTrailers(u8, u8),
    SetCars(u8),
    PutCar(u8),
    Crush,
    Step,
    Advance,
}

/// An action on a car or on a trailer.
#[derive(Debug, Clone)]
enum Inside {
    Fire(u8),
    LaunchWash,
    CancelWash,
    CancelInFlight,
    Switch(u8, bool),
    Cold(bool),
    Oil,
    Water(u8),
}

fn arb_inside() -> impl Strategy<Value = Inside> {
    prop_oneof![
        5 => (0..NAMES.len() as u8).prop_map(Inside::Fire),
        1 => Just(Inside::LaunchWash),
        1 => Just(Inside::CancelWash),
        1 => Just(Inside::CancelInFlight),
        3 => (0..NAMES.len() as u8, any::<bool>()).prop_map(|(at, on)| Inside::Switch(at, on)),
        1 => any::<bool>().prop_map(Inside::Cold),
        1 => Just(Inside::Oil),
        1 => (0..3_u8).prop_map(Inside::Water),
    ]
}

fn arb_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (any::<u8>(), arb_inside()).prop_map(|(car, op)| Op::Car(car, op)),
        4 => (any::<u8>(), arb_inside()).prop_map(|(car, op)| Op::Trailer(car, op)),
        2 => (any::<u8>(), 0..4_u8).prop_map(|(car, rule)| Op::SetTrailers(car, rule)),
        1 => (0..4_u8).prop_map(Op::SetCars),
        1 => (0..2_u8).prop_map(Op::PutCar),
        2 => Just(Op::Crush),
        1 => Just(Op::Step),
        1 => Just(Op::Advance),
    ]
}

fn rule(choice: u8) -> Stepping {
    [
        Stepping::InnerFirst,
        Stepping::TakeTurns,
        Stepping::OuterFirst,
        Stepping::Passive,
    ][choice as usize % 4]
}

/// The transitions of a car and of a trailer: one that a parameter holds
/// back, one that is reserved, one that fails its first try, and one that takes
/// from a quantitative place.
const NAMES: [&str; 4] = ["Drain", "Wash", "Pull the plug", "Pump"];

fn still() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start_time()).rate(0.0));
    b.exposed();
    b
}

/// The quantitative place `Water` of each car and trailer.
type Waters = HashMap<NetId, QuantityRef<i64>>;

/// A car with `oil` tokens, and a trailer like it where `trailer`.
fn car(oil: u8, trailer: bool, waters: &mut Waters) -> Net {
    let mut b = still();
    b.param("cold", oil.is_multiple_of(2));
    let tank = b.place::<u32>("Oil");
    b.seed(tank, 0..u32::from(oil));
    let water = b.quantitative_place::<i64>("Water");
    let oil = || (TakeArc::new(tank).named("oil"),);
    b.transition(NAMES[0], oil(), (), |_: Lent<u32>| ())
        .inline()
        .guard(Guard::function("warm", ("cold",), |cold: &bool| !cold));
    b.transition(NAMES[1], oil(), (), |_: Lent<u32>| ())
        .inline()
        .waits_for_launch();
    b.transition(
        NAMES[2],
        oil(),
        (),
        |_: Lent<u32>| -> Result<(), std::fmt::Error> { Err(std::fmt::Error) },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(60)));
    b.transition(NAMES[3], (), (), || ())
        .inline()
        .amount_arc(water.take(2).named("water"));
    if trailer {
        let trailers = b.place_nested::<Net>("Trailers");
        b.seed(trailers, [car(1, false, waters)]);
    }
    let car = b.build().unwrap();
    waters.insert(car.id(), water);
    car
}

/// Calls `f` with the net of the token this many places from the oldest of
/// the place `name`, where there is a token.
fn at(net: &mut Net, name: &str, nth: u8, f: impl FnOnce(&mut Net)) {
    let place = net.place_named(name).unwrap();
    let tokens: Vec<TokenId> = net.tokens(place).map(|(id, _)| id).collect();
    if let Some(&token) = tokens.get(nth as usize % tokens.len().max(1)) {
        net.nested_scope(place, token, |nets| f(nets[0].1)).unwrap();
    }
}

/// A refusal is an outcome of an action like any other.
fn may_be_refused<T>(_: Result<T, NetError>) {}

fn inside(net: &mut Net, waters: &Waters, op: &Inside) {
    let wash = net.transition_named(NAMES[1]).unwrap();
    match op {
        Inside::Fire(at) => {
            let transition = net.transition_named(NAMES[*at as usize]).unwrap();
            may_be_refused(net.fire(transition));
        }
        Inside::LaunchWash => may_be_refused(net.launch(wash, petritype::control::Value::None)),
        Inside::CancelWash => may_be_refused(net.cancel(wash)),
        Inside::CancelInFlight => {
            net.cancel_in_flight();
        }
        Inside::Switch(at, on) => {
            let transition = net.transition_named(NAMES[*at as usize]).unwrap();
            match on {
                true => net.switch_on(transition).unwrap(),
                false => net.switch_off(transition).unwrap(),
            }
        }
        Inside::Cold(cold) => net.set_param("cold", *cold).unwrap(),
        Inside::Oil => {
            let tank = net.place_ref::<u32>("Oil").unwrap();
            net.put(tank, 9);
        }
        Inside::Water(amount) => {
            let water = waters[&net.id()];
            net.set_amount(water, i64::from(*amount)).unwrap();
        }
    }
}

/// The rule, worked out from nothing but what each net says of itself.
fn quiescent(net: &Net, driven: bool) -> bool {
    let under_way = net.in_flight_summary();
    let own = under_way.in_flight + under_way.reserved == 0
        && under_way.between_tries + under_way.abandoned == 0
        && (driven || net.enabled().is_empty());
    own && net.places().all(|(place, info)| {
        let driven = driven || info.stepping == Some(Stepping::Passive);
        net.tokens(place).all(|(token, _)| {
            let nets = net.nested(place, token).unwrap_or_default();
            nets.iter().all(|(_, net)| quiescent(net, driven))
        })
    })
}

fn check(yard: &Net) -> Result<(), TestCaseError> {
    let cars = yard.place_named("Cars").unwrap();
    let driven = yard.stepping(cars) == Some(Stepping::Passive);
    let fresh: Vec<(TokenId, bool)> = yard
        .tokens(cars)
        .map(|(token, _)| {
            let net = yard.nested(cars, token).unwrap()[0].1;
            (token, quiescent(net, driven))
        })
        .collect();
    let first = fresh.iter().find(|(_, quiescent)| *quiescent);
    let crush = yard.transition_named("Crush").unwrap();
    // The kept answer first, before a query reads anything.
    prop_assert_eq!(yard.enabled().contains(&crush), first.is_some());
    let truly = Query::new().with_filter(Filter::equal("quiescent", true));
    let found: Vec<TokenId> = yard
        .query_ids(&truly)
        .unwrap()
        .into_iter()
        .map(|(_, token)| token)
        .collect();
    let expected: Vec<TokenId> = fresh
        .iter()
        .filter(|(_, quiescent)| *quiescent)
        .map(|(token, _)| *token)
        .collect();
    prop_assert_eq!(found, expected);
    for (token, says) in fresh {
        let keys = yard.keys(cars, token).unwrap();
        prop_assert_eq!(keys.get("quiescent"), Some(&says.into()));
    }
    prop_assert_eq!(yard.is_quiescent_deep(), quiescent(yard, false));
    Ok(())
}

fn run_case(ops: Vec<Op>, checks: bool) -> Result<(), TestCaseError> {
    let mut waters = Waters::new();
    let mut b = still();
    let cars = b.place_nested::<Net>("Cars");
    b.stepping(cars, Stepping::TakeTurns);
    b.seed(cars, [car(1, true, &mut waters), car(2, true, &mut waters)]);
    let arc = TakeArc::new(cars).filter(Filter::equal("quiescent", true));
    b.transition("Crush", (arc.named("car"),), (), |_: Lent<Net>| ())
        .inline();
    let mut yard = b.build().unwrap();
    yard.check_kept_answers(checks);
    check(&yard)?;
    for op in ops {
        match &op {
            Op::Car(nth, op) => at(&mut yard, "Cars", *nth, |car| inside(car, &waters, op)),
            Op::Trailer(nth, op) => at(&mut yard, "Cars", *nth, |car| {
                at(car, "Trailers", 0, |trailer| inside(trailer, &waters, op));
            }),
            Op::SetTrailers(nth, choice) => at(&mut yard, "Cars", *nth, |car| {
                let trailers = car.place_named("Trailers").unwrap();
                car.set_stepping(trailers, rule(*choice)).unwrap();
            }),
            Op::SetCars(choice) => yard.set_stepping(cars.id(), rule(*choice)).unwrap(),
            Op::PutCar(oil) => {
                yard.put(cars, car(*oil, true, &mut waters));
            }
            Op::Crush => {
                let crush = yard.transition_named("Crush").unwrap();
                may_be_refused(yard.fire(crush));
            }
            Op::Step => {
                let _ = yard.step();
            }
            Op::Advance => {
                may_be_refused(yard.advance());
                may_be_refused(yard.catch_up());
            }
        }
        check(&yard)?;
    }
    Ok(())
}

proptest! {
    #![proptest_config(config(64))]

    #[test]
    fn the_key_is_what_the_rule_gives_from_nothing(
        ops in prop::collection::vec(arb_op(), 1..30),
        checks in any::<bool>(),
    ) {
        run_case(ops, checks)?;
    }
}
