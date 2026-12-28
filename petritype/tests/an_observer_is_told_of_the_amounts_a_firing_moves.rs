//! What a firing moves at quantitative places is told on its own events,
//! `Reserved`, `Launched`, `Landed` and `Failed`: each amount with the level
//! of its place as that event left it.

use petritype::control::Value;
use petritype::{
    AmountDoes, AnyAmount, AnyLevel, Event, FiringAmount, Lent, Level, LevelBuilder, Net,
    NetBuilder, PlaceId, ReadArc, TakeArc, TransitionId,
};

use crate::support;
use support::gate::Gate;

struct Pouring {
    net: Net,
    vat: PlaceId,
    tank: PlaceId,
    pour: TransitionId,
}

/// `Pour` takes 2 from `Vat` (7), puts 5 into `Tank` (1, capacity 9) and 1
/// back.
fn pouring(fails: bool, waits: bool) -> Pouring {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 7);
    let tank = b.quantitative_place::<i64>("Tank");
    b.seed_amount(tank, 1);
    b.capacity(tank, 9);
    let mut pour = b.transition("Pour", (), (), move || {
        if fails {
            return Err(std::io::Error::other("the pump is blocked"));
        }
        Ok(())
    });
    pour.amount_arc(tank.put(5).named("mix"))
        .amount_arc(vat.take(2).named("syrup"))
        .amount_arc(vat.put(1).named("back"))
        .inline();
    if waits {
        pour.waits_for_launch();
    }
    let pour = pour.id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Pouring {
        net,
        vat: vat.id(),
        tank: tank.id(),
        pour,
    }
}

impl Pouring {
    /// The three amounts, takes first and then puts, each as declared, with
    /// these levels.
    fn amounts(&self, vat: LevelBuilder<i64>, tank: LevelBuilder<i64>) -> Vec<FiringAmount> {
        let (vat_level, tank_level) = (vat.build().unwrap(), tank.build().unwrap());
        let of = |arc: &str, place, does, amount, level| FiringAmount {
            arc: arc.to_owned(),
            place,
            does,
            amount: AnyAmount::Whole(amount),
            level: AnyLevel::Whole(level),
        };
        vec![
            of("syrup", self.vat, AmountDoes::Take, 2, vat_level),
            of("mix", self.tank, AmountDoes::Put, 5, tank_level),
            of("back", self.vat, AmountDoes::Put, 1, vat_level),
        ]
    }

    fn under_way(&self) -> Vec<FiringAmount> {
        self.amounts(Level::of(5).out(2), Level::of(1).coming(5).capacity(9))
    }

    fn told(&mut self) -> Vec<Event> {
        self.net.drain_events().collect()
    }
}

#[test]
fn a_launch_and_a_landing_tell_each_amount_with_the_level_they_leave() {
    let mut pouring = pouring(false, false);
    pouring.net.fire(pouring.pour).unwrap();
    let told = pouring.told();
    let [
        Event::Launched {
            tokens,
            amounts: launched,
            ..
        },
        Event::Landed {
            produced, amounts, ..
        },
    ] = &told[..]
    else {
        panic!("other events: {told:?}")
    };
    assert_eq!(tokens.as_deref(), Some(&[][..]));
    assert_eq!(*launched, pouring.under_way());
    assert!(produced.is_empty());
    let landed = pouring.amounts(Level::of(6), Level::of(6).capacity(9));
    assert_eq!(*amounts, landed);
}

#[test]
fn a_reservation_tells_them_and_its_launch_does_not_again() {
    let mut pouring = pouring(false, true);
    pouring.net.fire(pouring.pour).unwrap();
    pouring.net.launch(pouring.pour, Value::None).unwrap();
    let told = pouring.told();
    let [
        Event::Reserved {
            amounts: reserved, ..
        },
        Event::Launched {
            tokens,
            amounts: launched,
            ..
        },
        Event::Landed { amounts, .. },
    ] = &told[..]
    else {
        panic!("other events: {told:?}")
    };
    assert_eq!(*reserved, pouring.under_way());
    assert!(tokens.is_none() && launched.is_empty());
    assert_eq!(amounts.len(), 3);
}

