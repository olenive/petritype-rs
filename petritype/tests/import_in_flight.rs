//! A marking is not imported under a firing reserved or in flight:
//! `Net::import_marking` refuses with `NetError::InFlight`, and changes
//! nothing, while a firing of the net is reserved or airborne, or one of any
//! net inside it at any depth: a subnet, a net a token carries, and the nets
//! inside those. An import fills each subnet where it stands, so the landing
//! would put the firing's outputs into the marking imported, and it throws
//! away each net a token carries, so a firing there would land, or launch,
//! in a net gone from its tree. The program cancels first, then imports. A
//! firing of the net around a subnet on one of its ports keeps the subnet
//! out of reach, so no import into it meets one.

#![cfg(feature = "serde")]

use crate::support;

use std::error::Error;

use petritype::control::Value;
use petritype::{
    CommandError, FailureKind, Firing, Launch, Lent, Marking, Net, NetBuilder, NetError, Params,
    PathStep, PlaceId, ReadArc, TakeArc, Templates, TokenId,
};
use support::gate::{Gate, Returns};

type BoxedError = Box<dyn Error + Send + Sync>;

/// `Desk`: `Todo`, its port, and `Done`, with `Work` between them.
fn desk(_: &Params) -> Result<Net, BoxedError> {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.serializable(todo);
    b.serializable(done);
    b.port(todo);
    b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    Ok(b.build()?)
}

