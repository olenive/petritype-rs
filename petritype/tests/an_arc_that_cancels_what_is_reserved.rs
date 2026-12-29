//! An arc that takes may declare that it cancels what is reserved in the
//! nets of the tokens it takes ([`TakeArc::cancels_reserved`]). It is not
//! held back by a firing reserved inside such a token, at any depth, and a
//! firing in flight there still makes the token in use. As its firing lands,
//! once every check has passed and before anything lands, every firing
//! reserved in the nets of every token it took is cancelled, whether the
//! token is consumed or passed on, each told before the firing's `Landed`;
//! a firing that fails cancels nothing. Only an arc that takes, on a place
//! of nets, may declare it.

use crate::support;

use std::sync::{Arc, Mutex};

use petritype::control::Value;
use petritype::{
    ArcInfo, BuildError, Event, FailureKind, Firing, Launch, Lent, Net, NetBuilder, NetError,
    Outcome, PassOn, PathStep, PlaceId, PlaceRef, Reach, ReadArc, ResetArc, Stepping, TakeArc,
    TokenId, TransitionId,
};
use support::gate::Gate;

/// A worker: `In`, holding 1 and 2, and `Out`, both ports, and `Work`, which
/// waits for its launch and moves a number from `In` to `Out`, two at once,
/// its transition function inline.
fn worker() -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.port(out);
    b.seed(inbox, [1, 2]);
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("x"),),
        (out.named("y").passing_on("x"),),
        |x: Lent<u32>| (x.pass_on(),),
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

/// A worker `depth` levels inside the net it returns.
fn carrier(depth: usize) -> Net {
    (0..depth).fold(worker(), |inner, _| holding(inner))
}

/// The net around: `Dock`, holding `carriers`, and `Yard`, both of nets and
/// passive, and `Gone`, of numbers; exposed. `declare` declares its
/// transitions and gives the one a test fires.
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

/// `Eat`: takes a carrier from `Dock`, cancelling what is reserved in it
/// with `cancels`, and consumes it.
fn eating(
    cancels: bool,
) -> impl FnOnce(&mut NetBuilder, PlaceRef<Net>, PlaceRef<Net>, PlaceRef<u32>) -> TransitionId {
    move |b, dock, _, gone| {
        let arc = TakeArc::new(dock);
        let arc = if cancels { arc.cancels_reserved() } else { arc };
        b.transition(
            "Eat",
            (arc.named("m"),),
            (gone.named("n"),),
            |_: Lent<Net>| (1u32,),
        )
        .id()
    }
}

/// `Haul`: takes a carrier from `Dock`, cancelling what is reserved in it,
/// and passes it on to `Yard`.
fn hauling(
    b: &mut NetBuilder,
    dock: PlaceRef<Net>,
    yard: PlaceRef<Net>,
    _: PlaceRef<u32>,
) -> TransitionId {
    b.transition(
        "Haul",
        (TakeArc::new(dock).cancels_reserved().named("m"),),
        (yard.named("m").passing_on("m"),),
        |m: Lent<Net>| (m.pass_on(),),
    )
    .id()
}

fn front(net: &Net, place: PlaceId) -> TokenId {
    net.tokens(place).next().expect("a carrier").0
}

/// Calls `f` with the worker `depth` levels inside `net`.
fn descend<R>(net: &mut Net, depth: usize, f: impl FnOnce(&mut Net) -> R) -> R {
    if depth == 0 {
        return f(net);
    }
    let seats = net.place_named("Seats").expect("a net that holds");
    let token = front(net, seats);
    net.nested_scope(seats, token, |nets| descend(nets[0].1, depth - 1, f))
        .expect("the program reaches the net inside")
}

/// Calls `f` with the worker `depth` levels inside the token `token` of
/// `place`.
fn in_worker<R>(
    net: &mut Net,
    (place, token): (PlaceId, TokenId),
    depth: usize,
    f: impl FnOnce(&mut Net) -> R,
) -> R {
    net.nested_scope(place, token, |nets| descend(nets[0].1, depth, f))
        .expect("the carrier is there")
}

