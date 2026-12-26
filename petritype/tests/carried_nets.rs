//! A token that carries a net, taken by a transition function
//! (`dev-docs/API_MODEL.md`, "Firing"; DESIGN §6.9): the function reads the
//! net and writes at the ports its arc reaches through a `CarriedNet`, and
//! its writes land with its firing, checked with its outputs, all or
//! nothing; a token the firing took, a net included, is moved into a port
//! whose reach passes on its arc; a carrier's own data changes by a new
//! token that carries its nets on, built round stand-ins; and the net fires
//! on its own turn, never while its token is lent.

use petritype::{
    Event, FailureKind, FiringFailed, KeyRefused, Lent, Nested, Net, NetBuilder, NetError, NetId,
    Out, PassOn, PassOnFault, PassOnRefused, PlaceRef, Reach, TakeArc, TokenId, TransitionId,
};

use crate::support;
use support::Waiting;
use support::gate::Gate;

/// The error a failing transition function returns.
#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("broken")
    }
}

impl std::error::Error for Broken {}

/// The ids in a place, in order.
fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

/// The strings in a place of `net` by name, in order, with their ids.
fn strings(net: &Net, name: &str) -> Vec<(TokenId, String)> {
    let place = net.place_named(name).expect("a place");
    net.tokens(place)
        .map(|(id, value)| (id, value.downcast_ref::<String>().unwrap().clone()))
        .collect()
}

/// The one net in a place of nets, by name.
fn the_net<'a>(net: &'a Net, name: &str) -> &'a Net {
    let place = net.place_named(name).expect("a place");
    let (token, _) = net.tokens(place).next().expect("one net");
    net.token::<Net>(place, token).expect("a net")
}

/// The firing failure a fire ended with.
fn failure(error: NetError) -> FiringFailed {
    match error {
        NetError::FiringFailed(failed) => failed,
        other => panic!("a failed firing, not {other:?}"),
    }
}

/// A garage: `Bay`, of strings, holding `"old car"` and keyed by its
/// plate, which a `"wreck"` has none of; `Lot`, of nets; and `Office`,
/// which is no port. Encapsulated.
fn garage() -> Net {
    let mut b = NetBuilder::new();
    let bay = b.place::<String>("Bay");
    let lot = b.place_nested::<Net>("Lot");
    let office = b.place::<String>("Office");
    b.key(bay, "plate", |car: &String| {
        assert_ne!(car, "wreck", "a wreck has no plate");
        car.clone()
    });
    b.port(bay);
    b.port(lot);
    b.seed(bay, ["old car".to_owned()]);
    let _ = office;
    b.build().unwrap()
}

/// A bus: `Seat`, of strings, its port.
fn bus() -> Net {
    let mut b = NetBuilder::new();
    let seat = b.place::<String>("Seat");
    b.port(seat);
    b.build().unwrap()
}

/// What a town's `Work` does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Work {
    /// Puts `"new car"` into the bay and removes the old one, and tells in
    /// `Done` what it saw.
    Swap,
    /// Moves the car in from the street, and the bus, with a passenger put
    /// on it, into the lot.
    Park,
    /// One write, then a failure.
    Fails(Write, Failure),
    /// Puts `"new car"` into the bay and sends `"wreck"` to `Done`, whose
    /// key refuses it.
    BadOutput,
    /// Sends `"fine"` to `Done` and puts a `"wreck"` into the bay, whose
    /// key refuses it.
    BadWrite,
    /// Sends `"fine"` to `Done` and puts a note into the office, which the
    /// arc does not reach.
    Refused,
    /// Removes the old car twice, dropping the refusal.
    RemoveTwice,
    /// Puts a stand-in into the lot.
    StandIn,
}

/// One write of [`Work::Fails`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum Write {
    Put,
    Remove,
    MoveLoan,
    MoveNet,
}

/// How a [`Work::Fails`] transition function fails.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Failure {
    Err,
    Panic,
}

/// The places of a town.
#[derive(Clone, Copy)]
struct Town {
    street: PlaceRef<String>,
    depot: PlaceRef<Net>,
    garages: PlaceRef<Net>,
    done: PlaceRef<String>,
    work: TransitionId,
}

