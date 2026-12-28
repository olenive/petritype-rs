//! What an observer is told of a write to a quantitative place:
//! `Event::AmountAdded` and `Event::AmountRemoved`, with the amount and the
//! place's level as the change left it. A set is what was present removed and
//! the number set added, told once both are done.

use std::sync::{Arc, Mutex};

use petritype::{AnyAmount, AnyLevel, Event, Level, Nested, Net, NetBuilder, PlaceId, QuantityRef};

struct Cellar {
    net: Net,
    keg: QuantityRef<f64>,
    till: QuantityRef<i64>,
    orders: PlaceId,
}

fn cellar() -> Cellar {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place("Keg");
    b.seed_amount(keg, 1.5);
    b.capacity(keg, 2.0);
    b.port(keg);
    let till = b.quantitative_place("Till");
    b.seed_amount(till, 20);
    let orders = b.place::<String>("Orders");
    b.seed(orders, ["ale".to_owned()]);
    b.exposed();
    let mut net = b.build().expect("a cellar");
    net.record_events(true);
    Cellar {
        net,
        keg,
        till,
        orders: orders.id(),
    }
}

fn told(net: &mut Net) -> Vec<Event> {
    net.drain_events().collect()
}

fn whole(amount: i64) -> AnyLevel {
    AnyLevel::Whole(Level::of(amount).build().expect("a level"))
}

fn keg_at(amount: f64) -> AnyLevel {
    let level = Level::of(amount).capacity(2.0).build();
    AnyLevel::Real(level.expect("a level"))
}

fn added(place: PlaceId, amount: AnyAmount, level: AnyLevel) -> Event {
    Event::AmountAdded {
        place,
        amount,
        level,
    }
}

fn removed(place: PlaceId, amount: AnyAmount, level: AnyLevel) -> Event {
    Event::AmountRemoved {
        place,
        amount,
        level,
    }
}

#[test]
fn an_amount_added_and_one_removed_are_told_with_the_level_they_left() {
    let Cellar {
        mut net, keg, till, ..
    } = cellar();
    net.add_amount(keg, 0.25).expect("room");
    net.remove_amount(till, 5).expect("there");
    assert_eq!(net.state_counter(), 2);
    assert_eq!(
        told(&mut net),
        [
            added(keg.id(), AnyAmount::Real(0.25), keg_at(1.75)),
            removed(till.id(), AnyAmount::Whole(5), whole(15)),
        ]
    );
}

#[test]
fn a_set_is_what_was_present_removed_and_the_number_added() {
    let Cellar { mut net, till, .. } = cellar();
    let mut before = 20;
    for number in [8, 0, 0, 3] {
        net.set_amount(till, number).expect("within the limits");
        assert_eq!(
            told(&mut net),
            [
                removed(till.id(), AnyAmount::Whole(before), whole(number)),
                added(till.id(), AnyAmount::Whole(number), whole(number)),
            ]
        );
        before = number;
    }
}

#[test]
fn the_number_told_of_a_set_is_the_one_the_place_keeps() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place("Vat");
    b.capacity(vat, 2.0);
    b.absolute_tolerance(vat, 0.1);
    b.port(vat);
    let mut net = b.build().expect("a net");
    net.record_events(true);
    net.set_amount(vat, 2.05).expect("within the tolerance");
    let amounts: Vec<AnyAmount> = told(&mut net)
        .into_iter()
        .map(|event| match event {
            Event::AmountAdded { amount, .. } | Event::AmountRemoved { amount, .. } => amount,
            other => panic!("another event: {other:?}"),
        })
        .collect();
    assert_eq!(amounts, [0.0, 2.0].map(AnyAmount::Real));
}