/// The worker `depth` levels inside the token `token` of `place`.
fn worker_in(net: &Net, (place, token): (PlaceId, TokenId), depth: usize) -> &Net {
    let mut inner = net.nested(place, token).unwrap()[0].1;
    for _ in 0..depth {
        let seats = inner.place_named("Seats").unwrap();
        inner = inner.nested(seats, front(inner, seats)).unwrap()[0].1;
    }
    inner
}

/// Reserves `Work` `times` times in the worker `depth` levels inside the
/// token `token` of `place`.
fn reserve(net: &mut Net, at: (PlaceId, TokenId), depth: usize, times: usize) -> Vec<Firing> {
    in_worker(net, at, depth, |worker| {
        let work = worker.transition_named("Work").unwrap();
        (0..times)
            .map(|_| worker.fire(work).unwrap().expect("named"))
            .collect()
    })
}

/// What an observer heard: each end, with its path.
type Heard = Arc<Mutex<Vec<(Vec<PathStep>, String)>>>;

/// That `firing` ended cancelled.
fn cancelled(firing: &Firing) -> bool {
    matches!(
        firing.outcome(),
        Some(Outcome::Failed(failed)) if failed.kind == FailureKind::Cancelled
    )
}

/// The numbers of `place` of `net`, oldest first.
fn numbers(net: &Net, place: &str) -> Vec<u32> {
    let place = net.place_named(place).unwrap();
    net.tokens(place)
        .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
        .collect()
}

/// An event with the way down to it: what the record keeps, unwrapped.
fn unwrapped(event: &Event) -> (Vec<(PlaceId, TokenId)>, &Event) {
    let mut way = Vec::new();
    let mut event = event;
    while let Event::Nested {
        place,
        token,
        event: inner,
        ..
    } = event
    {
        way.push((*place, *token));
        event = inner;
    }
    (way, event)
}

// ----- Rule 1: the declaration ------------------------------------------------------

/// A take arc, a list and the arc that takes all may declare it; the arc
/// carries it, and every other arc carries false.
#[test]
fn an_arc_that_takes_declares_that_it_cancels_what_is_reserved() {
    let mut b = NetBuilder::new();
    let dock = b.place_nested::<Net>("Dock");
    let shelf = b.place_nested::<Net>("Shelf");
    let gone = b.place::<u32>("Gone");
    b.transition(
        "Each",
        (
            TakeArc::new(dock).cancels_reserved().named("one"),
            TakeArc::new(dock)
                .list_of(2)
                .cancels_reserved()
                .named("two"),
            ReadArc::new(shelf).named("peek"),
        ),
        (gone.named("n"),),
        |_: Lent<Net>, _: Vec<Lent<Net>>, _: &Net| (1u32,),
    );
    b.transition(
        "All",
        (ResetArc::new(dock)
            .at_least(1)
            .cancels_reserved()
            .named("all"),),
        (gone.named("n"),),
        |_: Vec<Lent<Net>>| (1u32,),
    );
    b.transition(
        "Plain",
        (TakeArc::new(dock).named("plain"),),
        (gone.named("n"),),
        |_: Lent<Net>| (1u32,),
    );
    let net = b.build().unwrap();
    let declared: Vec<(String, bool)> = net
        .arcs()
        .filter_map(|arc| match arc {
            ArcInfo::Input {
                name,
                cancels_reserved,
                ..
            } => Some((name, cancels_reserved)),
            _ => None,
        })
        .collect();
    assert_eq!(
        declared,
        [
            ("one".to_owned(), true),
            ("two".to_owned(), true),
            ("peek".to_owned(), false),
            ("all".to_owned(), true),
            ("plain".to_owned(), false),
        ]
    );
}

