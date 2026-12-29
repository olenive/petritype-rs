//! A token whose net has a firing reserved, at any depth, is moved and not
//! consumed. An arc that takes passes over it, unless every token the arc
//! takes is passed on: the transition is enabled at degree 0, waiting for a
//! free token, a take chooses a free one, a reset arc waits, and a fire by
//! name is refused with [`NetError::CarrierBusy`], until the reservation has
//! landed, failed or been cancelled. An arc whose tokens are all passed on,
//! by an output arc or a reach that declares no number, moves the token, and
//! the reservation is launched where it arrives. A read goes ahead. A
//! transition function's removal of such a token from a net it holds fails
//! its firing, in the program's words. A reservation in a net a firing
//! holds is not reached by the program to launch or cancel it.

use crate::support;

use petritype::control::Value;
use petritype::{
    FailureKind, Firing, FiringInfo, Launch, Lent, Net, NetBuilder, NetError, NetId, Outcome,
    PassOn, PathStep, PlaceId, PlaceRef, Reach, ReadArc, ResetArc, Stepping, TakeArc, TokenId,
    TokenUse, TransitionId,
};
use support::gate::Gate;

/// A worker: `In`, holding 1 and 2, and `Out`, both ports, and `Work`, which
/// waits for its launch and moves a number from `In` to `Out`, two at once,
/// its transition function inline; a launch with `false` fails it.
fn worker() -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.port(out);
    b.seed(inbox, [1, 2]);
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("x"), petritype::AskFiring),
        (out.named("y").passing_on("x"),),
        |x: Lent<u32>, firing: FiringInfo| -> Result<(PassOn<u32>,), std::fmt::Error> {
            if *firing.launch_value() == Value::Bool(false) {
                return Err(std::fmt::Error);
            }
            Ok((x.pass_on(),))
        },
    )
    .auto_concurrency(2)
    .waits_for_launch()
    .inline();
    b.build().unwrap()
}

/// A net whose port `Seats` holds `inner`.
fn holding(inner: Net) -> Net {
    let mut b = NetBuilder::new();
    let seats = b.place_nested::<Net>("Seats");
    b.port(seats);
    b.seed(seats, [inner]);
    b.build().unwrap()
}

/// A worker `depth` levels inside the net it returns: the worker itself at
/// depth 0.
fn carrier(depth: usize) -> Net {
    (0..depth).fold(worker(), |inner, _| holding(inner))
}

/// The net around: `Dock`, holding `carriers`, `Yard`, both of nets and
/// passive, so that no step goes into them, and `Gone`, of numbers; it is
/// exposed, so that the program may write the nets inside at their ports.
/// `declare` declares its transitions and gives the one a test fires.
struct Around {
    net: Net,
    dock: PlaceRef<Net>,
    yard: PlaceRef<Net>,
    t: TransitionId,
}

fn around(
    carriers: Vec<Net>,
    declare: impl FnOnce(&mut NetBuilder, PlaceRef<Net>, PlaceRef<Net>, PlaceRef<u32>) -> TransitionId,
) -> Around {
    let mut b = NetBuilder::new();
    let dock = b.place_nested::<Net>("Dock");
    let yard = b.place_nested::<Net>("Yard");
    let gone = b.place::<u32>("Gone");
    b.stepping(dock, Stepping::Passive);
    b.stepping(yard, Stepping::Passive);
    b.exposed();
    b.seed(dock, carriers);
    let t = declare(&mut b, dock, yard, gone);
    Around {
        net: b.build().unwrap(),
        dock,
        yard,
        t,
    }
}

/// The oldest token of `place`.
fn front(net: &Net, place: PlaceId) -> TokenId {
    net.tokens(place).next().expect("a carrier").0
}

/// Calls `f` with the worker `depth` levels inside `net`, through the
/// program's scopes.
fn descend<R>(net: &mut Net, depth: usize, f: impl FnOnce(&mut Net) -> R) -> R {
    if depth == 0 {
        return f(net);
    }
    let seats = net.place_named("Seats").expect("a net that holds");
    let token = front(net, seats);
    net.nested_scope(seats, token, |nets| descend(nets[0].1, depth - 1, f))
        .expect("the program reaches the net inside")
}

