//! From any net, a net of its tree is found by its id at any depth, wherever
//! its token is now, and one that a firing holds is read too
//! ([`Net::net_in_tree`]); and the program reaches into a net by its id as it
//! would level by level, [`Net::net_in_tree_scope`] refusing what
//! `Net::nested_scope` and `Net::subnet_scope` refuse on that way.
//!
//! A town has vans in its places `Yard` and `Road`, which `Drive` moves, and a
//! subnet at `Depot`, whose port `Dock` holds vans too. Each van has a cabin at
//! `Cabins`, where `Scan` works through the parcels.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use petritype::{
    Event, Lent, Nested, Net, NetBuilder, NetError, NetId, PathStep, PlaceId, ReadArc, Reservation,
    TakeArc, TokenId,
};

use crate::support;
use support::van::{Held, WAYS, Way, still};

/// The parcels waiting in a cabin, scanned one at a time.
fn cabin(parcels: u32) -> Net {
    let mut b = still();
    let parcel = b.place::<u32>("Parcels");
    let scanned = b.place::<u32>("Scanned");
    b.port(parcel);
    b.seed(parcel, 0..parcels);
    b.transition(
        "Scan",
        (TakeArc::new(parcel).named("parcel"),),
        (scanned.named("scanned").passing_on("parcel"),),
        |parcel: Lent<u32>| (parcel.pass_on(),),
    )
    .inline();
    b.build().unwrap()
}

/// A van with one cabin. `Inspect` reads the cabin, waiting for its launch.
fn van(parcels: u32) -> Net {
    let mut b = still();
    let cabins = b.place_nested::<Net>("Cabins");
    b.autonomous(cabins, false);
    b.seed(cabins, [cabin(parcels)]);
    b.transition(
        "Inspect",
        (ReadArc::new(cabins).named("cabin"),),
        (),
        |_: &Net| (),
    )
    .inline()
    .waits_for_launch();
    b.build().unwrap()
}

/// `Dock` holds one van; `Service`, of the depot's own, reads it.
fn depot() -> Net {
    let mut b = still();
    let dock = b.place_nested::<Net>("Dock");
    b.autonomous(dock, false);
    b.port(dock);
    b.seed(dock, [van(2)]);
    b.transition(
        "Service",
        (ReadArc::new(dock).named("van"),),
        (),
        |_: &Net| (),
    )
    .inline()
    .waits_for_launch();
    b.build().unwrap()
}

/// The town, `Drive` under way as `drive` has it once it is fired. `Watch`
/// reads a van of the yard and `Collect` takes the one at the depot's dock.
fn town(drive: &Held) -> Net {
    let mut b = still();
    let yard = b.place_nested::<Net>("Yard");
    let road = b.place_nested::<Net>("Road");
    for place in [yard, road] {
        b.autonomous(place, false);
    }
    b.seed(yard, [van(3)]);
    let depot = b.subnet_place("Depot", depot());
    b.autonomous(depot, false);
    let dock = b.port_of::<Net>(depot, "Dock");
    let held = drive.clone();
    drive.declare(b.transition(
        "Drive",
        (TakeArc::new(yard).named("van"),),
        (road.named("driven").passing_on("van"),),
        move |van: Lent<Net>| held.pass().map(|()| (van.pass_on(),)),
    ));
    b.transition(
        "Watch",
        (ReadArc::new(yard).named("van"),),
        (),
        |_: &Net| (),
    )
    .inline()
    .waits_for_launch();
    b.transition(
        "Collect",
        (TakeArc::new(dock).named("van"),),
        (),
        |_: Lent<Net>| (),
    )
    .inline()
    .waits_for_launch();
    b.build().unwrap()
}

/// A town where nothing holds what `Drive` moves for longer than its call.
fn quiet_town() -> Net {
    town(&Held::new(Way::Reserved))
}

fn place(net: &Net, name: &str) -> PlaceId {
    net.place_named(name).expect("declared")
}

/// The one net of the oldest token in the place `name` of `net`.
fn oldest<'a>(net: &'a Net, name: &str) -> (TokenId, &'a Net) {
    let place = place(net, name);
    let (token, _) = net.tokens(place).next().expect("a token");
    (
        token,
        net.nested(place, token).expect("a nested place")[0].1,
    )
}