/// The build refuses it on a place that holds no nets, at a port too, and
/// takes it at a port whose place holds nets.
#[test]
fn the_build_refuses_it_on_a_place_that_holds_no_nets() {
    let mut b = NetBuilder::new();
    let crates = b.place::<u32>("Crates");
    let gone = b.place::<u32>("Gone");
    b.transition(
        "Eat",
        (TakeArc::new(crates).cancels_reserved().named("m"),),
        (gone.named("n"),),
        |_: Lent<u32>| (1u32,),
    );
    let refused = b.build().unwrap_err();
    assert!(
        matches!(&refused, BuildError::CancelsReservedInNoNets { transition, arc, place, .. }
            if transition == "Eat" && arc == "m" && place == "Crates"),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "the input arc \"m\" from \"Crates\" to transition \"Eat\" declares cancels_reserved, \
         but its place holds no nets: it cancels the firings reserved in the nets a nested \
         place's tokens carry. Leave the declaration out, or take from a nested place"
    );

    for nested in [false, true] {
        let mut b = NetBuilder::new();
        if nested {
            let bay = b.place_nested::<Net>("Bay");
            b.port(bay);
        } else {
            let bay = b.place::<u32>("Bay");
            b.port(bay);
        }
        let hangar = b.build().unwrap();
        let mut b = NetBuilder::new();
        let hangar = b.subnet_place("Hangar", hangar);
        let gone = b.place::<u32>("Gone");
        if nested {
            let bay = b.port_of::<Net>(hangar, "Bay");
            b.transition(
                "Eat",
                (TakeArc::new(bay).cancels_reserved().named("m"),),
                (gone.named("n"),),
                |_: Lent<Net>| (1u32,),
            );
            b.build().expect("a port whose place holds nets");
        } else {
            let bay = b.port_of::<u32>(hangar, "Bay");
            b.transition(
                "Eat",
                (TakeArc::new(bay).cancels_reserved().named("m"),),
                (gone.named("n"),),
                |_: Lent<u32>| (1u32,),
            );
            assert!(matches!(
                b.build(),
                Err(BuildError::CancelsReservedInNoNets { .. })
            ));
        }
    }
}

// ----- Rule 2: what it lets through -------------------------------------------------

/// Declared, the arc is not held back by a reservation inside the carrier,
/// at depth 0 and one level deeper; the same arc without the declaration
/// waits.
#[test]
fn it_is_not_held_back_by_a_reservation_and_the_same_arc_without_it_waits() {
    for depth in [0, 1] {
        for cancels in [true, false] {
            let Around {
                mut net, dock, t, ..
            } = around(vec![carrier(depth)], eating(cancels));
            let at = (dock.id(), front(&net, dock.id()));
            reserve(&mut net, at, depth, 1);
            let status = net.transition_status(t).unwrap();
            assert_eq!(
                status.enabling_degree,
                u32::from(cancels),
                "depth {depth}, cancels {cancels}"
            );
            assert_eq!(status.waiting_for_free_token, !cancels);
            if !cancels {
                assert!(matches!(
                    net.fire(t),
                    Err(NetError::CarrierBusy { reserved: true, .. })
                ));
            }
        }
    }
}