/// Calls `f` with the worker `depth` levels inside the oldest token of
/// `place`, through the program's scopes.
fn in_worker<R>(
    net: &mut Net,
    place: PlaceId,
    depth: usize,
    f: impl FnOnce(&mut Net) -> R,
) -> Result<R, NetError> {
    let token = front(net, place);
    net.nested_scope(place, token, |nets| descend(nets[0].1, depth, f))
}

/// The ids of the net the oldest token of `place` carries and of the
/// worker `depth` levels inside it.
fn ids(net: &Net, place: PlaceId, depth: usize) -> (NetId, NetId) {
    let mut inner = net.nested(place, front(net, place)).unwrap()[0].1;
    let carried = inner.id();
    for _ in 0..depth {
        let seats = inner.place_named("Seats").unwrap();
        inner = inner.nested(seats, front(inner, seats)).unwrap()[0].1;
    }
    (carried, inner.id())
}

/// Reserves a firing of `Work` in the worker `depth` levels inside the
/// oldest token of `place`.
fn reserve(net: &mut Net, place: PlaceId, depth: usize) -> Firing {
    let reserved = in_worker(net, place, depth, |worker| {
        let work = worker.transition_named("Work").unwrap();
        worker.fire(work).unwrap().expect("named")
    })
    .unwrap();
    assert!(reserved.is_reserved());
    reserved
}

/// How a reservation is settled.
#[derive(Debug, Clone, Copy)]
enum Settle {
    Land,
    Fail,
    Cancel,
}

/// Settles the reservation of the worker `depth` levels inside the oldest
/// token of `place`, as `how` says.
fn settle(net: &mut Net, place: PlaceId, depth: usize, how: Settle) {
    let settled = in_worker(net, place, depth, |worker| {
        let work = worker.transition_named("Work").unwrap();
        match how {
            Settle::Land => worker.launch_with(work, Value::None, Launch::WAIT),
            Settle::Fail => worker.launch_with(work, Value::Bool(false), Launch::WAIT),
            Settle::Cancel => worker.cancel(work),
        }
    })
    .unwrap()
    .unwrap();
    let outcome = settled.outcome().expect("ended");
    match how {
        Settle::Land => assert!(outcome.landed(), "{outcome:?}"),
        Settle::Fail | Settle::Cancel => assert!(!outcome.landed(), "{outcome:?}"),
    }
}

/// The count of `Out` in the worker `depth` levels inside the oldest token
/// of `place`.
fn worked(net: &Net, place: PlaceId, depth: usize) -> usize {
    let mut inner = net.nested(place, front(net, place)).unwrap()[0].1;
    for _ in 0..depth {
        let seats = inner.place_named("Seats").unwrap();
        inner = inner.nested(seats, front(inner, seats)).unwrap()[0].1;
    }
    inner.count(inner.place_named("Out").unwrap())
}

/// What a fire of `transition` by name is refused with while `Work` is
/// reserved in the net `worker`, inside the net `carried` a token of `Dock`
/// carries where they differ.
fn reserved_words(transition: &str, worker: NetId, carried: NetId) -> String {
    let within = if worker == carried {
        String::new()
    } else {
        format!(", a net inside net \"{carried:?}\"")
    };
    format!(
        "transition \"{transition}\" waits for a free token: a firing of transition \"Work\" is \
         reserved in net \"{worker:?}\"{within}, which a token it would take at place \"Dock\" \
         carries, until it lands or is cancelled, and an arc that takes passes over a token whose \
         net, at any depth, has a firing reserved, unless every token the arc takes is passed on, \
         so that the firing lands in the tree it began in, or the arc declares that it cancels \
         what is reserved. Fire it again once that firing has landed or has been cancelled"
    )
}