/// The way through the token `token` of the place `name` of `net` to its net.
fn through(net: &Net, name: &str, token: TokenId) -> PathStep {
    PathStep::Token {
        place: place(net, name),
        token,
        net: String::new(),
    }
}

/// The van in the yard of `town` and its cabin, each with its token and id.
fn van_and_cabin(town: &Net) -> ((TokenId, NetId), (TokenId, NetId)) {
    let (van_token, van) = oldest(town, "Yard");
    let (cabin_token, cabin) = oldest(van, "Cabins");
    ((van_token, van.id()), (cabin_token, cabin.id()))
}

fn reserve(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).expect("declared");
    let firing = net.fire(transition).expect("fires").expect("named");
    assert!(firing.is_reserved());
}

fn cancel(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).expect("declared");
    net.cancel(Reservation::Oldest(transition))
        .expect("cancelled");
}

fn parcels(net: &Net) -> usize {
    net.count(place(net, "Parcels"))
}

/// The refusal of a scope that must not be opened.
fn refused(net: &mut Net, id: NetId) -> NetError {
    net.net_in_tree_scope(id, |_| panic!("the scope is refused"))
        .expect_err("refused")
}

/// `one` is the same refusal as `other`, field by field and in its words.
fn assert_same(one: &NetError, other: &NetError) {
    assert_eq!(format!("{one:?}"), format!("{other:?}"));
    assert_eq!(one.to_string(), other.to_string());
}

/// The town hears that a cabin scanned a parcel, `Drive` moves the van the
/// cabin is in, and the program then reads the cabin and puts a parcel there
/// by the id it heard.
#[test]
fn an_event_s_net_is_found_after_its_token_has_moved() {
    let mut town = quiet_town();
    let ((van_token, van), (cabin_token, cabin)) = van_and_cabin(&town);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let told = Arc::clone(&heard);
    town.observe(move |event, way, net| {
        if matches!(event, Event::Landed { .. }) && !way.is_empty() {
            told.lock().unwrap().push((net.id(), way.to_vec()));
        }
    });
    town.net_in_tree_scope(cabin, |cabin| {
        let scan = cabin.transition_named("Scan").unwrap();
        cabin.fire(scan).unwrap().expect("named");
    })
    .expect("nothing holds it");
    let (id, told_at) = heard.lock().unwrap().pop().expect("the scan was told");
    assert_eq!(id, cabin);
    let in_van = |town: &Net, name: &str| {
        let (_, van) = oldest(town, name);
        vec![
            through(town, name, van_token),
            through(van, "Cabins", cabin_token),
        ]
    };
    assert_eq!(told_at, in_van(&town, "Yard"));

    reserve(&mut town, "Drive");
    let drive = town.transition_named("Drive").unwrap();
    town.launch(drive, petritype::control::Value::None).unwrap();
    assert_eq!(
        town.count(place(&town, "Yard")),
        0,
        "the van has left the yard"
    );

    let found = town.net_in_tree(id).expect("it is on the road");
    assert_eq!((found.net.id(), parcels(found.net)), (cabin, 2));
    assert_eq!(found.path, in_van(&town, "Road"));
    assert_eq!(found.nested_ids, [van, cabin]);
    assert!(!found.held_by_firing);

    town.record_events(true);
    let put = town
        .net_in_tree_scope(id, |cabin| {
            let parcel = cabin.place_ref::<u32>("Parcels").unwrap();
            cabin.put(parcel, 9)
        })
        .expect("nothing holds it");
    let parcel_place = place(town.net_in_tree(id).unwrap().net, "Parcels");
    let (road, cabins) = (
        place(&town, "Road"),
        place(oldest(&town, "Road").1, "Cabins"),
    );
    let wrapped = |place, token, nested_id, event| Event::Nested {
        place,
        token,
        net: String::new(),
        nested_id,
        event: Box::new(event),
    };
    let added = Event::Added {
        place: parcel_place,
        token: put,
        firing: None,
    };
    assert_eq!(
        town.drain_events().collect::<Vec<_>>(),
        [wrapped(
            road,
            van_token,
            van,
            wrapped(cabins, cabin_token, cabin, added)
        )]
    );
}