/// A firing in flight inside the carrier still makes it in use, at depth 0
/// and one level deeper: refused in the in-flight words, and free once it
/// lands. Of two carriers, one reserved and one in flight, the refusal names
/// the firing in flight.
#[test]
fn a_firing_in_flight_inside_still_holds_it_back() {
    let busy = |gate: &Gate| {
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
        b.build().unwrap()
    };
    for depth in [0, 1] {
        let gate = Gate::new();
        let inner = (0..depth).fold(busy(&gate), |inner, _| holding(inner));
        let Around {
            mut net, dock, t, ..
        } = around(vec![inner], eating(true));
        let at = (dock.id(), front(&net, dock.id()));
        let working = in_worker(&mut net, at, depth, |worker| {
            let work = worker.transition_named("Work").unwrap();
            worker.fire(work).unwrap().expect("named")
        });
        gate.arrivals(1);
        assert_eq!(
            net.transition_status(t).unwrap().enabling_degree,
            0,
            "depth {depth}"
        );
        let refused = net.fire(t).unwrap_err();
        assert!(
            matches!(
                &refused,
                NetError::CarrierBusy {
                    reserved: false,
                    ..
                }
            ),
            "{refused:?}"
        );
        assert!(
            refused.to_string().contains("is in flight in net"),
            "{refused}"
        );
        gate.open();
        in_worker(&mut net, at, depth, |worker| {
            worker.wait(&[working]).map(drop)
        })
        .unwrap();
        let eaten = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
        assert!(eaten.outcome().is_some_and(Outcome::landed));
    }

    // Two carriers for one arc: the older reserved, the newer in flight.
    let gate = Gate::new();
    let Around {
        mut net, dock, t, ..
    } = around(vec![worker(), busy(&gate)], |b, dock, _, gone| {
        b.transition(
            "Pair",
            (TakeArc::new(dock)
                .list_of(2)
                .cancels_reserved()
                .named("two"),),
            (gone.named("n"),),
            |_: Vec<Lent<Net>>| (1u32,),
        )
        .id()
    });
    let tokens: Vec<TokenId> = net.tokens(dock.id()).map(|(token, _)| token).collect();
    reserve(&mut net, (dock.id(), tokens[0]), 0, 1);
    let working = in_worker(&mut net, (dock.id(), tokens[1]), 0, |busy| {
        let work = busy.transition_named("Work").unwrap();
        busy.fire(work).unwrap().expect("named")
    });
    gate.arrivals(1);
    let refused = net.fire(t).unwrap_err();
    assert!(
        matches!(&refused, NetError::CarrierBusy { reserved: false, path, .. }
            if path[0] == PathStep::Token { place: dock.id(), token: tokens[1], net: String::new() }),
        "{refused:?}"
    );
    gate.open();
    in_worker(&mut net, (dock.id(), tokens[1]), 0, |busy| {
        busy.wait(&[working]).map(drop)
    })
    .unwrap();
}

// ----- Rules 3 and 4: when it cancels, and what is told -----------------------------

/// A consuming take cancels both reservations in the carrier's worker, at
/// depth 0 and one level deeper: their handles end cancelled, and each
/// `Failed` is told, under the place the carrier was taken from, before the
/// firing's `Landed`, in the record and to an observer around.
#[test]
fn a_consuming_take_cancels_every_reservation_inside_and_tells_it_before_its_landing() {
    for depth in [0, 1] {
        let Around {
            mut net, dock, t, ..
        } = around(vec![carrier(depth)], eating(true));
        let at = (dock.id(), front(&net, dock.id()));
        let reserved = reserve(&mut net, at, depth, 2);
        let heard: Heard = Arc::default();
        let hears = Arc::clone(&heard);
        net.observe(move |event: &Event, path: &[PathStep], _: &Net| {
            let what = match event {
                Event::Failed { kind, .. } => format!("failed {kind:?}"),
                Event::Landed { .. } => "landed".to_owned(),
                _ => return,
            };
            hears.lock().unwrap().push((path.to_vec(), what));
        });
        net.record_events(true);
        let eaten = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
        assert!(
            eaten.outcome().is_some_and(Outcome::landed),
            "depth {depth}"
        );
        assert!(reserved.iter().all(cancelled), "depth {depth}");
        assert_eq!(net.count(dock.id()), 0, "the carrier is consumed");
        assert_eq!(net.in_flight_summary().reserved, 0);

        let events: Vec<Event> = net.drain_events().collect();
        let ends: Vec<(Vec<(PlaceId, TokenId)>, String)> = events
            .iter()
            .filter_map(|event| {
                let (way, inner) = unwrapped(event);
                match inner {
                    Event::Failed { firing, kind, .. } => {
                        Some((way, format!("failed {} {kind:?}", firing)))
                    }
                    Event::Landed { .. } => Some((way, "landed".to_owned())),
                    _ => None,
                }
            })
            .collect();
        let mut way = vec![at];
        if depth == 1 {
            // One level deeper: the worker's token in the carrier's `Seats`.
            let carried = &events
                .iter()
                .find_map(|event| match event {
                    Event::Nested { event, .. } => match &**event {
                        Event::Nested { place, token, .. } => Some((*place, *token)),
                        _ => None,
                    },
                    _ => None,
                })
                .expect("told one level deeper");
            way.push(*carried);
        }
        assert_eq!(
            ends,
            [
                (
                    way.clone(),
                    format!("failed {} Cancelled", reserved[0].id())
                ),
                (
                    way.clone(),
                    format!("failed {} Cancelled", reserved[1].id())
                ),
                (Vec::new(), "landed".to_owned()),
            ],
            "depth {depth}"
        );
        let heard = heard.lock().unwrap().clone();
        assert_eq!(heard.len(), 3, "{heard:?}");
        assert_eq!(heard[2], (Vec::new(), "landed".to_owned()));
        for (path, what) in &heard[..2] {
            assert_eq!(what, "failed Cancelled");
            assert_eq!(path.len(), depth + 1);
            assert_eq!(
                path[0],
                PathStep::Token {
                    place: dock.id(),
                    token: at.1,
                    net: String::new()
                }
            );
        }
    }
}