/// That `t` is enabled at degree 0, waiting for a free token, that a fire
/// of it by name is refused for the reservation in the worker `depth` levels
/// inside the oldest token of `Dock`, in full words, and that nothing else
/// launches and nothing moves.
fn waits(net: &mut Net, dock: PlaceId, depth: usize, t: TransitionId, name: &str) {
    let (carried, worker) = ids(net, dock, depth);
    let carrier = front(net, dock);
    let work = {
        let mut inner = net.nested(dock, carrier).unwrap()[0].1;
        for _ in 0..depth {
            let seats = inner.place_named("Seats").unwrap();
            inner = inner.nested(seats, front(inner, seats)).unwrap()[0].1;
        }
        inner.transition_named("Work").unwrap()
    };
    assert_eq!(
        net.enabled(),
        [t],
        "depth {depth}: the carrier is in its place"
    );
    let status = net.transition_status(t).unwrap();
    assert_eq!(status.enabling_degree, 0, "depth {depth}");
    assert!(status.waiting_for_free_token, "depth {depth}");
    let refused = net.fire(t).unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::CarrierBusy { transition, net: n, busy, path, reserved: true, token_use: TokenUse::Take, names, .. }
                if *transition == t && *n == worker && *busy == work
                    && names.place == "Dock"
                    && names.net == format!("{worker:?}")
                    && names.carrier == (depth > 0).then(|| format!("{carried:?}"))
                    && path.len() == depth + 1
                    && path[0] == PathStep::Token { place: dock, token: carrier, net: String::new() }
        ),
        "depth {depth}: {refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        reserved_words(name, worker, carried),
        "depth {depth}"
    );
    assert_eq!(
        net.fire(None).unwrap(),
        None,
        "depth {depth}: nothing launches"
    );
    assert_eq!(net.count(dock), 1, "depth {depth}: nothing moved");
    assert_eq!(
        net.in_flight_summary().reserved,
        1,
        "the reservation stands"
    );
    assert!(
        matches!(net.waiting(), Some(petritype::Waiting::Launch(_))),
        "a reservation is waited for first"
    );
}

// ----- Rule 2: consuming waits ------------------------------------------------------

/// A take that does not pass its token on waits for a carrier whose net
/// has a firing reserved, at depth 0 and one level deeper, and goes ahead
/// once the reservation has landed, failed or been cancelled.
#[test]
fn a_take_waits_for_a_carrier_whose_net_has_a_firing_reserved_at_any_depth() {
    for depth in [0, 1] {
        for how in [Settle::Land, Settle::Fail, Settle::Cancel] {
            let Around {
                mut net, dock, t, ..
            } = around(vec![carrier(depth)], |b, dock, _, gone| {
                b.transition(
                    "Eat",
                    (TakeArc::new(dock).named("m"),),
                    (gone.named("n"),),
                    |_: Lent<Net>| (1u32,),
                )
                .id()
            });
            reserve(&mut net, dock.id(), depth);
            waits(&mut net, dock.id(), depth, t, "Eat");
            settle(&mut net, dock.id(), depth, how);
            assert_eq!(net.in_flight_summary().reserved, 0);
            let status = net.transition_status(t).unwrap();
            assert_eq!(status.enabling_degree, 1, "depth {depth}, {how:?}: free");
            assert!(!status.waiting_for_free_token);
            let eaten = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
            assert!(eaten.outcome().is_some_and(Outcome::landed), "{how:?}");
            assert_eq!(net.count(dock.id()), 0, "the carrier is consumed");
        }
    }
}

/// A reset arc that does not pass its tokens on waits while a token it
/// would take carries a net with a firing reserved, at any depth, and takes
/// them all once the reservation is settled.
#[test]
fn a_reset_arc_waits_for_a_carrier_whose_net_has_a_firing_reserved() {
    for depth in [0, 1] {
        let Around {
            mut net, dock, t, ..
        } = around(vec![carrier(depth)], |b, dock, _, gone| {
            b.transition(
                "Clear",
                (ResetArc::new(dock).named("all"),),
                (gone.named("n"),),
                |_: Vec<Lent<Net>>| (1u32,),
            )
            .id()
        });
        reserve(&mut net, dock.id(), depth);
        waits(&mut net, dock.id(), depth, t, "Clear");
        settle(&mut net, dock.id(), depth, Settle::Cancel);
        let cleared = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
        assert!(cleared.outcome().is_some_and(Outcome::landed));
        assert_eq!(net.count(dock.id()), 0, "depth {depth}");
    }
}