/// A town: `Street` holding `"a car"`, `Depot` holding a bus, `Garages`
/// holding a garage, `Done`, keyed so that it refuses a `"wreck"`, and
/// `Work`, which takes the three, the bus reaching `Seat` and the garage
/// `Bay` and `Lot`, passing on there the car and the bus where `work` moves
/// them in, and does `work`. What it does not move it passes back.
fn town(work: Work) -> (Net, Town) {
    let mut b = NetBuilder::new();
    let street = b.place::<String>("Street");
    let depot = b.place_nested::<Net>("Depot");
    let garages = b.place_nested::<Net>("Garages");
    let done = b.place::<String>("Done");
    b.key(done, "word", |word: &String| {
        assert_ne!(word, "wreck", "no wrecks here");
        word.clone()
    });
    b.seed(street, ["a car".to_owned()]);
    b.seed(depot, [bus()]);
    b.seed(garages, [garage()]);
    type Back = (
        Option<PassOn<String>>,
        Option<PassOn<Net>>,
        PassOn<Net>,
        Vec<String>,
    );
    // A token the firing took is moved only into a place whose reach passes
    // on its arc, and a new token only into one whose reach does not; a
    // token is removed only from a place whose reach states a removal.
    let (to_bay, to_lot) = match work {
        Work::Park => (
            Reach::new("Bay").passing_on("car"),
            Reach::new("Lot").passing_on("bus"),
        ),
        Work::Fails(Write::MoveLoan, _) => (Reach::new("Bay").passing_on("car"), "Lot".into()),
        Work::Fails(Write::MoveNet, _) => ("Bay".into(), Reach::new("Lot").passing_on("bus")),
        _ => (
            Reach::new("Bay").at_most_any().removes_at_most_any(),
            "Lot".into(),
        ),
    };
    let id = b
        .transition(
            "Work",
            (
                TakeArc::new(street).named("car"),
                TakeArc::new(depot).reaching(["Seat"]).named("bus"),
                TakeArc::new(garages)
                    .reaching([to_bay, to_lot])
                    .named("garage"),
            ),
            (
                street.named("street").passing_on("car").at_least(0),
                depot.named("depot").passing_on("bus").at_least(0),
                garages.named("garages").passing_on("garage"),
                done.named("done").at_most_any(),
            ),
            move |car: Lent<String>, bus: Lent<Net>, garage: Lent<Net>| -> Result<Back, NetError> {
                let bay = garage.place_ref::<String>("Bay").unwrap();
                let lot = garage.place_ref::<Net>("Lot").unwrap();
                let (old, _) = garage.tokens(bay.id()).next().unwrap();
                let mut done = Vec::new();
                let mut car = Some(car);
                let mut bus = Some(bus);
                match work {
                    Work::Swap => {
                        let inside = garage.net();
                        let before = inside.count(bay.id());
                        inside.put(bay, "new car".to_owned())?;
                        let removed = inside.remove(bay, old)?.clone();
                        let after = inside.count(bay.id());
                        let still = inside.token::<String>(bay.id(), old).cloned();
                        done = vec![before.to_string(), after.to_string(), removed];
                        done.extend(still);
                    }
                    Work::Park => {
                        let seat = bus.as_ref().unwrap().place_ref::<String>("Seat").unwrap();
                        bus.as_ref().unwrap().net().put(seat, "Ada".to_owned())?;
                        garage.net().put_lent(bay, car.take().unwrap())?;
                        garage.net().put_lent(lot, bus.take().unwrap())?;
                    }
                    Work::Fails(write, failure) => {
                        match write {
                            Write::Put => garage.net().put(bay, "new car".to_owned())?,
                            Write::Remove => drop(garage.net().remove(bay, old)?),
                            Write::MoveLoan => garage.net().put_lent(bay, car.take().unwrap())?,
                            Write::MoveNet => garage.net().put_lent(lot, bus.take().unwrap())?,
                        }
                        match failure {
                            Failure::Err => {
                                return Err(NetError::NoSuchPlace { place: bay.id() });
                            }
                            Failure::Panic => panic!("the function broke"),
                        }
                    }
                    Work::BadOutput => {
                        garage.net().put(bay, "new car".to_owned())?;
                        done.push("wreck".to_owned());
                    }
                    Work::BadWrite => {
                        done.push("fine".to_owned());
                        garage.net().put(bay, "wreck".to_owned())?;
                    }
                    Work::Refused => {
                        done.push("fine".to_owned());
                        let office = garage.place_ref::<String>("Office").unwrap();
                        let _ = garage.net().put(office, "a note".to_owned());
                    }
                    Work::RemoveTwice => {
                        garage.net().remove(bay, old)?;
                        let _ = garage.net().remove(bay, old);
                    }
                    Work::StandIn => {
                        let _ = garage.net().put(lot, Net::stand_in());
                    }
                }
                Ok((
                    car.map(Lent::pass_on),
                    bus.map(Lent::pass_on),
                    garage.pass_on(),
                    done,
                ))
            },
        )
        .id();
    let net = b.build().unwrap();
    (
        net,
        Town {
            street,
            depot,
            garages,
            done,
            work: id,
        },
    )
}