#[test]
fn a_failure_tells_them_back() {
    for cancelled in [true, false] {
        let mut pouring = pouring(true, cancelled);
        pouring.net.fire(pouring.pour).unwrap();
        if cancelled {
            pouring.net.cancel(pouring.pour).unwrap();
        }
        let told = pouring.told();
        let [
            _,
            Event::Failed {
                put_back, amounts, ..
            },
        ] = &told[..]
        else {
            panic!("other events: {told:?}")
        };
        assert!(put_back.is_empty());
        let back = pouring.amounts(Level::of(7), Level::of(1).capacity(9));
        assert_eq!(*amounts, back);
    }
}

#[test]
fn a_firing_of_tokens_alone_tells_none() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    b.seed(inbox, [1]);
    let drop = b
        .transition(
            "Drop",
            (TakeArc::new(inbox).named("token"),),
            (),
            |_: Lent<u32>| (),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.fire(drop).unwrap();
    let told: Vec<Event> = net.drain_events().collect();
    assert!(matches!(
        &told[..],
        [Event::Launched { amounts, .. }, Event::Landed { amounts: landed, .. }]
            if amounts.is_empty() && landed.is_empty()
    ));
}

/// Reservations left in a net that an abandoned function keeps are told as
/// ended when the net around is about to be replaced, each with the level its
/// end would leave, one after another; the kept net itself does not change.
#[test]
fn a_firing_told_as_ended_in_a_kept_net_gives_its_amounts_back_in_the_telling() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 7);
    let sip = b
        .transition("Sip", (), (), || ())
        .amount_arc(vat.take(2).named("sip"))
        .waits_for_launch()
        .auto_concurrency(2)
        .id();
    let depot = b.build().unwrap();
    let mut b = NetBuilder::new();
    b.exposed();
    let depots = b.place_nested::<Net>("Depots");
    b.seed(depots, [depot]);
    let look = b
        .transition(
            "Look",
            (ReadArc::new(depots).named("depot"),),
            (),
            move |_: &Net| held.pass(),
        )
        .id();
    let mut net = b.build().unwrap();
    let (token, _) = net.tokens(depots.id()).next().unwrap();
    net.nested_scope(depots.id(), token, |nets| {
        for _ in 0..2 {
            nets[0].1.fire(sip).unwrap();
        }
    })
    .unwrap();
    net.fire(look).unwrap();
    net.cancel_in_flight();
    net.record_events(true);
    net.end_left();
    let told: Vec<_> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Nested { event, .. } => match *event {
                Event::Failed { amounts, .. } => Some(amounts[0].level),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let level = |level: LevelBuilder<i64>| AnyLevel::Whole(level.build().unwrap());
    assert_eq!(told, [level(Level::of(5).out(2)), level(Level::of(7))]);
    let (_, depot) = net.nested(depots.id(), token).unwrap()[0];
    assert_eq!(depot.level(vat), Level::of(3).out(4).build().unwrap());
    gate.open();
}

/// With serde an event has them as it has its tokens, and leaves them out
/// where there are none.
#[cfg(feature = "serde")]
#[test]
fn an_event_as_json_has_each_amount() {
    use petritype::serde_json::{json, to_value};

    let mut pouring = pouring(false, false);
    pouring.net.fire(pouring.pour).unwrap();
    let told = pouring.told();
    let landed = to_value(&told[1]).unwrap();
    let find = |value: &petritype::serde_json::Value| {
        let object = value.as_object().unwrap();
        let inner = object.values().find(|inner| inner.get("amounts").is_some());
        inner.unwrap_or(value)["amounts"][0].clone()
    };
    let level = json!({
        "amount": 6, "out": 0, "coming": 0, "minimum": 0, "capacity": null,
        "available": 6, "room": null, "reading": null, "absolute_tolerance": null,
        "relative_tolerance": null
    });
    assert_eq!(
        find(&landed),
        json!({"arc": "syrup", "place": 0, "does": "take", "amount": 2, "level": level})
    );
}