/// `Drive` has the van, reserved, in flight or between tries: the van and its
/// cabin are read where they were taken from, and no scope lends them until the
/// firing has ended.
#[test]
fn a_net_in_a_token_that_a_firing_took_is_read_and_not_lent() {
    for way in WAYS {
        let drive = Held::new(way);
        let mut town = town(&drive);
        let ((van_token, van), (cabin_token, cabin)) = van_and_cabin(&town);
        let yard = through(&town, "Yard", van_token);
        let inside = through(oldest(&town, "Yard").1, "Cabins", cabin_token);
        let firing = drive.begin(&mut town, "Drive");
        assert_eq!(town.count(place(&town, "Yard")), 0, "{way:?}: it is taken");

        let found = town.net_in_tree(van).expect("the van is in the tree");
        assert_eq!(found.net.id(), van, "{way:?}");
        assert_eq!(
            (&found.path[..], &found.nested_ids[..]),
            (&[yard.clone()][..], &[van][..])
        );
        assert!(found.held_by_firing, "{way:?}");
        let found = town.net_in_tree(cabin).expect("and so is its cabin");
        assert_eq!((found.net.id(), parcels(found.net)), (cabin, 3), "{way:?}");
        assert_eq!(found.path, [yard, inside], "{way:?}");
        assert_eq!(found.nested_ids, [van, cabin], "{way:?}");
        assert!(found.held_by_firing, "{way:?}");

        let by_place = place(&town, "Yard");
        let walked = town.nested_scope(by_place, van_token, |_| ()).unwrap_err();
        assert!(matches!(walked, NetError::NoSuchToken { .. }), "{way:?}");
        for id in [van, cabin] {
            assert_same(&refused(&mut town, id), &walked);
        }

        if way == Way::InFlight {
            drive.arrived();
        }
        drive.end(&mut town, |net, act| act(net), &firing);
        let found = town.net_in_tree(cabin).expect("it has landed on the road");
        assert_eq!(found.path[0], through(&town, "Road", van_token), "{way:?}");
        assert!(!found.held_by_firing, "{way:?}");
        town.net_in_tree_scope(cabin, |cabin| assert_eq!(parcels(cabin), 3))
            .expect("nothing holds it");
    }
}

/// `Watch` reads the van: it is in its place, and no scope lends it, nor the
/// cabin inside it.
#[test]
fn a_net_in_a_token_that_a_firing_reads_is_not_lent() {
    let mut town = quiet_town();
    let ((van_token, van), (_, cabin)) = van_and_cabin(&town);
    reserve(&mut town, "Watch");
    let yard = place(&town, "Yard");
    let walked = town.nested_scope(yard, van_token, |_| ()).unwrap_err();
    assert!(matches!(walked, NetError::BeingRead { .. }));
    for id in [van, cabin] {
        assert!(town.net_in_tree(id).expect("in its place").held_by_firing);
        assert_same(&refused(&mut town, id), &walked);
    }
    cancel(&mut town, "Watch");
    assert!(
        !town
            .net_in_tree(cabin)
            .expect("in its place")
            .held_by_firing
    );
    town.net_in_tree_scope(cabin, |_| ()).expect("let go");
}

/// The depot is a subnet, and the van at its dock is in its port: both are found
/// by way of the subnet place. While `Collect` has the van, the depot itself is
/// held still and is read.
#[test]
fn a_subnet_and_a_net_in_its_port_are_found() {
    let mut town = quiet_town();
    let at = place(&town, "Depot");
    let depot = town.subnet(at).unwrap();
    let (van_token, van) = oldest(depot, "Dock");
    let (depot_id, van) = (depot.id(), van.id());
    let step = PathStep::Subnet { place: at };
    let to_van = [step.clone(), through(depot, "Dock", van_token)];
    let look = |town: &Net, held: bool| {
        let found = town.net_in_tree(depot_id).expect("a subnet stays");
        assert_eq!(found.net.id(), depot_id);
        assert_eq!(found.path, std::slice::from_ref(&step));
        assert_eq!(found.nested_ids, [depot_id]);
        assert_eq!(found.held_by_firing, held);
        let found = town.net_in_tree(van).expect("in the port or taken from it");
        assert_eq!((found.net.id(), &found.path[..]), (van, &to_van[..]));
        assert_eq!(found.nested_ids, [depot_id, van]);
        assert_eq!(found.held_by_firing, held);
    };
    look(&town, false);
    for id in [depot_id, van] {
        let given = town.net_in_tree_scope(id, |net| net.id());
        assert_eq!(given.expect("nothing holds it"), id);
    }

    reserve(&mut town, "Collect");
    look(&town, true);
    let walked = town.subnet_scope(at, |_| ()).unwrap_err();
    assert!(matches!(walked, NetError::SubnetHeld { .. }));
    for id in [depot_id, van] {
        assert_same(&refused(&mut town, id), &walked);
    }
    cancel(&mut town, "Collect");
    look(&town, false);
}