/// A town as it was built: the ids of its car, bus and garage, the ids of
/// the bus and garage nets, and the garage's bay and lot.
#[derive(Debug, PartialEq)]
struct AsBuilt {
    car: Vec<TokenId>,
    bus: Vec<TokenId>,
    garage: Vec<TokenId>,
    nets: (NetId, NetId),
    bay: Vec<(TokenId, String)>,
    lot: usize,
    seat: Vec<(TokenId, String)>,
}

fn as_built(net: &Net, town: Town) -> AsBuilt {
    let garage = the_net(net, "Garages");
    let bus = the_net(net, "Depot");
    AsBuilt {
        car: ids(net, town.street),
        bus: ids(net, town.depot),
        garage: ids(net, town.garages),
        nets: (bus.id(), garage.id()),
        bay: strings(garage, "Bay"),
        lot: garage.count(garage.place_named("Lot").unwrap()),
        seat: strings(bus, "Seat"),
    }
}

/// The transition function's writes land with its firing, in the order it
/// made them, and it does not see them: the bay still counts one, with the
/// old car in it, after it put one in and took one out. The removal lends
/// it the old car.
#[test]
fn writes_land_with_the_firing_and_the_transition_function_does_not_see_its_own() {
    let (mut net, town) = town(Work::Swap);
    net.record_events(true);
    let garage_id = ids(&net, town.garages);
    net.drain_events().for_each(drop);
    net.fire_and_wait(town.work).unwrap();

    assert_eq!(
        net.tokens(town.done.id())
            .map(|(_, word)| word.downcast_ref::<String>().unwrap().clone())
            .collect::<Vec<_>>(),
        ["1", "1", "old car", "old car"],
        "seen before, seen after, removed, still there"
    );
    let garage = the_net(&net, "Garages");
    assert_eq!(
        strings(garage, "Bay"),
        [(TokenId::new(1), "new car".to_owned())],
        "an id of the garage's own"
    );
    assert_eq!(ids(&net, town.garages), garage_id, "passed back, the same");
    let events: Vec<Event> = net.drain_events().collect();
    let inner: Vec<&Event> = events
        .iter()
        .filter_map(|event| match event {
            Event::Nested { event, .. } => Some(&**event),
            _ => None,
        })
        .collect();
    assert!(
        matches!(inner[..], [Event::Added { .. }, Event::Removed { .. }]),
        "in the order written: {events:?}"
    );
    assert!(
        matches!(events.last(), Some(Event::Landed { .. })),
        "before the firing that wrote them ends: {events:?}"
    );
}

