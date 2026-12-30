//! A firing in a net inside is a firing in flight like any other
//! (`rules/firing.md` 2, 4 and 27, `rules/nets-inside-nets.md` 22,
//! `rules/in-rust.md` 18 and 19): a fire that leaves the choice to the net
//! answers as it launches there, a wait asked of a net serves a firing of any
//! net of its tree, and a run that fires one firing at a time waits for the
//! firing it launched inside.
//!
//! The net is a scrapyard. Each test but the last two is named as the Python
//! library's test of the same case is.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, Firing, Lent, Net, NetBuilder, NetId, Outcome, PlaceId, PlaceRef, TakeArc, TokenId,
    TransitionBuilder, TransitionId, Waited,
};

use crate::support;
use support::gate::{Gate, Returns};

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

// ----- the scrapyard -----------------------------------------------------------------------

/// What a transition function of a car's net does, by the number of its call,
/// the first 1.
type Does = Arc<dyn Fn(u32) -> Result<(), std::io::Error> + Send + Sync>;

/// A function that waits at `gate`.
fn at(gate: &Gate) -> Does {
    let gate = gate.clone();
    Arc::new(move |_| {
        gate.pass();
        Ok(())
    })
}

/// A function that does nothing.
fn nothing() -> Does {
    Arc::new(|_| Ok(()))
}

