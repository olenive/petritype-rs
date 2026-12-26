//! A firing whose cancel was asked and that has not ended says so wherever it
//! is listed, as `cancel_asked` (`rules/firing.md` 23). No call runs beside a
//! cancel, so it is seen in two ways: a cancel leaves a firing reserved or
//! between tries in a net an abandoned function keeps, until the first call
//! that lands once the function has returned; and an observer, told as a
//! cancel ends one firing, reads the net while the others wait to be ended.
//! The next try of a firing so asked is due nowhere (`rules/time.md` 24). No
//! test sleeps or polls: the clocks stand still, and a function waits at a
//! gate.

use std::sync::{Arc, Mutex};

use petritype::{
    Clock, Event, FailureKind, Firing, HolderState, Lent, Net, NetBuilder, PlaceId, ReadArc,
    Stepping, TakeArc, Timing, TokenId, Waiting, WaitingHolder,
};

use crate::support;
use support::gate::{Gate, Returns};
use support::held::{MINUTE, nine};

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

fn declined() -> Result<(), std::io::Error> {
    Err(std::io::Error::other("declined"))
}

/// `Charge`, inline, which declines its order, with nine minutes to its
/// second try, or waiting for its launch.
fn charging(b: &mut NetBuilder, waits_for_launch: bool) {
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let take = (TakeArc::new(orders).named("order"),);
    let mut charge = b.transition("Charge", take, (), |_: Lent<u32>| declined());
    charge
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(9 * MINUTE));
    if waits_for_launch {
        charge.waits_for_launch();
    }
}

/// `Ring`, inline, which has one bell to take, a minute on where `timed`.
fn ringing(b: &mut NetBuilder, timed: bool) {
    let bells = b.place::<u32>("Bells");
    b.seed(bells, [1]);
    let take = (TakeArc::new(bells).named("bell"),);
    let mut ring = b.transition("Ring", take, (), |_: Lent<u32>| {});
    ring.inline();
    if timed {
        ring.timing(Timing::after(MINUTE));
    }
}

fn fire(net: &mut Net, name: &str) -> Firing {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).unwrap().expect("named")
}

/// Each transition of `net` with a firing under way, and whether that firing
/// says its cancel was asked, as each listing gives it.
fn listed(net: &Net) -> Vec<(String, bool)> {
    let reserved = net.firings_reserved().into_iter();
    let in_flight = net.firings_in_flight().into_iter();
    let between = net.firings_between_tries().into_iter();
    reserved
        .map(|each| (each.transition, each.cancel_asked))
        .chain(in_flight.map(|each| (each.transition, each.cancel_asked)))
        .chain(between.map(|each| (each.transition, each.cancel_asked)))
        .map(|(transition, asked)| {
            let (_, info) = net.transitions().find(|(id, _)| *id == transition).unwrap();
            (info.name.to_owned(), asked)
        })
        .collect()
}

fn says(names: &[&str], asked: bool) -> Vec<(String, bool)> {
    names.iter().map(|name| ((*name).into(), asked)).collect()
}

fn carrier(net: &Net, place: &str) -> (PlaceId, TokenId) {
    let place = net.place_named(place).unwrap();
    (place, net.tokens(place).next().unwrap().0)
}

/// The net the one token of `place`, at rest or taken by a firing reserved,
/// carries.
fn carried<'n>(net: &'n Net, place: &str) -> &'n Net {
    let place = net.place_named(place).unwrap();
    if let Some((token, _)) = net.tokens(place).next() {
        return net.nested(place, token).unwrap()[0].1;
    }
    let taken = net.firings_reserved().into_iter().flat_map(|it| it.tokens);
    let token = taken.map(|it| (it.place, it.id)).find(|it| it.0 == place);
    let (place, token) = token.expect("a token taken");
    net.taken_token(place, token).unwrap().nested().unwrap()[0].1
}

fn passive(b: &mut NetBuilder, name: &str, net: Net) -> petritype::PlaceRef<Net> {
    let place = b.place_nested::<Net>(name);
    b.stepping(place, Stepping::Passive);
    b.seed(place, [net]);
    place
}

/// `City`, on a clock that stands at nine, holds the van, whose net is
/// `depot`; `Move` reads it, its function at the gate.
struct City {
    net: Net,
    gate: Gate,
    returns: Returns,
}