/// A token the firing took is moved into a port whose reach passes on its
/// arc, and takes an id of that net; a net keeps its own id, and lands with what
/// the transition function wrote into it, both in flight with the one
/// firing.
#[test]
fn a_loan_and_a_net_moved_into_ports_take_ids_there_and_the_net_keeps_its_own() {
    let (mut net, town) = town(Work::Park);
    let before = as_built(&net, town);
    net.fire_and_wait(town.work).unwrap();

    assert_eq!(net.count(town.street.id()), 0);
    assert_eq!(net.count(town.depot.id()), 0);
    assert_eq!(ids(&net, town.garages), before.garage);
    let garage = the_net(&net, "Garages");
    assert_eq!(garage.id(), before.nets.1);
    assert_eq!(
        strings(garage, "Bay"),
        [
            (TokenId::new(0), "old car".to_owned()),
            (TokenId::new(1), "a car".to_owned())
        ],
        "the car under the garage's next id"
    );
    let lot = garage.place_named("Lot").unwrap();
    assert_eq!(
        ids(garage, garage.place_ref::<Net>("Lot").unwrap()),
        [TokenId::new(2)]
    );
    let parked = the_net(garage, "Lot");
    assert_eq!(parked.id(), before.nets.0, "the bus keeps its net id");
    assert_eq!(strings(parked, "Seat")[0].1, "Ada", "with its passenger");
    assert_eq!(garage.count(lot), 1);
}

/// A token a firing took and moved into a net another token carries has
/// its keys there worked out once, as it lands: its own nets did not
/// change, so nothing asks them again (`rules/nets-and-tokens.md` 9).
#[test]
fn a_token_moved_into_a_carried_net_has_its_keys_worked_out_once() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let asked = Arc::new(AtomicUsize::new(0));
    let mut inside = NetBuilder::new();
    let seats = inside.place::<String>("Seats");
    inside.port(seats);
    let counting = Arc::clone(&asked);
    inside.key(seats, "name", move |name: &String| {
        counting.fetch_add(1, Ordering::SeqCst);
        name.clone()
    });
    let mut bus = inside.build().expect("a bus");
    // The check of what a net keeps asks the key function too.
    bus.check_kept_answers(false);
    let mut b = NetBuilder::new();
    let queue = b.place::<String>("Queue");
    let stop = b.place_nested::<Net>("Stop");
    let gone = b.place_nested::<Net>("Gone");
    b.seed(queue, ["Ada".to_owned()]);
    b.seed(stop, [bus]);
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(stop)
                    .reaching([Reach::new("Seats").passing_on("rider")])
                    .named("bus"),
            ),
            (gone.named("bus").passing_on("bus"),),
            |rider: Lent<String>, bus: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let seats = bus.place_ref::<String>("Seats").expect("seats");
                bus.net().put_lent(seats, rider)?;
                Ok((bus.pass_on(),))
            },
        )
        .id();
    let mut net = b.build().expect("a stop");
    net.check_kept_answers(false);

    net.fire_and_wait(board).unwrap();
    assert_eq!(asked.load(Ordering::SeqCst), 1, "worked out once");
    let (token, _) = net.tokens(gone.id()).next().expect("the bus left");
    let bus = &net.nested(gone.id(), token).expect("its net")[0].1;
    let (ada, _) = bus.tokens(seats.id()).next().expect("Ada seated");
    let name = bus.keys(seats.id(), ada).expect("Seats has keys");
    assert_eq!(
        name.get("name").map(ToString::to_string).as_deref(),
        Some("Ada")
    );
    assert_eq!(asked.load(Ordering::SeqCst), 1, "and kept");
}

/// A transition function that fails, by an `Err` or a panic, after a put, a
/// removal, a loan moved in or a net moved in, leaves every net as it was
/// and every token where it was, with its id.
#[test]
fn a_failed_or_panicking_transition_function_leaves_the_carried_net_untouched() {
    for write in [Write::Put, Write::Remove, Write::MoveLoan, Write::MoveNet] {
        for failure in [Failure::Err, Failure::Panic] {
            let (mut net, town) = town(Work::Fails(write, failure));
            let before = as_built(&net, town);
            net.fire_and_wait(town.work).unwrap_err();
            assert_eq!(as_built(&net, town), before, "{write:?}, {failure:?}");
        }
    }
}