/// `Collect` holds the depot still, and `Service`, inside it, reads the van. A
/// walk is refused at the depot, which it comes to first; once `Collect` has let
/// go, at the van.
#[test]
fn a_scope_that_two_levels_refuse_is_refused_at_the_first() {
    let mut town = {
        let mut b = still();
        let depot = b.subnet_place("Depot", depot());
        b.autonomous(depot, false);
        let dock = b.port_of::<Net>(depot, "Dock");
        b.transition("Look", (ReadArc::new(dock).named("van"),), (), |_: &Net| ())
            .inline()
            .waits_for_launch();
        b.build().unwrap()
    };
    let at = place(&town, "Depot");
    let (van_token, van) = oldest(town.subnet(at).unwrap(), "Dock");
    let van = van.id();
    town.subnet_scope(at, |depot| reserve(depot, "Service"))
        .unwrap();
    reserve(&mut town, "Look");

    let depot_refuses = town.subnet_scope(at, |_| ()).unwrap_err();
    assert!(matches!(depot_refuses, NetError::SubnetHeld { .. }));
    assert_same(&refused(&mut town, van), &depot_refuses);

    cancel(&mut town, "Look");
    let van_refuses = town
        .subnet_scope(at, |depot| {
            let dock = place(depot, "Dock");
            depot.nested_scope(dock, van_token, |_| ()).unwrap_err()
        })
        .expect("nothing holds the depot");
    assert!(matches!(van_refuses, NetError::BeingRead { .. }));
    assert_same(&refused(&mut town, van), &van_refuses);
}

/// The van's own `Inspect` reads the cabin: the van is lent, the cabin is not.
#[test]
fn a_firing_inside_holds_what_it_reads_and_not_its_own_net() {
    let mut town = quiet_town();
    let ((_, van), (_, cabin)) = van_and_cabin(&town);
    town.net_in_tree_scope(van, |van| reserve(van, "Inspect"))
        .expect("nothing holds the van");
    assert!(!town.net_in_tree(van).unwrap().held_by_firing);
    assert!(town.net_in_tree(cabin).unwrap().held_by_firing);
    let refusal = refused(&mut town, cabin);
    assert!(matches!(refusal, NetError::BeingRead { .. }), "{refusal}");
}

/// A net of another tree, one that left with its token, and one around the net
/// asked are in no place of the tree.
#[test]
fn a_net_of_no_place_of_the_tree_is_not_found() {
    let mut town = quiet_town();
    let elsewhere = quiet_town();
    let ((_, van), (_, cabin)) = van_and_cabin(&town);
    let other = van_and_cabin(&elsewhere).1.1;
    let around = town.id();
    town.net_in_tree_scope(van, |van| {
        assert!(van.net_in_tree(around).is_none());
        assert!(van.net_in_tree(cabin).is_some());
    })
    .expect("nothing holds it");
    let yard = town.place_ref::<Net>("Yard").unwrap();
    let left = town.take(yard, 1).pop().expect("in the yard");
    for id in [other, elsewhere.id(), van, cabin] {
        assert!(town.net_in_tree(id).is_none());
        let refusal = refused(&mut town, id);
        assert!(matches!(refusal, NetError::NoSuchNet { net } if net == id));
        assert_eq!(
            refusal.to_string(),
            format!("no such net: neither this net nor a net inside it has the id {id:?}")
        );
        assert_eq!(
            refusal.message_naming(None, None),
            "no such net: neither this net nor a net inside it has the id given"
        );
    }
    assert!(left.net_in_tree(cabin).is_some(), "it went with its van");
}