#[test]
fn an_observer_called_within_the_write_finds_the_net_changed_whole() {
    let Cellar { mut net, till, .. } = cellar();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    net.observe(move |event, _, net| {
        let (Event::AmountAdded { level, .. } | Event::AmountRemoved { level, .. }) = event else {
            panic!("another event: {event:?}");
        };
        let now = AnyLevel::Whole(net.level(till));
        log.lock().expect("no panic").push(*level == now);
    });
    net.set_amount(till, 8).expect("within the limits");
    assert_eq!(*seen.lock().expect("no panic"), [true, true]);
}

#[test]
fn a_write_in_a_subnet_is_lifted_as_any_event_of_the_subnet() {
    let Cellar {
        net: inner, till, ..
    } = cellar();
    let nested = inner.id();
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Cellar", inner);
    b.exposed();
    let mut net = b.build().expect("a tavern");
    net.record_events(true);
    net.subnet_scope(place.id(), |cellar| cellar.add_amount(till, 1))
        .expect("nothing holds it")
        .expect("room");
    assert_eq!(
        told(&mut net),
        [Event::Subnet {
            place: place.id(),
            nested_id: nested,
            event: Box::new(added(till.id(), AnyAmount::Whole(1), whole(21))),
        }]
    );
    assert_eq!(net.state_counter(), 1);
}

/// One told of before and changed since unseen says `Resynced`.
#[test]
fn a_net_that_arrives_tells_what_is_present_at_each_quantitative_place() {
    let Cellar {
        net: mut inner,
        keg,
        till,
        orders,
    } = cellar();
    inner.record_events(false);
    let mut b = NetBuilder::new();
    let cellars = b.place_nested::<Net>("Cellars");
    b.exposed();
    let mut net = b.build().expect("a street");
    net.record_events(true);

    inner.add_amount(keg, 0.25).expect("room");
    let ale = inner.tokens(orders).next().expect("an order").0;
    let token = net.put(cellars, inner);
    let inside = |event: Event| match event {
        Event::Nested { event, .. } => *event,
        other => panic!("another event: {other:?}"),
    };
    let mut events = told(&mut net);
    assert!(matches!(events.remove(0), Event::Added { .. }));
    let events: Vec<Event> = events.into_iter().map(inside).collect();
    assert_eq!(
        events,
        [
            added(keg.id(), AnyAmount::Real(1.75), keg_at(1.75)),
            added(till.id(), AnyAmount::Whole(20), whole(20)),
            Event::Added {
                place: orders,
                token: ale,
                firing: None
            },
        ]
    );

    let mut inner = net.take(cellars, 1).pop().expect("the cellar");
    assert_eq!(
        net.token::<Net>(cellars.id(), token)
            .map(Nested::nets)
            .map(|n| n.len()),
        None
    );
    inner.remove_amount(till, 1).expect("there");
    told(&mut net);
    net.put(cellars, inner);
    let events: Vec<Event> = told(&mut net).into_iter().skip(1).map(inside).collect();
    assert_eq!(events, [Event::Resynced]);
}

#[cfg(feature = "serde")]
#[test]
fn it_is_written_as_the_number_and_the_figures_of_the_level() {
    use petritype::serde_json::{json, to_value};

    let Cellar {
        mut net, keg, till, ..
    } = cellar();
    net.add_amount(keg, 0.25).expect("room");
    net.remove_amount(till, 5).expect("there");
    let [first, second] = &told(&mut net)[..] else {
        panic!("two events")
    };
    assert_eq!(
        to_value(first).expect("a form"),
        json!({
            "event": "amount_added", "place": keg.id().index(), "amount": 0.25,
            "level": {
                "amount": 1.75, "out": 0.0, "coming": 0.0, "minimum": 0.0, "capacity": 2.0,
                "available": 1.75, "room": 0.25, "reading": null, "absolute_tolerance": 0.0,
                "relative_tolerance": 1e-9,
            },
        })
    );
    let second = to_value(second).expect("a form");
    assert_eq!(
        (&second["event"], &second["amount"]),
        (&json!("amount_removed"), &json!(5))
    );
}