/// A take chooses a free carrier over an older one whose net has a firing
/// reserved, which stays with its reservation.
#[test]
fn a_take_chooses_a_free_carrier_over_a_reserved_one() {
    let Around {
        mut net, dock, t, ..
    } = around(vec![worker(), worker()], |b, dock, _, gone| {
        b.transition(
            "Eat",
            (TakeArc::new(dock).named("m"),),
            (gone.named("n"),),
            |_: Lent<Net>| (1u32,),
        )
        .id()
    });
    let older = front(&net, dock.id());
    reserve(&mut net, dock.id(), 0);
    assert_eq!(
        net.transition_status(t).unwrap().enabling_degree,
        1,
        "one carrier is free"
    );
    let eaten = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
    assert!(eaten.outcome().is_some_and(Outcome::landed));
    assert_eq!(front(&net, dock.id()), older, "the reserved one stays");
    assert_eq!(net.count(dock.id()), 1);
    assert_eq!(net.in_flight_summary().reserved, 1);
    assert_eq!(net.transition_status(t).unwrap().enabling_degree, 0);
}

// ----- Rule 3: moving is free -------------------------------------------------------

/// A take, and a reset arc, whose tokens an output arc passes on with no
/// number declared go ahead though the carrier's net has a firing reserved,
/// at depth 0 and one level deeper; the reservation travels with its net and
/// is launched where it arrives.
#[test]
fn a_take_that_passes_on_moves_the_carrier_and_the_reservation_is_launched_where_it_arrives() {
    for depth in [0, 1] {
        for reset in [false, true] {
            let Around {
                mut net,
                dock,
                yard,
                t,
            } = around(vec![carrier(depth)], |b, dock, yard, _| {
                if reset {
                    b.transition(
                        "Haul",
                        (ResetArc::new(dock).named("all"),),
                        (yard.named("all").passing_on("all"),),
                        |all: Vec<Lent<Net>>| {
                            (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
                        },
                    )
                    .id()
                } else {
                    b.transition(
                        "Haul",
                        (TakeArc::new(dock).named("m"),),
                        (yard.named("m").passing_on("m"),),
                        |m: Lent<Net>| (m.pass_on(),),
                    )
                    .id()
                }
            });
            let ids_before = ids(&net, dock.id(), depth);
            reserve(&mut net, dock.id(), depth);
            assert_eq!(
                net.transition_status(t).unwrap().enabling_degree,
                1,
                "depth {depth}, reset {reset}"
            );
            let hauled = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
            assert!(hauled.outcome().is_some_and(Outcome::landed));
            assert_eq!((net.count(dock.id()), net.count(yard.id())), (0, 1));
            assert_eq!(ids(&net, yard.id(), depth), ids_before, "the same nets");
            assert_eq!(
                net.in_flight_summary().reserved,
                1,
                "the reservation travelled"
            );
            settle(&mut net, yard.id(), depth, Settle::Land);
            assert_eq!(
                worked(&net, yard.id(), depth),
                1,
                "launched where it arrived"
            );
        }
    }
}

/// A ferry, whose port `Deck` holds nets.
fn ferry() -> Net {
    let mut b = NetBuilder::new();
    let deck = b.place_nested::<Net>("Deck");
    b.port(deck);
    b.build().unwrap()
}

/// `Board` takes a carrier from `Dock` and a ferry from `Ferries`, and its
/// transition function moves the carrier onto the ferry's `Deck`, by a
/// reach that passes it on as `reach` declares it; the ferry is passed on
/// to `Ferries` with `whole`, else consumed. Gives the net, `Dock`,
/// `Ferries` and `Board`.
fn boarding(reach: Reach, whole: bool) -> (Net, PlaceRef<Net>, PlaceRef<Net>, TransitionId) {
    let mut b = NetBuilder::new();
    let dock = b.place_nested::<Net>("Dock");
    let ferries = b.place_nested::<Net>("Ferries");
    let sunk = b.place::<u32>("Sunk");
    b.stepping(dock, Stepping::Passive);
    b.stepping(ferries, Stepping::Passive);
    b.seed(dock, [worker()]);
    b.seed(ferries, [ferry()]);
    let arcs = (
        TakeArc::new(dock).named("bus"),
        TakeArc::new(ferries).reaching([reach]).named("ferry"),
    );
    let board = if whole {
        b.transition(
            "Board",
            arcs,
            (ferries.named("ferry").passing_on("ferry"),),
            |bus: Lent<Net>, ferry: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let deck = ferry.place_ref::<Net>("Deck").expect("deck");
                ferry.net().put_lent(deck, bus)?;
                Ok((ferry.pass_on(),))
            },
        )
        .id()
    } else {
        b.transition(
            "Board",
            arcs,
            (sunk.named("sunk"),),
            |bus: Lent<Net>, ferry: Lent<Net>| -> Result<(u32,), NetError> {
                let deck = ferry.place_ref::<Net>("Deck").expect("deck");
                ferry.net().put_lent(deck, bus)?;
                Ok((1,))
            },
        )
        .id()
    };
    (b.build().unwrap(), dock, ferries, board)
}