/// A token whose `nets_mut` keeps back a net that its `nets` tells of, which its
/// type must not do: a scope of a net inside that one names the net asked for.
#[test]
fn a_scope_through_a_net_that_its_token_keeps_back_is_refused() {
    #[derive(Debug)]
    struct Locked(Net);
    impl Nested for Locked {
        fn nets(&self) -> Vec<(&str, &Net)> {
            vec![("van", &self.0)]
        }
        fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
            Vec::new()
        }
    }
    let mut b = still();
    let garage = b.place_nested::<Locked>("Garage");
    b.seed(garage, [Locked(van(1))]);
    let mut town = b.build().unwrap();
    let (_, van) = oldest(&town, "Garage");
    let cabin = oldest(van, "Cabins").1.id();
    assert!(town.net_in_tree(cabin).is_some());
    let refusal = refused(&mut town, cabin);
    assert!(
        matches!(refusal, NetError::NoSuchNet { net } if net == cabin),
        "{refusal}"
    );
}

/// The way to the net asked is empty, and a scope of it is a call on it.
#[test]
fn the_net_asked_is_in_its_own_tree() {
    let mut town = quiet_town();
    let id = town.id();
    reserve(&mut town, "Watch");
    let found = town.net_in_tree(id).expect("itself");
    assert!(std::ptr::eq(found.net, &raw const town));
    assert!(found.path.is_empty() && found.nested_ids.is_empty());
    assert!(!found.held_by_firing, "its own firings do not hold it");
    let yard = town.place_ref::<Net>("Yard").unwrap();
    town.net_in_tree_scope(id, |town| town.put(yard, van(0)))
        .expect("nothing is refused");
    assert_eq!(town.count(yard.id()), 2);
}

/// An encapsulated town shields what is inside it from a scope by id as from
/// one level by level, and the shield is gone once the scope has ended, the
/// closure panicking too, whose events are kept.
#[test]
fn a_scope_by_id_leaves_the_nets_around_as_a_walk_does() {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.port(yard);
    b.key(yard, "waiting", |van: &Net| {
        i64::try_from(parcels(oldest(van, "Cabins").1)).unwrap()
    });
    b.seed(yard, [van(1)]);
    let mut town = b.build().unwrap();
    let ((van_token, _), (_, cabin)) = van_and_cabin(&town);
    let write = |cabin: &mut Net| {
        let parcel = cabin.place_ref::<u32>("Parcels").unwrap();
        cabin
            .try_put(parcel, 7)
            .map_err(|refused| refused.to_string())
    };
    let walked = town
        .nested_scope(yard.id(), van_token, |vans| {
            let van = &mut *vans[0].1;
            let (cabin, _) = oldest(van, "Cabins");
            let cabins = place(van, "Cabins");
            van.nested_scope(cabins, cabin, |cabins| write(cabins[0].1))
                .unwrap()
        })
        .unwrap();
    let by_id = town.net_in_tree_scope(cabin, write).unwrap();
    assert_eq!(by_id, walked);
    assert!(by_id.unwrap_err().contains("encapsulated"));

    town.record_events(true);
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        town.net_in_tree_scope(cabin, |cabin| {
            let scan = cabin.transition_named("Scan").unwrap();
            cabin.fire(scan).unwrap();
            panic!("the reader broke");
        })
    }));
    assert_eq!(
        panicked.unwrap_err().downcast_ref::<&str>(),
        Some(&"the reader broke")
    );
    assert_eq!(town.drain_events().count(), 2, "launched and landed");
    let keys = town.keys(yard.id(), van_token).unwrap();
    assert_eq!(keys.get("waiting"), Some(&0_i64.into()), "worked out again");
    let mut van = town.take(yard, 1).pop().unwrap();
    van.net_in_tree_scope(cabin, write)
        .unwrap()
        .expect("no shield is left on it");
}

/// A van that a firing of the town took or reads is asked itself, as a search
/// gave it: it cannot see that firing, which the town tells.
#[test]
fn a_held_net_that_is_asked_itself_does_not_say_that_it_is_held() {
    for holds in ["Drive", "Watch"] {
        let mut town = quiet_town();
        let ((_, van), (_, cabin)) = van_and_cabin(&town);
        reserve(&mut town, holds);
        for id in [van, cabin] {
            let of_the_town = town.net_in_tree(id).expect("inside the town");
            assert!(of_the_town.held_by_firing, "{holds}");
            let van = town.net_in_tree(van).expect("inside the town").net;
            let of_the_van = van.net_in_tree(id).expect("the van or its cabin");
            assert!(!of_the_van.held_by_firing, "{holds}");
        }
    }
}