/// A write is checked with the outputs: an output its place refuses
/// cancels the writes, and a write its place refuses, or that the arc's
/// reach does not admit, cancels the outputs.
#[test]
fn a_bad_output_cancels_the_writes_and_a_bad_write_the_outputs() {
    for work in [Work::BadOutput, Work::BadWrite, Work::Refused] {
        let (mut net, town) = town(work);
        let before = as_built(&net, town);
        let failed = failure(net.fire_and_wait(town.work).unwrap_err());
        assert_eq!(as_built(&net, town), before, "{work:?}");
        assert_eq!(net.count(town.done.id()), 0, "{work:?}");
        // A write is refused as it is made, and an output as it lands.
        let refused = failed.error.downcast_ref::<NetError>();
        match work {
            Work::Refused => assert!(
                matches!(refused, Some(NetError::EncapsulatedNet { .. })),
                "{failed}"
            ),
            Work::BadWrite => assert!(
                matches!(refused, Some(NetError::KeyRefused { refused: key, .. }) if key.name == "Bay"),
                "{failed}"
            ),
            _ => {
                let key = failed.error.downcast_ref::<KeyRefused>().expect("a key");
                assert_eq!(key.name, "Done");
            }
        }
    }
}

/// A token removed twice, and a stand-in put into a port, fail the firing,
/// though the transition function dropped what told it.
#[test]
fn a_removal_twice_and_a_stand_in_put_into_a_port_fail_the_firing() {
    let (mut net, twice) = town(Work::RemoveTwice);
    let before = as_built(&net, twice);
    let failed = failure(net.fire_and_wait(twice.work).unwrap_err());
    assert!(
        matches!(
            failed.error.downcast_ref::<NetError>(),
            Some(NetError::RemovedAlready { .. })
        ),
        "{failed}"
    );
    assert_eq!(as_built(&net, twice), before);

    let (mut net, stand_in) = town(Work::StandIn);
    let failed = failure(net.fire_and_wait(stand_in.work).unwrap_err());
    let refused = failed
        .error
        .downcast_ref::<PassOnRefused>()
        .expect("refused");
    assert_eq!(refused.why, PassOnFault::StandIn);
    assert_eq!(
        the_net(&net, "Garages").count(the_net(&net, "Garages").place_named("Lot").unwrap()),
        0
    );
}

// ----- carrying nets on ----------------------------------------------------------

/// A token that carries two nets.
#[derive(Debug)]
struct Twins {
    name: String,
    left: Net,
    right: Net,
}

impl Nested for Twins {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("left", &self.left), ("right", &self.right)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("left", &mut self.left), ("right", &mut self.right)]
    }
}

/// What a transition function carrying twins on puts in the new token.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Round {
    /// A stand-in for each net.
    StandIns,
    /// A real net for the right one.
    RealNet,
    /// A new token, not carried on, with stand-ins.
    NewToken,
}

/// `Pairs` holding one pair of twins, `Renamed`, and `Rename`, which
/// carries both nets on into twins named anew, in `round`.
fn pairs(round: Round) -> (Net, PlaceRef<Twins>, PlaceRef<Twins>, (NetId, NetId)) {
    let (left, right) = (bus(), bus());
    let nets = (left.id(), right.id());
    let mut b = NetBuilder::new();
    let pairs = b.place_nested::<Twins>("Pairs");
    let renamed = b.place_nested::<Twins>("Renamed");
    b.seed(
        pairs,
        [Twins {
            name: "Castor and Pollux".to_owned(),
            left,
            right,
        }],
    );
    b.transition(
        "Rename",
        (TakeArc::new(pairs).named("twins"),),
        (renamed.named("renamed").count(1),),
        move |twins: Lent<Twins>| -> (Vec<Out<Twins>>,) {
            let new = Twins {
                name: format!("{} anew", twins.name),
                left: Net::stand_in(),
                right: match round {
                    Round::RealNet => bus(),
                    _ => Net::stand_in(),
                },
            };
            match round {
                Round::NewToken => (vec![Out::New(new)],),
                _ => (vec![twins.carry_on(new).into()],),
            }
        },
    );
    (b.build().unwrap(), pairs, renamed, nets)
}