/// A reach that passes a carrier on, with no number declared, into the net
/// of a ferry that is itself passed on moves the carrier: its reservation
/// is launched on the ferry's deck.
#[test]
fn a_reach_that_passes_the_carrier_on_moves_it_and_the_reservation_is_launched_where_it_arrives() {
    let (mut net, dock, ferries, board) = boarding(Reach::new("Deck").passing_on("bus"), true);
    let worker_id = ids(&net, dock.id(), 0).0;
    reserve(&mut net, dock.id(), 0);
    let boarded = net.fire_with(board, Launch::WAIT).unwrap().expect("named");
    assert!(
        boarded.outcome().is_some_and(Outcome::landed),
        "{:?}",
        boarded.outcome()
    );
    assert_eq!(net.count(dock.id()), 0);
    assert_eq!(
        net.in_flight_summary().reserved,
        1,
        "the reservation travelled"
    );
    // The worker is on the ferry's deck: one level inside the ferry.
    let launched = net
        .nested_scope(ferries.id(), front(&net, ferries.id()), |nets| {
            let deck = nets[0].1.place_named("Deck").unwrap();
            let token = front(nets[0].1, deck);
            nets[0]
                .1
                .nested_scope(deck, token, |nets| {
                    assert_eq!(nets[0].1.id(), worker_id, "the worker moved");
                    let work = nets[0].1.transition_named("Work").unwrap();
                    nets[0].1.launch_with(work, Value::None, Launch::WAIT)
                })
                .unwrap()
        })
        .unwrap()
        .unwrap();
    assert!(launched.outcome().is_some_and(Outcome::landed));
}

/// Declarations that may pass on only some of an arc's tokens leave the arc
/// waiting for a carrier with a reservation: a fixed count, as many as the
/// arc took, a least or a most beside the passing on, on an output arc or
/// a reach; and a reach into the net of a ferry the firing consumes.
#[test]
fn an_arc_that_may_pass_on_only_some_of_its_tokens_waits() {
    type Declare = fn(&mut NetBuilder, PlaceRef<Net>, PlaceRef<Net>) -> TransitionId;
    let outputs: [(&str, Declare); 4] = [
        ("count", |b, dock, yard| {
            let output = yard.named("m").passing_on("m").count(1);
            b.transition(
                "Haul",
                (TakeArc::new(dock).named("m"),),
                (output,),
                |m: Lent<Net>| (vec![m.pass_on()],),
            )
            .id()
        }),
        ("as many as", |b, dock, yard| {
            let output = yard.named("m").passing_on("m").as_many_as("m");
            b.transition(
                "Haul",
                (TakeArc::new(dock).named("m"),),
                (output,),
                |m: Lent<Net>| (vec![m.pass_on()],),
            )
            .id()
        }),
        ("a least", |b, dock, yard| {
            let output = yard.named("m").passing_on("m").at_least(1);
            b.transition(
                "Haul",
                (TakeArc::new(dock).named("m"),),
                (output,),
                |m: Lent<Net>| (vec![m.pass_on()],),
            )
            .id()
        }),
        ("a most", |b, dock, yard| {
            let output = yard.named("m").passing_on("m").at_most(1);
            b.transition(
                "Haul",
                (TakeArc::new(dock).named("m"),),
                (output,),
                |m: Lent<Net>| (vec![m.pass_on()],),
            )
            .id()
        }),
    ];
    for (what, declare) in outputs {
        let Around {
            mut net, dock, t, ..
        } = around(vec![worker()], |b, dock, yard, _| declare(b, dock, yard));
        reserve(&mut net, dock.id(), 0);
        assert_eq!(
            net.transition_status(t).unwrap().enabling_degree,
            0,
            "{what}"
        );
        assert!(
            matches!(
                net.fire(t),
                Err(NetError::CarrierBusy { reserved: true, .. })
            ),
            "{what}"
        );
        settle(&mut net, dock.id(), 0, Settle::Cancel);
        assert_eq!(
            net.transition_status(t).unwrap().enabling_degree,
            1,
            "{what}: free once cancelled"
        );
    }

    for (what, reach, whole) in [
        (
            "a reach with a count",
            Reach::new("Deck").passing_on("bus").count(1),
            true,
        ),
        (
            "a reach with a most",
            Reach::new("Deck").passing_on("bus").at_most(1),
            true,
        ),
        (
            "a reach into a ferry consumed",
            Reach::new("Deck").passing_on("bus"),
            false,
        ),
    ] {
        let (mut net, dock, _, board) = boarding(reach, whole);
        reserve(&mut net, dock.id(), 0);
        assert_eq!(
            net.transition_status(board).unwrap().enabling_degree,
            0,
            "{what}"
        );
        assert!(
            matches!(
                net.fire(board),
                Err(NetError::CarrierBusy { reserved: true, .. })
            ),
            "{what}"
        );
        settle(&mut net, dock.id(), 0, Settle::Cancel);
        assert_eq!(
            net.transition_status(board).unwrap().enabling_degree,
            1,
            "{what}: free once cancelled"
        );
    }
}