/// `Office`: an `Inbox`, its port, and the subnet place `Desk`, with `Hand
/// In` from the inbox to the desk's `Todo`; the desk starts with one job.
fn office(templates: &Templates) -> Result<Net, BoxedError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.serializable(inbox);
    b.port(inbox);
    let desk = b.subnet_place("Desk", templates.build("Desk", &Params::new())?);
    let todo = b.port_of::<u32>(desk, "Todo");
    b.seed(todo, [7]);
    b.seed(inbox, [8]);
    b.transition(
        "Hand In",
        (TakeArc::new(inbox).named("inbox"),),
        (todo.named("todo").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    Ok(b.build()?)
}

/// `Tower`: the subnet place `Office`, an office one level down.
fn tower(templates: &Templates) -> Result<Net, BoxedError> {
    let mut b = NetBuilder::new();
    b.subnet_place("Office", templates.build("Office", &Params::new())?);
    Ok(b.build()?)
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Desk", desk);
    let inner = templates.clone();
    templates.register("Office", move |_: &Params| office(&inner));
    let inner = templates.clone();
    templates.register("Tower", move |_: &Params| tower(&inner));
    templates
}

fn built(name: &str) -> Net {
    templates()
        .build(name, &Params::new())
        .expect("the template builds")
}

/// The one firing in flight that `import` was refused for, whatever else
/// refused it.
fn in_flight(import: Result<(), CommandError>) -> (String, Vec<PathStep>) {
    let Err(CommandError::Net(refused)) = import else {
        panic!("expected a refusal, got {import:?}");
    };
    let mut firings = refused.reasons().filter_map(|reason| match reason {
        NetError::InFlight { name, path, .. } => Some((name.clone(), path.clone())),
        _ => None,
    });
    let first = firings
        .next()
        .unwrap_or_else(|| panic!("no firing: {refused:?}"));
    assert_eq!(firings.next(), None);
    first
}

#[test]
fn an_import_waits_for_a_firing_of_the_net_s_own() {
    let mut office = built("Office");
    let hand_in = office.transition_named("Hand In").unwrap();
    let before = office.export_marking().unwrap();
    // An import lands nothing: the firing is in flight until it is waited
    // for.
    let firing = office.fire(hand_in).unwrap().expect("named");
    office.drain_events().for_each(drop);

    let refused = office.import_marking(&Marking::new());
    assert_eq!(in_flight(refused), ("Hand In".to_owned(), vec![]));
    assert_eq!(office.drain_events().count(), 0, "nothing told");
    assert!(office.is_in_flight(hand_in), "still airborne");

    assert!(office.wait(&[firing]).unwrap()[0].landed());
    office.import_marking(&before).expect("landed, so imported");
    assert_eq!(office.export_marking().unwrap(), before);
}

#[test]
fn an_import_waits_for_a_firing_inside_a_subnet() {
    let mut office = built("Office");
    let desk = office.place_named("Desk").unwrap();
    let before = office.export_marking().unwrap();
    let firing = office
        .subnet_scope(desk, |desk| {
            let work = desk.transition_named("Work").unwrap();
            desk.fire(work)
        })
        .unwrap()
        .unwrap()
        .expect("named");
    office.drain_events().for_each(drop);
    let midway = office.export_marking();

    let refused = office.import_marking(&Marking::new());
    let words = refused.as_ref().map_err(ToString::to_string).unwrap_err();
    let (name, path) = in_flight(refused);
    assert_eq!(name, "Work");
    assert_eq!(path, [PathStep::Subnet { place: desk }]);
    assert_eq!(
        words,
        "transition \"Work\" (TransitionId(0)) is in flight in net \"Desk\", the subnet of place \
         \"Desk\"",
        "the nets and the place by name"
    );
    assert_eq!(office.drain_events().count(), 0, "nothing told");
    let mut given = before.clone();
    let mut entry = before.get("Desk").expect("a desk")[0].clone();
    entry["highest_firing"] = 1.into();
    given.insert("Desk", vec![entry]);
    assert_eq!(
        midway.unwrap(),
        given,
        "a save holds only landed work, and the number given: the token the firing took is \
         written where it was"
    );

    let outcomes = office
        .subnet_scope(desk, |desk| desk.wait(&[firing]))
        .unwrap()
        .unwrap();
    assert!(outcomes[0].landed());
    office.import_marking(&before).expect("landed, so imported");
    assert_eq!(office.export_marking().unwrap(), given);
}

#[test]
fn an_import_waits_for_a_firing_two_subnets_down() {
    let mut tower = built("Tower");
    let office_at = tower.place_named("Office").unwrap();
    let firing = tower
        .subnet_scope(office_at, |office| {
            let desk = office.place_named("Desk").unwrap();
            office
                .subnet_scope(desk, |desk| {
                    let work = desk.transition_named("Work").unwrap();
                    desk.fire(work)
                })
                .map(|launched| (desk, launched))
        })
        .unwrap()
        .unwrap();
    let (desk, firing) = (firing.0, firing.1.unwrap().expect("named"));

    let (name, path) = in_flight(tower.import_marking(&Marking::new()));
    assert_eq!(name, "Work");
    assert_eq!(
        path,
        [
            PathStep::Subnet { place: office_at },
            PathStep::Subnet { place: desk },
        ]
    );

    // The office in between refuses for the desk below it, one level up.
    let (_, path) = in_flight(
        tower
            .subnet_scope(office_at, |office| office.import_marking(&Marking::new()))
            .unwrap(),
    );
    assert_eq!(path, [PathStep::Subnet { place: desk }]);

    let outcomes = tower
        .subnet_scope(office_at, |office| {
            office.subnet_scope(desk, |desk| desk.wait(&[firing]))
        })
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(outcomes[0].landed());
    tower
        .import_marking(&Marking::new())
        .expect("landed, so imported");
}

#[test]
fn a_subnet_under_a_firing_on_its_ports_is_out_of_reach_of_an_import() {
    let mut office = built("Office");
    let desk = office.place_named("Desk").unwrap();
    let hand_in = office.transition_named("Hand In").unwrap();
    let firing = office.fire(hand_in).unwrap().expect("named");

    // The scope is refused before the closure could import anything.
    let reached = office.subnet_scope(desk, |desk| desk.import_marking(&Marking::new()));
    assert!(matches!(
        reached,
        Err(NetError::SubnetHeld { transition, .. }) if transition == hand_in
    ));
    assert!(office.wait(&[firing]).unwrap()[0].landed());
    assert!(
        office
            .subnet_scope(desk, |desk| desk.import_marking(&Marking::new()))
            .is_ok(),
        "landed: the scope opens, and the import is the encapsulated net's to refuse or take"
    );
}

// ----- A firing of any net inside -------------------------------------------

/// A worker: `Todo`, holding 1, and `Done`, with `Work` between them, whose
/// firings wait for their launch with `reserved`; its transition function
/// runs on a thread of its own and returns at once, its firing in flight
/// until it is waited for.
fn worker(reserved: bool) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.seed(todo, [1]);
    let mut work = b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    if reserved {
        work.waits_for_launch();
    }
    b.build().unwrap()
}

/// A net whose place `Seats` holds `inner`.
fn seating(inner: Net) -> Net {
    let mut b = NetBuilder::new();
    let seats = b.place_nested::<Net>("Seats");
    b.serializable(seats);
    b.seed(seats, [inner]);
    b.build().unwrap()
}