impl City {
    fn of(depot: NetBuilder) -> City {
        let mut b = exposed();
        b.clock(Clock::simulated(nine()));
        let vans = passive(&mut b, "Vans", depot.build().unwrap());
        let gate = Gate::new();
        let held = gate.clone();
        let read = (ReadArc::new(vans).named("van"),);
        b.transition("Move", read, (), move |_: &Net| held.pass());
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        City { net, gate, returns }
    }

    fn depot(&self) -> &Net {
        carried(&self.net, "Vans")
    }

    fn at_depot<R>(&mut self, act: impl FnOnce(&mut Net) -> R) -> R {
        within(&mut self.net, "Vans", act)
    }

    /// `Move` in flight, its function at the gate.
    fn moves(&mut self) -> Firing {
        let moving = fire(&mut self.net, "Move");
        self.gate.arrivals(1);
        moving
    }

    /// `Move`'s abandoned function returns, and a call finds it so.
    fn let_go(&mut self) {
        self.gate.open();
        self.returns.next();
        self.net.catch_up_deep().unwrap();
    }
}

fn within<R>(net: &mut Net, place: &str, act: impl FnOnce(&mut Net) -> R) -> R {
    let (place, token) = carrier(net, place);
    net.nested_scope(place, token, |nets| act(&mut *nets[0].1))
        .unwrap()
}

fn cancelled(firing: &Firing) -> bool {
    let failure = firing.outcome().and_then(|outcome| outcome.failure());
    failure.is_some_and(|failure| failure.kind == FailureKind::Cancelled)
}

// ----- left in a net an abandoned function keeps -----------------------------

#[test]
fn one_that_waits_in_a_kept_net_says_so_until_it_ends() {
    for waits_for_launch in [false, true] {
        let mut depot = exposed();
        charging(&mut depot, waits_for_launch);
        let mut city = City::of(depot);
        let charge = city.at_depot(|depot| fire(depot, "Charge"));
        let moving = city.moves();
        assert_eq!(listed(&city.net), says(&["Move"], false));
        assert_eq!(listed(city.depot()), says(&["Charge"], false));
        assert!(!moving.cancel_asked() && !charge.cancel_asked());

        city.net.cancel_in_flight();
        assert_eq!(listed(&city.net), []);
        assert_eq!(listed(city.depot()), says(&["Charge"], true));
        assert!(charge.cancel_asked());
        assert!(!moving.cancel_asked(), "Move has ended");
        let holders = city.net.net_held_by(city.depot().id());
        assert_eq!(holders.len(), 1);
        assert!(!holders[0].cancel_asked, "Move has ended");

        city.let_go();
        assert!(cancelled(&charge) && !charge.cancel_asked());
        assert_eq!(listed(city.depot()), []);
    }
}

/// `Tow`, reserved in the kept net, has the token whose net `Charge` waits in.
#[test]
fn one_in_a_net_a_firing_left_there_has_taken_says_so_too() {
    let mut car = exposed();
    charging(&mut car, false);
    let mut depot = exposed();
    let cars = passive(&mut depot, "Cars", car.build().unwrap());
    let take = (TakeArc::new(cars).cancels_reserved().named("car"),);
    depot
        .transition("Tow", take, (), |_: Lent<Net>| {})
        .inline()
        .waits_for_launch();
    let mut city = City::of(depot);
    city.at_depot(|depot| {
        within(depot, "Cars", |car| fire(car, "Charge"));
        fire(depot, "Tow")
    });
    city.moves();
    city.net.cancel_in_flight();
    assert_eq!(listed(city.depot()), says(&["Tow"], true));
    let car = carried(city.depot(), "Cars");
    assert_eq!(listed(car), says(&["Charge"], true));
    let held = city.depot().net_held_by(car.id());
    assert_eq!(held.len(), 1);
    assert!(held[0].reserved && held[0].cancel_asked);
    city.gate.open();
}

/// What a net waits for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum What {
    /// `Ring`, due in a car whose token `Tow` reads.
    DueInAHeldNet,
    /// A token `Tow` reads, which `Scrap` would take.
    ATokenRead,
    /// A token whose net has `Charge` between tries, which `Scrap` would take.
    ACarrier,
    /// `Tow` reads the token of a car with `Ring` enabled.
    ANetHeldStill,
    /// `Tow` reads 5 of the 6 in the depot's `Tank`, from which `Scrap` would
    /// take 3.
    AnAmountRead,
}