// ----- Rule 1: reading is free ------------------------------------------------------

/// A read is not held back by a reservation inside the token it reads, at
/// any depth: it lands, and the reservation stands, to be launched after.
#[test]
fn a_read_goes_ahead_and_leaves_the_reservation_standing() {
    for depth in [0, 1] {
        let Around {
            mut net, dock, t, ..
        } = around(vec![carrier(depth)], |b, dock, _, gone| {
            b.transition(
                "Peek",
                (ReadArc::new(dock).named("m"),),
                (gone.named("n"),),
                |_: &Net| (1u32,),
            )
            .id()
        });
        reserve(&mut net, dock.id(), depth);
        assert_eq!(
            net.transition_status(t).unwrap().enabling_degree,
            1,
            "depth {depth}"
        );
        let peeked = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
        assert!(peeked.outcome().is_some_and(Outcome::landed));
        assert_eq!(
            net.in_flight_summary().reserved,
            1,
            "the reservation stands"
        );
        settle(&mut net, dock.id(), depth, Settle::Land);
        assert_eq!(worked(&net, dock.id(), depth), 1);
    }
}

// ----- Rule 4: a transition function does not remove a busy carrier -----------------

/// A transition function's removal, from a net it holds, of a token whose
/// net has a firing reserved, at depth 0 and one level deeper, fails its
/// firing in the words the program's removal is refused with, whether or
/// not the function heeds the `Err`: nothing it wrote lands, and the
/// reservation stands where it was.
#[test]
fn a_transition_function_s_removal_of_a_carrier_with_a_reservation_fails_its_firing() {
    for depth in [0, 1] {
        for heeds in [true, false] {
            let Around {
                mut net, dock, t, ..
            } = around(vec![holding(carrier(depth))], |b, dock, _, _| {
                b.transition(
                    "Unseat",
                    (TakeArc::new(dock)
                        .reaching([Reach::new("Seats").removes_at_most_any()])
                        .named("m"),),
                    (dock.named("m").passing_on("m"),),
                    move |m: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                        let seats = m.place_ref::<Net>("Seats").expect("seats");
                        let token = m.tokens(seats.id()).next().expect("a seat").0;
                        let removed = m.net().remove(seats, token);
                        if heeds {
                            removed?;
                        }
                        Ok((m.pass_on(),))
                    },
                )
                .id()
            });
            reserve(&mut net, dock.id(), depth + 1);
            let refusal = net
                .nested_scope(dock.id(), front(&net, dock.id()), |nets| {
                    let seats = nets[0].1.place_named("Seats").unwrap();
                    let token = front(nets[0].1, seats);
                    nets[0].1.remove(seats, token).unwrap_err()
                })
                .unwrap();
            assert!(
                matches!(refusal, NetError::InFlight { reserved: true, .. }),
                "the program's: {refusal:?}"
            );

            let unseated = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
            let Some(Outcome::Failed(failed)) = unseated.outcome() else {
                panic!("depth {depth}, heeds {heeds}: {:?}", unseated.outcome());
            };
            assert_eq!(failed.kind, FailureKind::TransitionFunction);
            let error = failed
                .error
                .downcast_ref::<NetError>()
                .expect("the library's");
            assert_eq!(error.to_string(), refusal.to_string(), "depth {depth}");
            assert_eq!(net.count(dock.id()), 1, "the carrier is back");
            let seats_now = {
                let inner = net.nested(dock.id(), front(&net, dock.id())).unwrap()[0].1;
                inner.count(inner.place_named("Seats").unwrap())
            };
            assert_eq!(seats_now, 1, "nothing removed");
            assert_eq!(
                net.in_flight_summary().reserved,
                1,
                "the reservation stands"
            );
            settle(&mut net, dock.id(), depth + 1, Settle::Land);
        }
    }
}