/// Where the worker is in the net loaded into.
#[derive(Debug, Clone, Copy)]
enum Position {
    /// The net the token of `Yard` carries.
    Carried,
    /// The net the token of `Seats` carries, in the net the token of `Yard`
    /// carries.
    TwoDown,
    /// The subnet of `Bench`, in the net the token of `Yard` carries.
    SubnetOfCarried,
    /// The net the token of `Seats` carries, in the subnet of `Bench`.
    CarriedInSubnet,
}

const POSITIONS: [Position; 4] = [
    Position::Carried,
    Position::TwoDown,
    Position::SubnetOfCarried,
    Position::CarriedInSubnet,
];

/// The net loaded into: `Yard`, of nets, holding one carrier, and, for a
/// worker in a subnet's carrier, the subnet place `Bench`, which a template
/// builds so that an import fills it.
fn loaded(position: Position, reserved: bool) -> Net {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.serializable(yard);
    b.exposed();
    match position {
        Position::Carried => b.seed(yard, [worker(reserved)]),
        Position::TwoDown => b.seed(yard, [seating(worker(reserved))]),
        Position::SubnetOfCarried => {
            let mut cabin = NetBuilder::new();
            cabin.subnet_place("Bench", worker(reserved));
            b.seed(yard, [cabin.build().unwrap()]);
        }
        Position::CarriedInSubnet => {
            let mut templates = Templates::new();
            templates.register("Bench", move |_: &Params| -> Result<Net, BoxedError> {
                Ok(seating(worker(reserved)))
            });
            b.subnet_place("Bench", templates.build("Bench", &Params::new()).unwrap());
        }
    }
    b.build().unwrap()
}

/// The oldest token of the place named `place`, with the place.
fn front(net: &Net, place: &str) -> (PlaceId, TokenId) {
    let place = net.place_named(place).expect("the place");
    (place, net.tokens(place).next().expect("a carrier").0)
}

/// Calls `f` with the net the oldest token of `place` carries.
fn carried<R>(net: &mut Net, place: &str, f: impl FnOnce(&mut Net) -> R) -> R {
    let (place, token) = front(net, place);
    net.nested_scope(place, token, |nets| f(nets[0].1))
        .expect("the program reaches the net a token carries")
}

/// Calls `f` with the subnet of `Bench`.
fn bench<R>(net: &mut Net, f: impl FnOnce(&mut Net) -> R) -> R {
    let place = net.place_named("Bench").expect("the subnet place");
    net.subnet_scope(place, f)
        .expect("the program reaches the subnet")
}

/// Calls `f` with the worker, through the program's scopes.
fn in_worker<R>(net: &mut Net, position: Position, f: impl FnOnce(&mut Net) -> R) -> R {
    match position {
        Position::Carried => carried(net, "Yard", f),
        Position::TwoDown => carried(net, "Yard", |net| carried(net, "Seats", f)),
        Position::SubnetOfCarried => carried(net, "Yard", |net| bench(net, f)),
        Position::CarriedInSubnet => bench(net, |net| carried(net, "Seats", f)),
    }
}

/// The way down to the worker, as a refusal names it.
fn way(net: &Net, position: Position) -> Vec<PathStep> {
    let token = |net: &Net, place: &str| {
        let (place, token) = front(net, place);
        PathStep::Token {
            place,
            token,
            net: String::new(),
        }
    };
    fn inner<'a>(net: &'a Net, place: &str) -> &'a Net {
        let (place, token) = front(net, place);
        net.nested(place, token).unwrap()[0].1
    }
    let subnet = |net: &Net| PathStep::Subnet {
        place: net.place_named("Bench").unwrap(),
    };
    match position {
        Position::Carried => vec![token(net, "Yard")],
        Position::TwoDown => vec![token(net, "Yard"), token(inner(net, "Yard"), "Seats")],
        Position::SubnetOfCarried => vec![token(net, "Yard"), subnet(inner(net, "Yard"))],
        Position::CarriedInSubnet => {
            let bench = net.subnet(net.place_named("Bench").unwrap()).unwrap();
            vec![subnet(net), token(bench, "Seats")]
        }
    }
}