/// `Lodge`: a port `Seats` holding `inner`, and `Tend`, which waits for its
/// launch and takes from `Chores`, holding one.
fn lodge(inner: Net) -> Net {
    let mut b = NetBuilder::new();
    let seats = b.place_nested::<Net>("Seats");
    let chores = b.place::<u32>("Chores");
    let done = b.place::<u32>("Done");
    b.port(seats);
    b.seed(seats, [inner]);
    b.seed(chores, [1]);
    b.transition(
        "Tend",
        (TakeArc::new(chores).named("c"),),
        (done.named("d").passing_on("c"),),
        |c: Lent<u32>| (c.pass_on(),),
    )
    .waits_for_launch();
    b.build().unwrap()
}

/// The arc that takes all cancels in order: each carrier in the order
/// taken, in each net its own reservations first, by id, then the nets
/// inside it.
#[test]
fn the_arc_that_takes_all_cancels_carrier_by_carrier_each_net_before_the_nets_inside() {
    let Around {
        mut net, dock, t, ..
    } = around(vec![lodge(worker()), worker()], |b, dock, _, gone| {
        b.transition(
            "Clear",
            (ResetArc::new(dock).cancels_reserved().named("all"),),
            (gone.named("n"),),
            |_: Vec<Lent<Net>>| (1u32,),
        )
        .id()
    });
    let tokens: Vec<TokenId> = net.tokens(dock.id()).map(|(token, _)| token).collect();
    let inner = reserve(&mut net, (dock.id(), tokens[0]), 1, 2);
    let tend = in_worker(&mut net, (dock.id(), tokens[0]), 0, |lodge| {
        let tend = lodge.transition_named("Tend").unwrap();
        lodge.fire(tend).unwrap().expect("named")
    });
    let second = reserve(&mut net, (dock.id(), tokens[1]), 0, 1);
    net.record_events(true);
    let cleared = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
    assert!(cleared.outcome().is_some_and(Outcome::landed));
    assert!(cancelled(&tend) && inner.iter().all(cancelled) && cancelled(&second[0]));
    let told: Vec<(usize, TokenId, String)> = net
        .drain_events()
        .filter_map(|event| {
            let (way, inner) = unwrapped(&event);
            match inner {
                Event::Failed { firing, .. } => {
                    Some((way.len(), way[0].1, format!("failed {}", firing)))
                }
                Event::Landed { .. } => Some((0, tokens[0], "landed".to_owned())),
                _ => None,
            }
        })
        .collect();
    assert_eq!(
        told,
        [
            (1, tokens[0], format!("failed {}", tend.id())),
            (2, tokens[0], format!("failed {}", inner[0].id())),
            (2, tokens[0], format!("failed {}", inner[1].id())),
            (1, tokens[1], format!("failed {}", second[0].id())),
            (0, tokens[0], "landed".to_owned()),
        ]
    );
}