// ----- Rule 5: a held net's reservation waits ---------------------------------------

/// A reservation in a net a firing holds, reserved or in flight, that took
/// or reads the token that carries the net or a net it is inside, is not
/// reached by the program: its scope is refused, a taken token as one the
/// place does not hold and a read one as being read, so nothing launches or
/// cancels it, at depths 0, 1 and 2. Every act of the program in a net
/// inside goes through that scope, so a setting, a press, a fire or a load
/// there is refused alike. Once the holder has ended, the reservation is
/// launched where its net is.
#[test]
fn a_reservation_in_a_net_a_firing_holds_is_not_reached_to_launch_or_cancel() {
    for depth in [0, 1, 2] {
        for takes in [true, false] {
            for reserved in [true, false] {
                let gate = Gate::new();
                let held = gate.clone();
                let Around {
                    mut net,
                    dock,
                    yard,
                    t,
                } = around(vec![carrier(depth)], move |b, dock, yard, gone| {
                    let pass = move || held.pass();
                    if takes {
                        let mut hold = b.transition(
                            "Hold",
                            (TakeArc::new(dock).named("m"),),
                            (yard.named("m").passing_on("m"),),
                            move |m: Lent<Net>| {
                                pass();
                                (m.pass_on(),)
                            },
                        );
                        if reserved {
                            hold.waits_for_launch().id()
                        } else {
                            hold.id()
                        }
                    } else {
                        let mut hold = b.transition(
                            "Hold",
                            (ReadArc::new(dock).named("m"),),
                            (gone.named("n"),),
                            move |_: &Net| {
                                pass();
                                (1u32,)
                            },
                        );
                        if reserved {
                            hold.waits_for_launch().id()
                        } else {
                            hold.id()
                        }
                    }
                });
                let place = dock.id();
                let carrier_token = front(&net, place);
                reserve(&mut net, place, depth);
                let holder = net.fire(t).unwrap().expect("named");
                assert_eq!(holder.is_reserved(), reserved);
                if !reserved {
                    gate.arrivals(1);
                }
                let case = format!("depth {depth}, takes {takes}, holder reserved {reserved}");
                for cancel in [false, true] {
                    let reached = net.nested_scope(place, carrier_token, |nets| {
                        descend(nets[0].1, depth, |worker| {
                            let work = worker.transition_named("Work").unwrap();
                            if cancel {
                                worker.cancel(work).map(drop)
                            } else {
                                worker.launch(work, Value::None).map(drop)
                            }
                        })
                    });
                    let refused = reached.expect_err(&case);
                    if takes {
                        assert!(
                            matches!(refused, NetError::NoSuchToken { .. }),
                            "{case}: {refused:?}"
                        );
                    } else {
                        assert!(
                            matches!(refused, NetError::BeingRead { .. }),
                            "{case}: {refused:?}"
                        );
                    }
                }
                assert_eq!(
                    net.in_flight_summary().reserved,
                    1 + usize::from(reserved),
                    "{case}: the reservation stands"
                );
                // The holder ends; the reservation is launched where its net is.
                gate.open();
                let ended = if reserved {
                    net.launch_with(holder.id(), Value::None, Launch::WAIT)
                        .unwrap()
                } else {
                    net.wait(std::slice::from_ref(&holder)).unwrap();
                    holder
                };
                assert!(ended.outcome().is_some_and(Outcome::landed), "{case}");
                let now = if takes { yard.id() } else { place };
                settle(&mut net, now, depth, Settle::Land);
                assert_eq!(worked(&net, now, depth), 1, "{case}");
            }
        }
    }
}