/// A token that carries two nets is carried on into a new token under a
/// new id, each net in its own field, with its own id.
#[test]
fn a_token_that_carries_two_nets_is_carried_on_with_both() {
    let (mut net, pairs, renamed, (left, right)) = pairs(Round::StandIns);
    let old = ids(&net, pairs);
    net.step_one().unwrap().expect("Rename");
    let [new] = ids(&net, renamed)[..] else {
        panic!("one pair renamed")
    };
    assert_ne!([new], old[..], "a new token, a new id");
    let twins = net.token::<Twins>(renamed.id(), new).unwrap();
    assert_eq!(twins.name, "Castor and Pollux anew");
    assert_eq!((twins.left.id(), twins.right.id()), (left, right));
}

/// A real net where a stand-in belongs, and a stand-in in a token that is
/// not carried on, fail the firing, and the twins are back with their id
/// and their own nets.
#[test]
fn a_real_net_where_a_stand_in_belongs_or_a_stand_in_elsewhere_fails_the_firing() {
    for (round, why) in [
        (Round::RealNet, PassOnFault::RealNet),
        (Round::NewToken, PassOnFault::StandIn),
    ] {
        let (mut net, pairs, renamed, (left, right)) = pairs(round);
        let old = ids(&net, pairs);
        let failed = failure(net.step_one().unwrap_err());
        let refused = failed
            .error
            .downcast_ref::<PassOnRefused>()
            .expect("refused");
        assert_eq!(refused.why, why, "{round:?}");
        assert_eq!(ids(&net, pairs), old, "{round:?}: back with its id");
        assert_eq!(net.count(renamed.id()), 0);
        let twins = net.token::<Twins>(pairs.id(), old[0]).unwrap();
        assert_eq!((twins.left.id(), twins.right.id()), (left, right));
    }
}

/// A function whose write into a net it carries on was refused fails with
/// the refusal; where the token it carries on has a key its place refuses,
/// that is told after the refusal, read with the nets swapped in as for a
/// landing. Either way the twins keep their own nets, swapped back, and
/// nothing was written into them.
#[test]
fn twins_carried_on_after_a_refused_write_keep_their_nets() {
    for refuses_key in [false, true] {
        let (left, right) = (bus(), bus());
        let nets = (left.id(), right.id());
        let mut b = NetBuilder::new();
        let pairs = b.place_nested::<Twins>("Pairs");
        let renamed = b.place_nested::<Twins>("Renamed");
        b.key(renamed, "name", move |twins: &Twins| {
            assert!(
                twins.left.place_named("Seat").is_some(),
                "keys read the nets carried on, not stand-ins"
            );
            assert!(!refuses_key, "no key for {}", twins.name);
            twins.name.clone()
        });
        b.seed(
            pairs,
            [Twins {
                name: "Castor and Pollux".to_owned(),
                left,
                right,
            }],
        );
        b.transition(
            "Rename",
            (TakeArc::new(pairs).named("twins"),),
            (renamed.named("renamed").count(1),),
            |twins: Lent<Twins>| -> (Vec<Out<Twins>>,) {
                let nets = twins.nets();
                let left = &nets[0].1;
                // The arc reaches no place: refused, and ignored.
                let seat = left.place_ref::<String>("Seat").expect("a seat");
                let _ = left.put(seat, "a stowaway".to_owned());
                drop(nets);
                let new = Twins {
                    name: "Castor and Pollux anew".to_owned(),
                    left: Net::stand_in(),
                    right: Net::stand_in(),
                };
                (vec![twins.carry_on(new).into()],)
            },
        );
        let mut net = b.build().unwrap();
        let old = ids(&net, pairs);
        let failed = failure(net.step_one().unwrap_err());
        assert_eq!(failed.kind, FailureKind::TransitionFunction, "{failed}");
        assert!(
            failed.error.downcast_ref::<NetError>().is_some(),
            "the refusal: {failed}"
        );
        match &failed.later {
            Some(later) if refuses_key => {
                assert_eq!(later.kind, FailureKind::Unplaced);
                assert!(
                    later.error.downcast_ref::<KeyRefused>().is_some(),
                    "{later}"
                );
            }
            None if !refuses_key => {}
            other => panic!("refuses_key {refuses_key}: {other:?}"),
        }
        assert_eq!(ids(&net, pairs), old, "refuses_key {refuses_key}");
        assert_eq!(net.count(renamed.id()), 0);
        let twins = net.token::<Twins>(pairs.id(), old[0]).unwrap();
        assert_eq!(
            (twins.left.id(), twins.right.id()),
            nets,
            "its own nets, not stand-ins"
        );
        let seat = twins.left.place_named("Seat").expect("a seat");
        assert_eq!(twins.left.count(seat), 0, "nothing written");
    }
}