/// `Depot`, the van's net, with a car in its `Bay`.
fn depot(what: What) -> NetBuilder {
    let mut car = exposed();
    match what {
        What::ACarrier => charging(&mut car, false),
        What::AnAmountRead => {}
        _ => ringing(&mut car, what == What::DueInAHeldNet),
    }
    let mut b = exposed();
    let bay = b.place_nested::<Net>("Bay");
    b.seed(bay, [car.build().unwrap()]);
    if what == What::AnAmountRead {
        let tank = b.quantitative_place::<i64>("Tank");
        b.seed_amount(tank, 6);
        b.transition("Tow", (), (), declined)
            .amount_arc(tank.read(5).named("gauge"))
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(9 * MINUTE));
        b.transition("Scrap", (), (), || ())
            .amount_arc(tank.take(3).named("fuel"));
    } else if what != What::ACarrier {
        let read = (ReadArc::new(bay).named("car"),);
        b.transition("Tow", read, (), |_: &Net| declined())
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(9 * MINUTE));
    }
    if matches!(what, What::ATokenRead | What::ACarrier) {
        let take = (TakeArc::new(bay).named("car"),);
        b.transition("Scrap", take, (), |_: Lent<Net>| {});
    }
    b
}

fn holder_of(waiting: Waiting) -> (&'static str, WaitingHolder) {
    match waiting {
        Waiting::Clock(clock) => ("clock", clock.holder.unwrap()),
        Waiting::FreeToken(free) => ("free token", free.holder.unwrap()),
        Waiting::Held(held) => ("held", held.holder),
        other => panic!("no holder: {other:?}"),
    }
}

#[test]
fn the_firing_a_net_waits_for_and_the_firings_that_hold_a_token_say_so() {
    for (what, kind) in [
        (What::DueInAHeldNet, "clock"),
        (What::ATokenRead, "free token"),
        (What::ACarrier, "free token"),
        (What::ANetHeldStill, "held"),
        (What::AnAmountRead, "free token"),
    ] {
        let mut city = City::of(depot(what));
        let name = match what {
            What::ACarrier => "Charge",
            _ => "Tow",
        };
        let firing = city.at_depot(|depot| match what {
            What::ACarrier => within(depot, "Bay", |car| fire(car, "Charge")),
            _ => fire(depot, "Tow"),
        });
        city.moves();
        if what == What::DueInAHeldNet {
            city.net.advance().unwrap();
        }
        for asked in [false, true] {
            if asked {
                city.net.cancel_in_flight();
                assert!(firing.is_between_tries(), "{what:?}");
            }
            let depot = city.depot();
            if asked || what == What::DueInAHeldNet {
                // Else the next try, which the clock brings, is told first.
                let (found, holder) = holder_of(depot.waiting().expect("it waits"));
                assert_eq!(found, kind, "{what:?}");
                assert_eq!((holder.firing, holder.name.as_str()), (firing.id(), name));
                assert_eq!(holder.cancel_asked, asked, "{what:?}");
            }
            let (bay, token) = carrier(depot, "Bay");
            for held in [
                depot.token_held_by(bay, token),
                depot.net_held_by(carried(depot, "Bay").id()),
            ] {
                let says: Vec<_> = held.iter().map(|it| (it.firing, it.cancel_asked)).collect();
                match what {
                    What::ACarrier | What::AnAmountRead => assert_eq!(says, []),
                    _ => assert_eq!(says, [(firing.id(), asked)], "{what:?}"),
                }
            }
        }
        city.let_go();
        assert!(cancelled(&firing), "{what:?}");
    }
}

// ----- the next try of one whose cancel was asked ----------------------------