/// A firing in flight inside a carrier holds back an arc that reads it too,
/// one level deeper, and the refusal names the nets and the place, saying
/// the token would be read.
#[test]
fn a_carrier_busy_refusal_names_the_nets_and_the_place_for_a_firing_in_flight_too() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    b.port(inbox);
    b.seed(inbox, [1]);
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("x"),),
        (),
        move |_: Lent<u32>| held.pass(),
    );
    let busy = b.build().unwrap();
    let Around {
        mut net, dock, t, ..
    } = around(vec![holding(busy)], |b, dock, _, gone| {
        b.transition(
            "Peek",
            (ReadArc::new(dock).named("m"),),
            (gone.named("n"),),
            |_: &Net| (1u32,),
        )
        .id()
    });
    let working = in_worker(&mut net, dock.id(), 1, |worker| {
        let work = worker.transition_named("Work").unwrap();
        worker.fire(work).unwrap().expect("named")
    })
    .unwrap();
    gate.arrivals(1);
    let (carried, worker) = ids(&net, dock.id(), 1);
    let refused = net.fire(t).unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::CarrierBusy {
                reserved: false,
                token_use: TokenUse::Read,
                names,
                ..
            } if names.carrier == Some(format!("{carried:?}"))
        ),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "transition \"Peek\" waits for a free token: a firing of transition \"Work\" is in \
             flight in net \"{worker:?}\", a net inside net \"{carried:?}\", which a token it \
             would read at place \"Dock\" carries, until it lands, and a token whose net, at any \
             depth, has a firing in flight is taken only by an arc that only passes its tokens \
             on, of a transition that has one try and does not wait for its launch. Fire it \
             again once that firing has landed"
        )
    );
    gate.open();
    in_worker(&mut net, dock.id(), 1, |worker| {
        worker.wait(&[working]).map(drop)
    })
    .unwrap()
    .unwrap();
    let peeked = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
    assert!(peeked.outcome().is_some_and(Outcome::landed));
}

/// So with a firing between its tries there (`rules/nets-inside-nets.md` 15).
#[test]
fn a_transition_function_s_removal_of_a_carrier_with_a_firing_between_tries_is_refused() {
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("In");
    b.seed(jobs, [1]);
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("x"),),
        (),
        |_: Lent<u32>| Err::<(), _>(std::fmt::Error),
    )
    .tries(2)
    .wait_between_tries(petritype::Timing::after(std::time::Duration::from_secs(
        3_600,
    )))
    .inline();
    let carrier = holding(b.build().unwrap());
    let Around {
        mut net, dock, t, ..
    } = around(vec![carrier], |b, dock, _, _| {
        b.transition(
            "Unseat",
            (TakeArc::new(dock)
                .reaching([Reach::new("Seats").removes_at_most_any()])
                .named("m"),),
            (dock.named("m").passing_on("m"),),
            |m: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let seats = m.place_ref::<Net>("Seats").expect("seats");
                let token = m.tokens(seats.id()).next().expect("a seat").0;
                m.net().remove(seats, token)?;
                Ok((m.pass_on(),))
            },
        )
        .id()
    });
    let trying = in_worker(&mut net, dock.id(), 1, |worker| {
        let work = worker.transition_named("Work").unwrap();
        worker.fire(work).unwrap().expect("named")
    })
    .unwrap();
    assert!(trying.is_between_tries());

    let unseated = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
    let Some(Outcome::Failed(failed)) = unseated.outcome() else {
        panic!("{:?}", unseated.outcome());
    };
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    let error = failed.error.downcast_ref::<NetError>();
    let error = error.expect("the library's");
    assert!(matches!(error, NetError::InFlight { .. }), "{error:?}");
    assert!(error.to_string().contains("between tries"), "{error}");
    assert!(trying.is_between_tries(), "it stands where it was");
}