/// The words of the refusal: the transition, and the nets and the place of
/// the way down to it by name, a net no template built by its id.
fn words(net: &Net, position: Position, reserved: bool) -> String {
    fn inner<'a>(net: &'a Net, place: &str) -> &'a Net {
        let (place, token) = front(net, place);
        net.nested(place, token).unwrap()[0].1
    }
    let stage = if reserved { "reserved" } else { "in flight" };
    let carried = |worker: &Net, around: Option<&Net>| {
        let (_, token) = front(net, "Yard");
        let within = around
            .map(|around| format!(", a net inside net \"{:?}\"", around.id()))
            .unwrap_or_default();
        format!(
            " in net \"{:?}\"{within}, which token {token} at place \"Yard\" carries",
            worker.id()
        )
    };
    let way = match position {
        Position::Carried => carried(inner(net, "Yard"), None),
        Position::TwoDown => {
            let mid = inner(net, "Yard");
            carried(inner(mid, "Seats"), Some(mid))
        }
        Position::SubnetOfCarried => {
            let cabin = inner(net, "Yard");
            let bench = cabin.subnet(cabin.place_named("Bench").unwrap()).unwrap();
            carried(bench, Some(cabin))
        }
        Position::CarriedInSubnet => {
            let bench = net.subnet(net.place_named("Bench").unwrap()).unwrap();
            format!(
                " in net \"{:?}\", a net inside net \"Bench\", the subnet of place \"Bench\"",
                inner(bench, "Seats").id()
            )
        }
    };
    format!("transition \"Work\" (TransitionId(0)) is {stage}{way}")
}

/// What a test can see change in the net loaded into: the carriers of
/// `Yard`, and the worker's firings reserved and transitions in flight.
fn seen(net: &mut Net, position: Position) -> (Vec<TokenId>, usize, usize) {
    let yard = net.place_named("Yard").unwrap();
    let carriers = net.tokens(yard).map(|(token, _)| token).collect();
    let (reserved, in_flight) = in_worker(net, position, |worker| {
        (worker.firings_reserved().len(), worker.in_flight().len())
    });
    (carriers, reserved, in_flight)
}

/// How the worker's firing is settled before the import goes ahead.
#[derive(Debug, Clone, Copy)]
enum Settle {
    /// The program's deep cancel.
    Cancel,
    /// Launched, if reserved, and waited for.
    Land,
}

/// An import into a net is refused while a firing is reserved or in
/// flight in any net inside it that is not a subnet of a subnet (a net a
/// token carries, two levels down, a subnet of a carried net, a carried net
/// inside a subnet): `InFlight` naming the transition and the way down to
/// it, nothing told and nothing changed. Once the firing is cancelled, or
/// has landed, the import goes ahead. It pinned the old acceptance as
/// `a_firing_of_a_net_a_token_carries_does_not_hold_an_import_back`.
#[test]
fn an_import_waits_for_a_firing_of_any_net_inside() {
    for position in POSITIONS {
        for reserved in [true, false] {
            for settle in [Settle::Cancel, Settle::Land] {
                let case = format!("{position:?}, reserved {reserved}, {settle:?}");
                let mut net = loaded(position, reserved);
                let firing: Firing = in_worker(&mut net, position, |worker| {
                    let work = worker.transition_named("Work").unwrap();
                    worker.fire(work).unwrap().expect("named")
                });
                assert_eq!(firing.is_reserved(), reserved, "{case}");
                net.record_events(true);
                net.drain_events().for_each(drop);
                let before = seen(&mut net, position);
                assert_eq!(
                    (before.1, before.2),
                    (usize::from(reserved), usize::from(!reserved)),
                    "{case}"
                );

                let refused = net.import_marking(&Marking::new());
                assert_eq!(
                    refused.as_ref().map_err(ToString::to_string).err(),
                    Some(words(&net, position, reserved)),
                    "{case}: the nets and the place by name"
                );
                let Err(CommandError::Net(NetError::InFlight {
                    name,
                    path,
                    reserved: said_reserved,
                    ..
                })) = refused
                else {
                    panic!("{case}: expected InFlight, got {refused:?}");
                };
                assert_eq!(name, "Work", "{case}");
                assert_eq!(path, way(&net, position), "{case}");
                assert_eq!(said_reserved, reserved, "{case}");
                assert_eq!(net.drain_events().count(), 0, "{case}: nothing told");
                assert_eq!(seen(&mut net, position), before, "{case}: nothing changed");

                match settle {
                    Settle::Cancel => {
                        // A transition function that has returned lands as
                        // the cancel catches up; a reservation is
                        // cancelled.
                        let ended = net.cancel_in_flight();
                        assert_eq!(ended.len(), 1, "{case}: {ended:?}");
                        let outcome = ended[0].outcome().expect("ended");
                        if reserved {
                            assert_eq!(
                                outcome.failure().map(|failure| failure.kind),
                                Some(FailureKind::Cancelled),
                                "{case}"
                            );
                        }
                    }
                    Settle::Land => {
                        let landed = in_worker(&mut net, position, |worker| {
                            let work = worker.transition_named("Work").unwrap();
                            if reserved {
                                worker
                                    .launch_with(work, Value::None, Launch::WAIT)
                                    .unwrap()
                                    .outcome()
                                    .is_some_and(|outcome| outcome.landed())
                            } else {
                                worker.wait(&[firing]).unwrap()[0].landed()
                            }
                        });
                        assert!(landed, "{case}");
                    }
                }
                net.import_marking(&Marking::new())
                    .unwrap_or_else(|error| panic!("{case}: settled, so imported: {error}"));
                assert_eq!(net.count(net.place_named("Yard").unwrap()), 0, "{case}");
            }
        }
    }
}