/// `Shuttle`: a port `Seats` holding a worker, and `Move`, which waits for
/// its launch and passes a carrier from `Seats` on to `Bay`.
fn shuttle() -> Net {
    let mut b = NetBuilder::new();
    let seats = b.place_nested::<Net>("Seats");
    let bay = b.place_nested::<Net>("Bay");
    b.port(seats);
    b.seed(seats, [worker()]);
    b.transition(
        "Move",
        (TakeArc::new(seats).named("w"),),
        (bay.named("w").passing_on("w"),),
        |w: Lent<Net>| (w.pass_on(),),
    )
    .waits_for_launch();
    b.build().unwrap()
}

/// A reservation that took a carrier puts it back as it is cancelled, and
/// the reservations in that carrier's net are cancelled after it.
#[test]
fn a_reservation_that_took_a_carrier_is_cancelled_then_the_ones_inside_it() {
    let Around {
        mut net,
        dock,
        yard,
        t,
    } = around(vec![shuttle()], hauling);
    let at = (dock.id(), front(&net, dock.id()));
    let inner = reserve(&mut net, at, 1, 1);
    let moving = in_worker(&mut net, at, 0, |shuttle| {
        let moves = shuttle.transition_named("Move").unwrap();
        shuttle
            .fire(moves)
            .unwrap()
            .expect("a carrier with a reservation is moved")
    });
    net.record_events(true);
    let hauled = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
    assert!(hauled.outcome().is_some_and(Outcome::landed));
    assert!(cancelled(&moving) && cancelled(&inner[0]));
    let order: Vec<String> = net
        .drain_events()
        .filter_map(|event| match unwrapped(&event) {
            (way, Event::Failed { firing, .. }) => Some(format!("{} {}", way.len(), firing)),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        [format!("1 {}", moving.id()), format!("2 {}", inner[0].id())]
    );
    let arrived = (yard.id(), front(&net, yard.id()));
    assert_eq!(
        numbers(worker_in(&net, arrived, 1), "In"),
        [1, 2],
        "its token back"
    );
    assert_eq!(
        net.in_flight_summary().reserved,
        0,
        "nothing reserved is left"
    );
}

/// A take that passes the carrier on cancels what is reserved in it, at
/// depth 0 and one level deeper: the token arrives, the reservations'
/// tokens are back, told under the place it was taken from, and the net
/// reserves again where it arrived.
#[test]
fn a_take_that_passes_on_cancels_and_the_net_reserves_again_where_it_arrives() {
    for depth in [0, 1] {
        let Around {
            mut net,
            dock,
            yard,
            t,
        } = around(vec![carrier(depth)], hauling);
        let at = (dock.id(), front(&net, dock.id()));
        let reserved = reserve(&mut net, at, depth, 2);
        net.record_events(true);
        let hauled = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
        assert!(hauled.outcome().is_some_and(Outcome::landed));
        assert!(reserved.iter().all(cancelled), "depth {depth}");
        let failed_at: Vec<(PlaceId, TokenId)> = net
            .drain_events()
            .filter_map(|event| match unwrapped(&event) {
                (way, Event::Failed { .. }) => Some(way[0]),
                _ => None,
            })
            .collect();
        assert_eq!(failed_at, [at, at], "told where it was taken from");
        let arrived = (yard.id(), front(&net, yard.id()));
        assert_eq!(numbers(worker_in(&net, arrived, depth), "In"), [1, 2]);
        assert_eq!(net.in_flight_summary().reserved, 0);
        let again = reserve(&mut net, arrived, depth, 1);
        assert!(again[0].is_reserved(), "it reserves where it arrived");
    }
}

/// The transition function's writes into a carried net land after the
/// cancel: a token the reservation took is back where it stood, and the
/// function's put is newest.
#[test]
fn the_transition_function_s_writes_land_after_the_cancel() {
    let Around {
        mut net,
        dock,
        yard,
        t,
    } = around(vec![worker()], |b, dock, yard, _| {
        b.transition(
            "Refill",
            (TakeArc::new(dock)
                .cancels_reserved()
                .reaching([Reach::new("In").at_most(1)])
                .named("m"),),
            (yard.named("m").passing_on("m"),),
            |m: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let inbox = m.place_ref::<u32>("In").expect("in");
                m.net().put(inbox, 9)?;
                Ok((m.pass_on(),))
            },
        )
        .id()
    });
    let at = (dock.id(), front(&net, dock.id()));
    let reserved = reserve(&mut net, at, 0, 1);
    let refilled = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
    assert!(
        refilled.outcome().is_some_and(Outcome::landed),
        "{:?}",
        refilled.outcome()
    );
    assert!(cancelled(&reserved[0]));
    let arrived = (yard.id(), front(&net, yard.id()));
    assert_eq!(numbers(worker_in(&net, arrived, 0), "In"), [1, 2, 9]);
}