#[test]
fn the_try_of_one_whose_cancel_was_asked_is_due_nowhere() {
    let mut depot = exposed();
    charging(&mut depot, false);
    let mut city = City::of(depot);
    let try_at = nine() + 9 * MINUTE;
    city.at_depot(|depot| fire(depot, "Charge"));
    city.moves();
    let due = |city: &City| {
        [
            city.net.next_due(),
            city.depot().next_due(),
            city.net.next_try_wake(),
            city.depot().next_try_wake(),
        ]
    };
    assert_eq!(due(&city), [Some(try_at); 4]);
    assert!(matches!(city.depot().waiting(), Some(Waiting::Clock(_))));

    city.net.cancel_in_flight();
    // Before the try would have been due, and after.
    for _look in 0..2 {
        assert_eq!(due(&city), [None; 4]);
        assert_eq!(city.depot().waiting(), None);
        assert_eq!(city.depot().firings_between_tries()[0].next_try_at, try_at);
        assert!(!city.net.a_due_try_would_launch());
        assert!(!city.depot().would_launch().unwrap());
        // Nothing due holds the clock back.
        city.net.advance_by(10 * MINUTE).unwrap();
    }
    city.gate.open();
}

#[test]
fn one_whose_transition_is_switched_off_waits_for_no_switch() {
    let mut depot = exposed();
    charging(&mut depot, false);
    let mut city = City::of(depot);
    city.at_depot(|depot| {
        fire(depot, "Charge");
        let charge = depot.transition_named("Charge").unwrap();
        depot.switch_off(charge).unwrap();
    });
    city.moves();
    assert!(matches!(city.depot().waiting(), Some(Waiting::Switch(_))));
    city.net.cancel_in_flight();
    assert_eq!(city.depot().waiting(), None);
    city.gate.open();
}

// ----- while a cancel ends one after another --------------------------------

/// What an observer read as `Idle`, the first a cancel ends, was told failed.
#[derive(Debug, Default, PartialEq)]
struct Seen {
    listed: Vec<(String, bool)>,
    longest: Option<bool>,
    next_due: bool,
    waits_for: Option<(HolderState, bool)>,
}

/// `Idle` and `Hold` are reserved, `Mix` runs on the one thread there is and
/// `Charge` is between tries; `Ring`, in the net of a subnet, waits for the
/// thread `Mix` has. The cancel asks all of them before it ends the first.
#[test]
fn an_observer_sees_every_firing_asked_as_a_cancel_ends_the_first() {
    let mut oven = exposed();
    let bells = oven.place::<u32>("Bells");
    oven.seed(bells, [1]);
    let take = (TakeArc::new(bells).named("bell"),);
    oven.transition("Ring", take, (), |_: Lent<u32>| {});
    let mut b = exposed();
    b.clock(Clock::simulated(nine()));
    let oven = b.subnet_place("Oven", oven.build().unwrap());
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1, 2, 3]);
    for name in ["Idle", "Hold"] {
        let take = (TakeArc::new(jobs).named("job"),);
        b.transition(name, take, (), |_: Lent<u32>| {})
            .waits_for_launch();
    }
    let gate = Gate::new();
    let held = gate.clone();
    let take = (TakeArc::new(jobs).named("job"),);
    b.transition("Mix", take, (), move |_: Lent<u32>| held.pass());
    charging(&mut b, false);
    let mut net = b.build().unwrap();
    net.set_thread_limit(1.try_into().unwrap());
    let look = move |net: &Net| Seen {
        listed: listed(net),
        longest: net.in_flight_summary().longest.map(|it| it.cancel_asked),
        next_due: net.next_due().is_some(),
        waits_for: match net.subnet(oven.id()).unwrap().waiting() {
            Some(Waiting::Thread(it)) => Some((it.holder.state, it.holder.cancel_asked)),
            _ => None,
        },
    };
    for name in ["Idle", "Hold", "Mix", "Charge"] {
        fire(&mut net, name);
    }
    gate.arrivals(1);
    let before = Seen {
        listed: says(&["Idle", "Hold", "Mix", "Charge"], false),
        longest: Some(false),
        next_due: true,
        waits_for: Some((HolderState::InFlight, false)),
    };
    assert_eq!(look(&net), before);
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let told = Arc::clone(&seen);
    net.observe(move |event, _, net| {
        if matches!(event, Event::Failed { .. }) {
            told.lock().unwrap().push(look(net));
        }
    });
    let ended = net.cancel_in_flight();
    assert_eq!(ended.len(), 4);
    let first = Seen {
        listed: says(&["Hold", "Mix", "Charge"], true),
        longest: Some(true),
        next_due: false,
        waits_for: Some((HolderState::InFlight, true)),
    };
    assert_eq!(seen.lock().unwrap()[0], first);
    assert!(ended.iter().all(|firing| !firing.cancel_asked()));
    gate.open();
}