/// A fleet that carries as many nets as it has buses, up to four, each
/// named by its number.
#[derive(Debug)]
struct Fleet(Vec<Net>);

const BUSES: [&str; 4] = ["bus 1", "bus 2", "bus 3", "bus 4"];

impl Nested for Fleet {
    fn nets(&self) -> Vec<(&str, &Net)> {
        BUSES.into_iter().zip(&self.0).collect()
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        BUSES.into_iter().zip(&mut self.0).collect()
    }
}

/// A token carried on into one that lists fewer nets fails the firing.
#[test]
fn a_token_carried_on_into_one_with_fewer_nets_fails_the_firing() {
    let mut b = NetBuilder::new();
    let fleets = b.place_nested::<Fleet>("Fleets");
    b.seed(fleets, [Fleet(vec![bus(), bus()])]);
    b.transition(
        "Shrink",
        (TakeArc::new(fleets).named("fleet"),),
        (fleets.named("fleets"),),
        |fleet: Lent<Fleet>| (fleet.carry_on(Fleet(vec![Net::stand_in()])),),
    );
    let mut net = b.build().unwrap();
    let old = ids(&net, fleets);
    let failed = failure(net.step_one().unwrap_err());
    let refused = failed
        .error
        .downcast_ref::<PassOnRefused>()
        .expect("refused");
    assert_eq!(refused.why, PassOnFault::NetsDiffer);
    assert_eq!(ids(&net, fleets), old);
    assert_eq!(net.token::<Fleet>(fleets.id(), old[0]).unwrap().0.len(), 2);
}

// ----- a carried net fires on its own turn -------------------------------------------

/// While a transition function holds a loan of the token, its net takes no
/// turn: the run passes over it, and it fires once the firing has landed.
/// The function waits at a gate, so the firing is in flight for as long as
/// the test needs.
#[test]
fn a_carried_net_takes_no_turn_while_its_token_is_lent() {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    inner.transition(
        "Do",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    let go = b.place::<()>("Go");
    let units = b.place_nested::<Net>("Units");
    b.seed(go, [()]);
    b.seed(units, [inner]);
    let gate = Gate::new();
    let held = gate.clone();
    let hold = b
        .transition(
            "Hold",
            (
                TakeArc::new(go).named("go"),
                TakeArc::new(units).named("unit"),
            ),
            (units.named("units").passing_on("unit"),),
            move |_: Lent<()>, unit: Lent<Net>| {
                held.pass();
                (unit.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();

    let firing = net.fire(hold).unwrap().expect("named");
    assert!(
        net.fire_choice_and_wait().unwrap().is_none(),
        "nothing takes a turn"
    );
    gate.open();
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    assert!(
        net.fire_choice_and_wait().unwrap().is_some(),
        "the unit's turn"
    );
    let unit = the_net(&net, "Units");
    assert_eq!(unit.count(unit.place_named("Done").unwrap()), 1);
}

/// A transition function that took a token with a reach writes into its
/// net, but a failure of the function's own keeps a `Broken` and nothing
/// lands.
#[test]
fn a_transition_function_s_error_of_its_own_type_after_a_write_lands_nothing() {
    let mut b = NetBuilder::new();
    let units = b.place_nested::<Net>("Units");
    b.seed(units, [bus()]);
    b.transition(
        "Board",
        (TakeArc::new(units).reaching(["Seat"]).named("unit"),),
        (units.named("units").passing_on("unit"),),
        |unit: Lent<Net>| -> Result<(PassOn<Net>,), Broken> {
            let seat = unit.place_ref::<String>("Seat").unwrap();
            unit.net().put(seat, "Ada".to_owned()).unwrap();
            Err(Broken)
        },
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap_err();
    assert!(strings(the_net(&net, "Units"), "Seat").is_empty());
}