/// A firing that fails cancels nothing, by its transition function or by
/// its result: the carrier is back with its reservation standing, which is
/// then launched.
#[test]
fn a_firing_that_fails_cancels_nothing() {
    for by_function in [true, false] {
        let Around {
            mut net, dock, t, ..
        } = around(vec![worker()], move |b, dock, _, gone| {
            b.transition(
                "Spoil",
                (TakeArc::new(dock).cancels_reserved().named("m"),),
                (gone.named("n").at_least(2).at_most(3),),
                move |_: Lent<Net>| -> Result<(Vec<u32>,), std::fmt::Error> {
                    if by_function {
                        return Err(std::fmt::Error);
                    }
                    Ok((vec![1],))
                },
            )
            .id()
        });
        let at = (dock.id(), front(&net, dock.id()));
        let reserved = reserve(&mut net, at, 0, 1);
        let spoiled = net.fire_with(t, Launch::WAIT).unwrap().expect("named");
        let Some(Outcome::Failed(failed)) = spoiled.outcome() else {
            panic!("by function {by_function}: {:?}", spoiled.outcome());
        };
        assert_eq!(
            failed.kind,
            if by_function {
                FailureKind::TransitionFunction
            } else {
                FailureKind::Unplaced
            }
        );
        assert!(
            reserved[0].is_reserved(),
            "by function {by_function}: it stands"
        );
        assert_eq!(net.in_flight_summary().reserved, 1);
        let at = (dock.id(), front(&net, dock.id()));
        let launched = in_worker(&mut net, at, 0, |worker| {
            worker.launch_with(reserved[0].id(), Value::None, Launch::WAIT)
        })
        .unwrap();
        assert!(launched.outcome().is_some_and(Outcome::landed));
    }
}

// ----- The deep cancel --------------------------------------------------------------