/// A car's net. `Remove radio` calls `radio`, and is declared as `declare`
/// says besides; `Drain oil` is inline.
fn car(radio: Does, declare: &dyn Fn(&mut TransitionBuilder<'_>)) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let radios = b.place::<u32>("Radio");
    let oil = b.place::<u32>("Oil");
    b.seed(radios, [1]);
    b.seed(oil, [1]);
    let calls = Mutex::new(0);
    let mut remove = b.transition(
        "Remove radio",
        (TakeArc::new(radios).named("radio"),),
        (),
        move |_: Lent<u32>| {
            let call = {
                let mut calls = calls.lock().unwrap_or_else(PoisonError::into_inner);
                *calls += 1;
                *calls
            };
            radio(call)
        },
    );
    declare(&mut remove);
    b.transition(
        "Drain oil",
        (TakeArc::new(oil).named("oil"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    b.build().unwrap()
}

/// A scrapyard that holds `cars` in a place whose stepping rule is inner
/// first, and `operators` operators. `Crush` takes a car and an operator, and
/// the operator comes back. `Lunch`, declared after it, takes an operator who
/// does not come back.
struct Yard {
    net: Net,
    cars: PlaceRef<Net>,
    crush: TransitionId,
}

fn yard(cars: Vec<Net>, operators: u32, clock: Clock) -> Yard {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(clock);
    let place = b.place_nested::<Net>("Cars");
    let street = b.place_nested::<Net>("Street");
    let free = b.place::<u32>("Operators");
    b.seed(place, cars);
    b.seed(free, 0..operators);
    let crush = b
        .transition(
            "Crush",
            (
                TakeArc::new(place).named("car"),
                TakeArc::new(free).named("operator"),
            ),
            (free.named("free").passing_on("operator"),),
            |_: Lent<Net>, operator: Lent<u32>| (operator.pass_on(),),
        )
        .inline()
        .id();
    b.transition(
        "Lunch",
        (TakeArc::new(free).named("operator"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    b.transition(
        "Drive out",
        (TakeArc::new(place).named("car"),),
        (street.named("car").passing_on("car"),),
        |car: Lent<Net>| (car.pass_on(),),
    )
    .inline();
    let mut net = b.build().unwrap();
    // Off, but where a test moves a car.
    net.switch_off(net.transition_named("Drive out").unwrap())
        .unwrap();
    Yard {
        net,
        cars: place,
        crush,
    }
}

/// The one token of `place`, and the id of the net it carries.
fn the_token(net: &Net, place: PlaceId) -> (TokenId, NetId) {
    let (token, _) = net.tokens(place).next().expect("a token");
    let id = net.nested(place, token).expect("a place of nets")[0].1.id();
    (token, id)
}

/// `act` done in the net of the one token of `place`, lent by a scope.
fn inside<R>(net: &mut Net, place: PlaceId, act: impl FnOnce(&mut Net) -> R) -> R {
    let (token, _) = the_token(net, place);
    net.nested_scope(place, token, |nets| act(&mut *nets[0].1))
        .unwrap()
}

/// Fires `name` in `net`, which answers at launch.
fn fire(net: &mut Net, name: &str) -> Firing {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).unwrap().expect("named")
}

/// A clock that stands still.
fn still() -> Clock {
    Clock::simulated(start())
}

// ----- a wait ------------------------------------------------------------------------------

#[test]
fn a_wait_for_a_firing_that_has_ended_answers_at_once_with_what_it_came_to() {
    for fails in [false, true] {
        let radio: Does = match fails {
            true => Arc::new(|_| Err(std::io::Error::other("the bolt is stuck"))),
            false => nothing(),
        };
        let mut y = yard(vec![car(radio, &|_| {})], 1, still());
        let returns = Returns::of(&mut y.net);
        let firing = inside(&mut y.net, y.cars.id(), |car| fire(car, "Remove radio"));
        returns.next();
        y.net.catch_up().unwrap();
        assert!(firing.outcome().is_some(), "it has ended");
        let came_to = |waited: Vec<Waited>| match &waited[..] {
            [Waited::Ended(Outcome::Landed { .. })] => None,
            [Waited::Ended(Outcome::Failed(failed))] => Some(failed.error.to_string()),
            other => panic!("{other:?}"),
        };
        let expected = fails.then(|| "the bolt is stuck".to_owned());
        let waited = y.net.wait(std::slice::from_ref(&firing)).unwrap();
        assert_eq!(came_to(waited), expected);
        let crushed = y.net.fire(y.crush).unwrap().expect("named");
        assert!(crushed.outcome().is_some_and(Outcome::landed));
        assert_eq!(
            y.net.count(y.cars.id()),
            0,
            "the car's net has left the tree"
        );
        let waited = y.net.wait(std::slice::from_ref(&firing)).unwrap();
        assert_eq!(came_to(waited), expected);
    }
}

#[test]
fn a_wait_for_a_firing_that_the_call_cannot_reach_is_refused() {
    let gate = Gate::new();
    let mut first = yard(vec![], 1, still());
    let mut second = yard(vec![car(at(&gate), &|_| {})], 1, still());
    let cars = second.cars.id();
    let firing = inside(&mut second.net, cars, |car| fire(car, "Remove radio"));
    let refused = first.net.wait(std::slice::from_ref(&firing)).unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!(
            "a wait on the net {:?} cannot reach firing 1 of transition \"Remove radio\": its net \
             is in another tree; wait for it on a net of that tree",
            first.net.id()
        )
    );
    assert!(firing.outcome().is_none(), "it waited for nothing");
    gate.open();
    let waited = second.net.wait(&[firing]).unwrap();
    assert!(waited[0].landed(), "a net of its own tree waits for it");
}

#[test]
fn a_wait_on_a_lent_net_for_a_firing_around_it_that_has_not_ended_is_refused() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    b.exposed();
    let cars = b.place_nested::<Net>("Cars");
    let loads = b.place::<u32>("Loads");
    b.seed(cars, [car(nothing(), &|_| {})]);
    b.seed(loads, [1]);
    let held = gate.clone();
    b.transition(
        "Weigh",
        (TakeArc::new(loads).named("load"),),
        (),
        move |_: Lent<u32>| held.pass(),
    );
    let mut net = b.build().unwrap();
    let firing = fire(&mut net, "Weigh");
    let (refused, car) = inside(&mut net, cars.id(), |car| {
        let refused = car.wait(std::slice::from_ref(&firing)).unwrap_err();
        (refused, car.id())
    });
    assert_eq!(
        refused.to_string(),
        format!(
            "a wait on the net {car:?} cannot reach firing 1 of transition \"Weigh\": its net is \
             around the net that this scope lends; wait for it once the scope has ended"
        )
    );
    gate.open();
    assert!(net.wait(std::slice::from_ref(&firing)).unwrap()[0].landed());
    let waited = inside(&mut net, cars.id(), |car| car.wait(&[firing]).unwrap());
    assert!(waited[0].landed(), "one that has ended answers at once");
}