/// A firing cancelled while its function still runs leaves standing what
/// is reserved in the net whose token that function keeps, reads or
/// passes on, its cancel asked, since no net changes under a running
/// function. An import is refused for that reservation, and a second cancel
/// does not end it; once the function has returned, a cancel ends it and the
/// import goes ahead.
#[test]
fn an_import_waits_for_a_reservation_a_running_function_keeps_from_the_cancel() {
    for reads in [false, true] {
        let case = format!("reads {reads}");
        let gate = Gate::new();
        let held = gate.clone();
        let mut b = NetBuilder::new();
        let dock = b.place_nested::<Net>("Dock");
        let yard = b.place_nested::<Net>("Yard");
        let gone = b.place::<u32>("Gone");
        b.serializable(dock);
        b.serializable(yard);
        b.serializable(gone);
        b.seed(dock, [worker(true)]);
        let hold = if reads {
            b.transition(
                "Hold",
                (ReadArc::new(dock).named("m"),),
                (gone.named("n"),),
                move |_: &Net| {
                    held.pass();
                    (1u32,)
                },
            )
            .id()
        } else {
            b.transition(
                "Hold",
                (TakeArc::new(dock).named("m"),),
                (yard.named("m").passing_on("m"),),
                move |m: Lent<Net>| {
                    held.pass();
                    (m.pass_on(),)
                },
            )
            .id()
        };
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let token = net.tokens(dock.id()).next().unwrap().0;
        let reservation = net
            .nested_scope(dock.id(), token, |nets| {
                let work = nets[0].1.transition_named("Work").unwrap();
                nets[0].1.fire(work).unwrap().expect("named")
            })
            .unwrap();
        assert!(reservation.is_reserved(), "{case}");
        let holder = net.fire(hold).unwrap().expect("named");
        gate.arrivals(1);

        let ended = net.cancel_in_flight();
        assert_eq!(ended, [holder, reservation.clone()], "{case}");
        assert!(
            reservation.is_reserved(),
            "{case}: only its cancel is asked"
        );
        assert_eq!(net.abandoned().len(), 1, "{case}: its function still runs");
        let refused_with = |net: &mut Net| match net.import_marking(&Marking::new()) {
            Err(CommandError::Net(NetError::InFlight {
                name,
                path,
                reserved: true,
                ..
            })) => (name, path),
            other => panic!("{case}: expected InFlight, got {other:?}"),
        };
        let at = vec![PathStep::Token {
            place: dock.id(),
            token,
            net: String::new(),
        }];
        assert_eq!(refused_with(&mut net), ("Work".to_owned(), at.clone()));
        assert_eq!(
            net.cancel_in_flight(),
            std::slice::from_ref(&reservation),
            "{case}"
        );
        assert!(
            reservation.outcome().is_none(),
            "{case}: the reservation stands while the function runs"
        );
        assert_eq!(refused_with(&mut net), ("Work".to_owned(), at.clone()));

        gate.open();
        returns.next();
        let ended = net.cancel_in_flight();
        assert_eq!(ended, [reservation], "{case}: returned, so cancelled");
        assert_eq!(ended[0].path(), &at[..], "{case}");
        net.import_marking(&Marking::new())
            .unwrap_or_else(|error| panic!("{case}: cancelled, so imported: {error}"));
        assert_eq!(net.count(dock.id()), 0, "{case}");
    }
}