/// `cancel_in_flight` leaves nothing reserved or in flight: a reservation
/// inside a carrier that a reserved firing holds, by taking it (cancelling
/// and consuming, or passing it on) or by reading it, in the carried net or
/// one level deeper, is cancelled after the firing that held it, and told
/// where the carrier stands again.
#[test]
fn a_deep_cancel_cancels_a_reservation_inside_a_carrier_a_firing_holds() {
    for depth in [0, 1] {
        for how in ["consumes", "passes on", "reads"] {
            let case = format!("depth {depth}, {how}");
            let Around {
                mut net, dock, t, ..
            } = around(vec![carrier(depth)], move |b, dock, yard, gone| match how {
                "consumes" => b
                    .transition(
                        "Hold",
                        (TakeArc::new(dock).cancels_reserved().named("m"),),
                        (gone.named("n"),),
                        |_: Lent<Net>| (1u32,),
                    )
                    .waits_for_launch()
                    .id(),
                "passes on" => b
                    .transition(
                        "Hold",
                        (TakeArc::new(dock).named("m"),),
                        (yard.named("m").passing_on("m"),),
                        |m: Lent<Net>| (m.pass_on(),),
                    )
                    .waits_for_launch()
                    .id(),
                _ => b
                    .transition(
                        "Hold",
                        (ReadArc::new(dock).named("m"),),
                        (gone.named("n"),),
                        |_: &Net| (1u32,),
                    )
                    .waits_for_launch()
                    .id(),
            });
            let at = (dock.id(), front(&net, dock.id()));
            let inner = reserve(&mut net, at, depth, 1);
            let holder = net.fire(t).unwrap().expect("named");
            assert!(holder.is_reserved(), "{case}");
            net.record_events(true);
            let ended = net.cancel_in_flight();
            let names: Vec<String> = ended
                .iter()
                .map(|firing| {
                    if firing.path().is_empty() {
                        assert_eq!(firing.transition(), t);
                        "Hold".to_owned()
                    } else {
                        assert_eq!(firing.path().len(), depth + 1);
                        "Work".to_owned()
                    }
                })
                .collect();
            assert_eq!(names, ["Hold", "Work"], "{case}");
            assert!(cancelled(&holder) && cancelled(&inner[0]), "{case}");
            assert_eq!(net.in_flight_summary().reserved, 0, "{case}");
            assert_eq!(net.in_flight_summary().in_flight, 0, "{case}");
            let at = (dock.id(), front(&net, dock.id()));
            assert_eq!(numbers(worker_in(&net, at, depth), "In"), [1, 2], "{case}");
            let told: Vec<(Vec<(PlaceId, TokenId)>, String)> = net
                .drain_events()
                .filter_map(|event| match unwrapped(&event) {
                    (way, Event::Failed { kind, .. }) => Some((way, format!("{kind:?}"))),
                    _ => None,
                })
                .collect();
            assert_eq!(told.len(), 2, "{case}: {told:?}");
            assert_eq!(told[0], (Vec::new(), "Cancelled".to_owned()), "{case}");
            assert_eq!(told[1].0.len(), depth + 1, "{case}");
            assert_eq!(told[1].0[0], at, "{case}: where the carrier stands again");
        }
    }
}

/// `cancel_in_flight` goes depth first: a net and everything inside it
/// before the next net beside it, the record telling them in that order.
#[test]
fn a_deep_cancel_goes_depth_first() {
    let Around { mut net, dock, .. } =
        around(vec![holding(worker()), worker()], |b, _, _, gone| {
            b.transition("Idle", (ReadArc::new(gone).named("g"),), (), |_: &u32| {})
                .id()
        });
    let tokens: Vec<TokenId> = net.tokens(dock.id()).map(|(token, _)| token).collect();
    let deeper = reserve(&mut net, (dock.id(), tokens[0]), 1, 1);
    let beside = reserve(&mut net, (dock.id(), tokens[1]), 0, 1);
    net.record_events(true);
    let ended = net.cancel_in_flight();
    assert_eq!(
        ended
            .iter()
            .map(|firing| (firing.path().len(), firing.id()))
            .collect::<Vec<_>>(),
        [(2, deeper[0].id()), (1, beside[0].id())]
    );
    let told: Vec<usize> = net
        .drain_events()
        .filter_map(|event| match unwrapped(&event) {
            (way, Event::Failed { .. }) => Some(way.len()),
            _ => None,
        })
        .collect();
    assert_eq!(told, [2, 1]);
}
