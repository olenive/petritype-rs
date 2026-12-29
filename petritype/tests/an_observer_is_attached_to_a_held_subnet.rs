//! A subnet that a firing of the net around holds at a port is changed by nothing
//! from outside (`rules/nets-inside-nets.md` 5), and an observer, which changes
//! nothing, may be attached to it and taken off all the same, and to a subnet
//! inside it (`rules/from-outside.md` 8).

use std::sync::{Arc, Mutex};

use petritype::{
    Event, Inside, Lent, Net, NetBuilder, NetError, PlaceId, SubnetRef, TakeArc, TransitionId,
};

/// A house whose `Hall` is a port, with a subnet `Attic` whose `Trunk` is one.
fn house() -> (Net, PlaceId, SubnetRef) {
    let mut b = NetBuilder::new();
    b.exposed();
    let trunk = b.place::<u32>("Trunk");
    b.port(trunk);
    let attic = b.build().expect("an attic");
    let mut b = NetBuilder::new();
    b.exposed();
    let hall = b.place::<u32>("Hall");
    b.port(hall);
    let attic = b.subnet_place("Attic", attic);
    (b.build().expect("a house"), hall.id(), attic)
}

struct Street {
    net: Net,
    house: SubnetRef,
    hall: PlaceId,
    attic: SubnetRef,
    enter: TransitionId,
}

/// `Enter`, which waits for its launch, takes from `Step` and passes on into the
/// hall of the house.
fn street() -> Street {
    let (house, hall, attic) = house();
    let mut b = NetBuilder::new();
    b.exposed();
    let step = b.place::<u32>("Step");
    b.seed(step, [7]);
    let house = b.subnet_place("House", house);
    let door = b.port_of::<u32>(house, "Hall");
    let enter = b
        .transition(
            "Enter",
            (TakeArc::new(step).named("n"),),
            (door.named("n").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .waits_for_launch()
        .id();
    let net = b.build().expect("a street");
    Street {
        net,
        house,
        hall,
        attic,
        enter,
    }
}

type Told = Arc<Mutex<Vec<Event>>>;

#[test]
fn an_observer_is_attached_and_taken_off_while_a_firing_holds_the_subnet() {
    let Street {
        mut net,
        house,
        hall,
        attic,
        enter,
    } = street();
    let entering = net.fire(enter).unwrap().expect("reserved");
    let refused = net.subnet_scope(house.id(), |_| ()).unwrap_err();
    assert!(
        matches!(refused, NetError::SubnetHeld { .. }),
        "{refused:?}"
    );

    let told = Told::default();
    let log = Arc::clone(&told);
    let before = net.subnet(house.id()).unwrap().state_counter();
    let mut observers = net.subnet_observers(house.id()).unwrap();
    let kept = observers.observe(move |event, way, net| {
        assert!(way.is_empty() && net.place_named("Hall").is_some());
        log.lock().unwrap().push(event.clone());
    });
    let gone = observers.observe_with(|_, _, _| panic!("it was taken off"), Inside::No);
    assert!(observers.unobserve(gone));
    assert!(!observers.unobserve(gone), "it is off already");
    // A net inside a held one, too.
    let deeper = observers.subnet(attic.id()).unwrap().observe(|_, _, _| {});
    assert!(!observers.unobserve(deeper), "it is another net's");
    assert!(observers.subnet(attic.id()).unwrap().unobserve(deeper));
    let subnet = net.subnet(house.id()).unwrap();
    assert_eq!(subnet.state_counter(), before, "nothing changed there");
    assert_eq!(net.subnet_held_by(house.id()), Some(enter));

    net.launch(enter, petritype::control::Value::None).unwrap();
    net.catch_up().unwrap();
    assert!(entering.outcome().is_some());
    // What the firing put at the port is told in the street, whose change it is, and
    // what the subnet is given itself in the house.
    assert!(told.lock().unwrap().is_empty());
    let given = net.subnet_scope(house.id(), |house| {
        let hall = house.place_ref::<u32>("Hall").unwrap();
        house.put(hall, 8);
    });
    given.expect("it is held no more");
    let events = told.lock().unwrap().clone();
    assert!(
        matches!(events[..], [Event::Added { place, .. }] if place == hall),
        "{events:?}"
    );
    assert!(net.subnet_observers(house.id()).unwrap().unobserve(kept));
}

#[test]
fn a_place_that_is_no_subnet_place_has_no_subnet_to_observe() {
    let Street { mut net, .. } = street();
    let step = net.place_named("Step").unwrap();
    let refused = net.subnet_observers(step).err();
    assert!(
        matches!(&refused, Some(NetError::NotSubnet { name, .. }) if name == "Step"),
        "{refused:?}"
    );
    let none = net.subnet_observers(foreign()).err();
    assert!(
        matches!(none, Some(NetError::NoSuchPlace { .. })),
        "{none:?}"
    );
}

/// The id of a place of a larger net.
fn foreign() -> PlaceId {
    let mut b = NetBuilder::new();
    let places: Vec<_> = (0..9).map(|n| b.place::<u32>(format!("P{n}"))).collect();
    places[8].id()
}

/// How it is attached is kept: one that asks for no nets inside is told of none.
#[test]
fn an_observer_attached_for_its_own_net_is_not_told_of_the_nets_inside() {
    let Street {
        mut net,
        house,
        hall,
        attic,
        ..
    } = street();
    let [own, every] = [Told::default(), Told::default()];
    let mut observers = net.subnet_observers(house.id()).unwrap();
    for (told, inside) in [(&own, Inside::No), (&every, Inside::Yes)] {
        let log = Arc::clone(told);
        let tell = move |event: &Event, _: &[petritype::PathStep], _: &Net| {
            log.lock().unwrap().push(event.clone());
        };
        observers.observe_with(tell, inside);
    }
    net.subnet_scope(house.id(), |house| {
        house.put(house.place_ref::<u32>("Hall").unwrap(), 1);
        let put = |attic: &mut Net| {
            attic.put(attic.place_ref::<u32>("Trunk").unwrap(), 2);
        };
        house.subnet_scope(attic.id(), put).unwrap();
    })
    .unwrap();
    let own = own.lock().unwrap().clone();
    assert!(
        matches!(own[..], [Event::Added { place, .. }] if place == hall),
        "{own:?}"
    );
    assert_eq!(every.lock().unwrap().len(), 2);
}
