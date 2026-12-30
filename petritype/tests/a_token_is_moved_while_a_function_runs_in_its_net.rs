//! An arc that only passes its tokens on takes a token while a function
//! runs in a net the token carries, at any depth, where its transition has
//! one try and does not wait for its launch; every other arc waits
//! (`rules/enabling.md` 8). While the moving firing has the token, or its
//! abandoned function keeps it, nothing lands or fails in those nets, and
//! the function inside runs on; then the work lands in the net where the
//! token is (`rules/nets-inside-nets.md` 20). A player carries a net whose
//! `Load` runs at a gate; `Assign` moves the player from `Waiting` to
//! `Lobby`. No test sleeps: functions wait at gates, and time is moved by
//! hand.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal, RunSummary};
use petritype::{
    Clock, DeadlinePassed, EndReason, Event, FailureKind, Firing, HeldBackBy, HolderState, Lent,
    Loan, ManualTime, Net, NetBuilder, NetError, Outcome, PassOn, PlaceId, PlaceRef, Reach,
    ReadArc, ReadLoan, ResetArc, Stepping, SurveyArc, TakeArc, TimedOut, Timing, TransitionBuilder,
    TransitionId, WaitedFor, WaitedForKind, Waiting,
};

use crate::support;
use support::executors::{Dropped, Pool, Signal};
use support::gate::{Gate, Returns, patiently};
use support::held::{MINUTE, nine};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A net whose `Load` takes from `Ask`, holding `asks`, a port, passes
/// `gate` and puts what it took into `Data`, a port.
fn player_with(gate: &Gate, asks: &[u32], declare: impl FnOnce(&mut TransitionBuilder<'_>)) -> Net {
    let mut b = NetBuilder::new();
    let ask = b.place::<u32>("Ask");
    let data = b.place::<u32>("Data");
    b.port(ask);
    b.port(data);
    #[cfg(feature = "serde")]
    {
        b.serializable(ask);
        b.serializable(data);
    }
    b.seed(ask, asks.iter().copied());
    let gate = gate.clone();
    let mut load = b.transition(
        "Load",
        (TakeArc::new(ask).named("x"),),
        (data.named("y"),),
        move |x: Lent<u32>| {
            gate.pass();
            (*x,)
        },
    );
    declare(&mut load);
    b.build().unwrap()
}

fn player(gate: &Gate) -> Net {
    player_with(gate, &[1], |_| {})
}

/// `inner`, `depth` levels inside the net this gives, each in `Seats`.
fn deeper(inner: Net, depth: usize) -> Net {
    (0..depth).fold(inner, |inner, _| {
        let mut b = NetBuilder::new();
        let seats = b.place_nested::<Net>("Seats");
        b.port(seats);
        b.stepping(seats, Stepping::TakeTurns);
        b.seed(seats, [inner]);
        b.build().unwrap()
    })
}

/// The places of a hall: the player's, the lobby `Assign` moves it to, and
/// one of numbers.
#[derive(Clone, Copy)]
struct Places {
    waiting: PlaceRef<Net>,
    lobby: PlaceRef<Net>,
    out: PlaceRef<u32>,
}

/// A net where the players wait, with a lobby, both passive unless `declare`
/// says otherwise, so that only the program fires the players' nets.
fn hall(players: Vec<Net>, declare: impl FnOnce(&mut NetBuilder, Places)) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let places = Places {
        waiting: b.place_nested::<Net>("Waiting"),
        lobby: b.place_nested::<Net>("Lobby"),
        out: b.place::<u32>("Out"),
    };
    b.stepping(places.waiting, Stepping::Passive);
    b.stepping(places.lobby, Stepping::Passive);
    #[cfg(feature = "serde")]
    {
        b.serializable(places.waiting);
        b.serializable(places.lobby);
        b.serializable(places.out);
    }
    b.seed(places.waiting, players);
    declare(&mut b, places);
    b.build().unwrap()
}

/// `Assign`, which moves the player once it has passed `gate`.
fn assign<'b>(b: &'b mut NetBuilder, places: Places, gate: &Gate) -> TransitionBuilder<'b> {
    let gate = gate.clone();
    b.transition(
        "Assign",
        (TakeArc::new(places.waiting).named("x"),),
        (places.lobby.named("q").passing_on("x"),),
        move |x: Lent<Net>| {
            gate.pass();
            (x.pass_on(),)
        },
    )
}

/// The hall with one player and `Assign`, inline.
fn slipping(player: Net) -> Net {
    hall(vec![player], |b, places| {
        assign(b, places, &Gate::opened()).inline();
    })
}

fn place(net: &Net, name: &str) -> PlaceId {
    net.place_named(name).unwrap()
}

fn count(net: &Net, name: &str) -> usize {
    net.count(place(net, name))
}

/// Calls `f` with the net the last token of `place` carries, or, with more
/// names, the one down that way.
fn at<R>(net: &mut Net, way: &[&str], f: impl FnOnce(&mut Net) -> R) -> R {
    let Some((first, rest)) = way.split_first() else {
        return f(net);
    };
    let at_place = place(net, first);
    if net.subnet(at_place).is_some() {
        return net
            .subnet_scope(at_place, |inner| at(inner, rest, f))
            .unwrap();
    }
    let token = net.tokens(at_place).last().expect("a token").0;
    net.nested_scope(at_place, token, |nets| at(nets[0].1, rest, f))
        .unwrap()
}

fn try_fire(net: &mut Net, name: &str) -> Result<Firing, NetError> {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).map(|fired| fired.expect("named"))
}

fn fire(net: &mut Net, name: &str) -> Firing {
    try_fire(net, name).unwrap()
}

/// `Load` launched in the net at `way`.
fn load(net: &mut Net, way: &[&str]) -> Firing {
    at(net, way, |player| fire(player, "Load"))
}

fn landed(firing: &Firing) -> bool {
    firing.outcome().is_some_and(Outcome::landed)
}

fn kind(firing: &Firing) -> Option<FailureKind> {
    Some(firing.outcome()?.failure()?.kind)
}

fn degree(net: &Net, name: &str) -> (u32, bool) {
    let transition = net.transition_named(name).unwrap();
    let status = net.transition_status(transition).unwrap();
    (status.enabling_degree, status.waiting_for_free_token)
}

/// The numbers at `Data` of the net at `way`.
fn data(net: &mut Net, way: &[&str]) -> Vec<u32> {
    at(net, way, |player| {
        let data = place(player, "Data");
        player
            .tokens(data)
            .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
            .collect()
    })
}

/// What was told of a firing: what, its transition, and the places on the way
/// to its net.
type Told = (&'static str, String, Vec<String>);

/// The names of the places and the transitions of one net.
type Names = (Vec<(PlaceId, String)>, Vec<(TransitionId, String)>);

/// Reads what a net's record tells of its firings.
struct Heard(BTreeMap<u64, Names>);

/// Hears `net` from now on.
fn heard(net: &mut Net) -> Heard {
    fn names(net: &Net, into: &mut BTreeMap<u64, Names>) {
        let places = net
            .places()
            .map(|(id, place)| (id, place.name.to_owned()))
            .collect::<Vec<_>>();
        let transitions = net
            .transitions()
            .map(|(id, transition)| (id, transition.name.to_owned()));
        into.insert(net.id().get(), (places.clone(), transitions.collect()));
        for (place, _) in places {
            if let Some(subnet) = net.subnet(place) {
                names(subnet, into);
                continue;
            }
            for (token, _) in net.tokens(place) {
                for (_, inner) in net.nested(place, token).unwrap_or_default() {
                    names(inner, into);
                }
            }
        }
    }
    let mut known = BTreeMap::new();
    names(net, &mut known);
    net.record_events(true);
    Heard(known)
}

fn named<I: PartialEq>(names: &[(I, String)], id: I) -> String {
    let found = names.iter().find(|(each, _)| *each == id);
    found.expect("one of the net's").1.clone()
}

impl Heard {
    /// What `net` told since the last time.
    fn told(&self, net: &mut Net) -> Vec<Told> {
        let root = net.id();
        net.drain_events()
            .filter_map(|event| {
                let mut way = Vec::new();
                let (mut at, mut event) = (root, &event);
                while let Event::Nested {
                    place,
                    nested_id,
                    event: inner,
                    ..
                }
                | Event::Subnet {
                    place,
                    nested_id,
                    event: inner,
                } = event
                {
                    way.push(named(&self.0[&at.get()].0, *place));
                    (at, event) = (*nested_id, &**inner);
                }
                let (what, transition) = match event {
                    Event::Launched { transition, .. } => ("launched", *transition),
                    Event::Landed { transition, .. } => ("landed", *transition),
                    Event::Failed { transition, .. } => ("failed", *transition),
                    Event::TryFailed { transition, .. } => ("try failed", *transition),
                    Event::TryLaunched { transition, .. } => ("try launched", *transition),
                    _ => return None,
                };
                Some((what, named(&self.0[&at.get()].1, transition), way))
            })
            .collect()
    }
}

/// Opens `gate` as `Assign` has landed, or failed.
fn opens_once_assigned(net: &mut Net, gate: &Gate) {
    let gate = gate.clone();
    net.observe(move |event: &Event, _, net: &Net| {
        if let Event::Landed { transition, .. } | Event::Failed { transition, .. } = event
            && net.transition_named("Assign") == Some(*transition)
        {
            gate.open();
        }
    });
}

fn say(what: &'static str, name: &str, way: &[&str]) -> Told {
    let way = way.iter().map(|place| (*place).to_owned()).collect();
    (what, name.to_owned(), way)
}

// ----- the move -------------------------------------------------------------------

#[test]
fn an_output_arc_that_passes_the_token_on_moves_it_and_the_work_lands_where_it_then_is() {
    for depth in [0, 1, 2] {
        let gate = Gate::new();
        let mut net = slipping(deeper(player(&gate), depth));
        let returns = Returns::of(&mut net);
        let heard = heard(&mut net);
        let way = |first: &'static str| [vec![first], vec!["Seats"; depth]].concat();
        let loading = load(&mut net, &way("Waiting"));
        assert_eq!(degree(&net, "Assign"), (1, false), "depth {depth}");
        assert!(landed(&fire(&mut net, "Assign")), "depth {depth}");
        assert_eq!((count(&net, "Waiting"), count(&net, "Lobby")), (0, 1));
        assert!(loading.outcome().is_none());
        gate.open();
        returns.next();
        net.catch_up().unwrap();
        assert!(landed(&loading), "depth {depth}");
        assert_eq!(data(&mut net, &way("Lobby")), [1]);
        assert_eq!(
            heard.told(&mut net),
            [
                say("launched", "Load", &way("Waiting")),
                say("launched", "Assign", &[]),
                say("landed", "Assign", &[]),
                say("landed", "Load", &way("Lobby")),
            ],
            "depth {depth}"
        );
    }
}

#[test]
fn a_token_moves_through_a_port_with_the_work_inside() {
    for into in [true, false] {
        let gate = Gate::new();
        let mut room = NetBuilder::new();
        room.exposed();
        let door = room.place_nested::<Net>("Door");
        room.port(door);
        room.stepping(door, Stepping::Passive);
        let mut b = NetBuilder::new();
        b.exposed();
        let hall = b.place_nested::<Net>("Hall");
        b.stepping(hall, Stepping::Passive);
        if into {
            b.seed(hall, [player(&gate)]);
        } else {
            room.seed(door, [player(&gate)]);
        }
        let room = b.subnet_place("Room", room.build().unwrap());
        let door = b.port_of::<Net>(room, "Door");
        let (here, there) = if into { (hall, door) } else { (door, hall) };
        b.transition(
            "Assign",
            (TakeArc::new(here).named("x"),),
            (there.named("q").passing_on("x"),),
            |x: Lent<Net>| (x.pass_on(),),
        )
        .inline();
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let heard = heard(&mut net);
        let (old, new): (&[&str], &[&str]) = if into {
            (&["Hall"], &["Room", "Door"])
        } else {
            (&["Room", "Door"], &["Hall"])
        };
        let loading = load(&mut net, old);
        assert!(landed(&fire(&mut net, "Assign")));
        gate.open();
        returns.next();
        net.catch_up().unwrap();
        assert!(landed(&loading));
        assert_eq!(data(&mut net, new), [1]);
        let told = heard.told(&mut net);
        assert_eq!(told.first(), Some(&say("launched", "Load", old)));
        assert_eq!(told.last(), Some(&say("landed", "Load", new)));
    }
}

/// A net with `Seats` and `Pay`, which passes `gate`, in a hall whose
/// `Assign` puts the player on its `Seats` by a reach.
fn boarding(load: &Gate, pay: &Gate) -> Net {
    let mut bus = NetBuilder::new();
    let seats = bus.place_nested::<Net>("Seats");
    bus.port(seats);
    bus.stepping(seats, Stepping::Passive);
    let fares = bus.place::<u32>("Fares");
    bus.port(fares);
    bus.seed(fares, [1]);
    let held = pay.clone();
    bus.transition(
        "Pay",
        (TakeArc::new(fares).named("x"),),
        (),
        move |_: Lent<u32>| held.pass(),
    );
    let bus = bus.build().unwrap();
    hall(vec![player(load)], |b, places| {
        let buses = b.place_nested::<Net>("Buses");
        b.stepping(buses, Stepping::Passive);
        b.seed(buses, [bus]);
        b.transition(
            "Assign",
            (
                TakeArc::new(places.waiting).named("p"),
                TakeArc::new(buses)
                    .reaching([Reach::new("Seats").passing_on("p")])
                    .named("b"),
            ),
            (buses.named("b").passing_on("b"),),
            |p: Lent<Net>, b: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let seats = b.place_ref::<Net>("Seats").expect("seats");
                b.net().put_lent(seats, p)?;
                Ok((b.pass_on(),))
            },
        )
        .inline();
    })
}

#[test]
fn a_reach_entry_moves_the_token_into_the_net_of_another_with_the_work_inside() {
    let gate = Gate::new();
    let mut net = boarding(&gate, &Gate::opened());
    let returns = Returns::of(&mut net);
    let heard = heard(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    let boarded = fire(&mut net, "Assign");
    assert!(landed(&boarded), "{:?}", boarded.outcome());
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&loading));
    assert_eq!(data(&mut net, &["Buses", "Seats"]), [1]);
    assert_eq!(
        heard.told(&mut net).last(),
        Some(&say("landed", "Load", &["Buses", "Seats"]))
    );
}

#[test]
fn a_reach_entry_waits_while_a_firing_is_in_flight_in_the_net_it_reaches() {
    let gate = Gate::new();
    let mut net = boarding(&Gate::opened(), &gate);
    let paying = at(&mut net, &["Buses"], |bus| fire(bus, "Pay"));
    let refused = try_fire(&mut net, "Assign").unwrap_err();
    assert!(
        matches!(&refused, NetError::CarrierBusy { busy_name, .. } if busy_name == "Pay"),
        "{refused}"
    );
    gate.open();
    at(&mut net, &["Buses"], |bus| bus.wait(&[paying])).unwrap();
    assert!(landed(&fire(&mut net, "Assign")));
}

/// The function inside goes on only once the player is in the lobby.
#[test]
fn a_run_moves_the_token_while_the_function_inside_runs() {
    for mode in MODES {
        let gate = Gate::new();
        let mut net = hall(vec![player(&gate)], |b, places| {
            b.stepping(places.waiting, Stepping::TakeTurns);
            b.stepping(places.lobby, Stepping::TakeTurns);
            assign(b, places, &Gate::opened());
        });
        opens_once_assigned(&mut net, &gate);
        let heard = heard(&mut net);
        load(&mut net, &["Waiting"]);
        let summary = patiently("the run", &mut net, move |net| {
            drivers::run(net, mode, Limits::default())
        })
        .unwrap();
        assert_eq!(
            heard.told(&mut net)[1..],
            [
                say("launched", "Assign", &[]),
                say("landed", "Assign", &[]),
                say("landed", "Load", &["Lobby"]),
            ],
            "{mode:?}"
        );
        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(summary.counts.landed, 2, "{mode:?}");
    }
}

// ----- what still waits -----------------------------------------------------------

type Declare = fn(&mut NetBuilder, Places);

const WAITS: [(&str, Declare); 9] = [
    ("consumes it", |b, places| {
        b.transition(
            "Assign",
            (TakeArc::new(places.waiting).named("x"),),
            (places.out.named("n"),),
            |_: Lent<Net>| (1u32,),
        );
    }),
    ("consumes all", |b, places| {
        b.transition(
            "Assign",
            (ResetArc::new(places.waiting).named("x"),),
            (places.out.named("n"),),
            |x: Vec<Lent<Net>>| (x.len() as u32,),
        );
    }),
    ("passes on fewer", |b, places| {
        b.transition(
            "Assign",
            (TakeArc::new(places.waiting).named("x"),),
            (places.lobby.named("q").passing_on("x").at_least(0),),
            |x: Lent<Net>| (vec![x.pass_on()],),
        );
    }),
    ("declares a reach", |b, places| {
        b.transition(
            "Assign",
            (TakeArc::new(places.waiting)
                .reaching([Reach::new("Ask")])
                .named("x"),),
            (places.lobby.named("q").passing_on("x"),),
            |x: Lent<Net>| (x.pass_on(),),
        );
    }),
    ("cancels what is reserved", |b, places| {
        b.transition(
            "Assign",
            (TakeArc::new(places.waiting).cancels_reserved().named("x"),),
            (places.lobby.named("q").passing_on("x"),),
            |x: Lent<Net>| (x.pass_on(),),
        );
    }),
    ("reads it", |b, places| {
        b.transition(
            "Assign",
            (ReadArc::new(places.waiting).named("x"),),
            (places.out.named("n"),),
            |_: &Net| (1u32,),
        );
    }),
    ("surveys, one at least", |b, places| {
        b.transition(
            "Assign",
            (SurveyArc::new(places.waiting).at_least(1).named("x"),),
            (places.out.named("n"),),
            |x: Vec<&Net>| (x.len() as u32,),
        );
    }),
    ("waits for its launch", |b, places| {
        assign(b, places, &Gate::opened()).waits_for_launch();
    }),
    ("has two tries", |b, places| {
        assign(b, places, &Gate::opened()).tries(2);
    }),
];

#[test]
fn every_other_arc_and_transition_waits_and_names_the_firing_in_flight() {
    for (way, declare) in WAITS {
        let gate = Gate::new();
        let mut net = hall(vec![player(&gate)], declare);
        let returns = Returns::of(&mut net);
        let loading = load(&mut net, &["Waiting"]);
        assert_eq!(degree(&net, "Assign"), (0, true), "{way}");
        let refused = try_fire(&mut net, "Assign").unwrap_err();
        assert!(
            matches!(&refused, NetError::CarrierBusy { busy_name, .. } if busy_name == "Load"),
            "{way}: {refused}"
        );
        let why = "a token whose net, at any depth, has a firing in flight is taken only by an \
                   arc that only passes its tokens on, of a transition that has one try and does \
                   not wait for its launch. Fire it again once that firing has landed";
        assert!(refused.to_string().contains(why), "{way}: {refused}");
        let Some(Waiting::FreeToken(waits)) = net.waiting() else {
            panic!("{way}: {:?}", net.waiting());
        };
        let holder = waits.holder.unwrap();
        assert_eq!(
            (holder.firing, holder.name.as_str(), holder.state),
            (loading.id(), "Load", HolderState::InFlight),
            "{way}"
        );
        gate.open();
        returns.next();
        net.catch_up().unwrap();
        assert!(landed(&loading));
        assert_eq!(degree(&net, "Assign"), (1, false), "{way}");
    }
}

#[test]
fn an_arc_that_cancels_what_is_reserved_waits_beside_one_that_moves_its_token() {
    let gate = Gate::new();
    let busy = player(&gate);
    let mut net = hall(vec![player(&gate)], |b, places| {
        let bench = b.place_nested::<Net>("Bench");
        b.stepping(bench, Stepping::Passive);
        b.seed(bench, [busy]);
        b.transition(
            "Assign",
            (
                TakeArc::new(places.waiting).named("x"),
                TakeArc::new(bench).cancels_reserved().named("y"),
            ),
            (
                places.lobby.named("q").passing_on("x"),
                bench.named("r").passing_on("y"),
            ),
            |x: Lent<Net>, y: Lent<Net>| (x.pass_on(), y.pass_on()),
        )
        .inline();
    });
    let loading = load(&mut net, &["Bench"]);
    assert!(matches!(
        try_fire(&mut net, "Assign"),
        Err(NetError::CarrierBusy { .. })
    ));
    gate.open();
    at(&mut net, &["Bench"], |player| player.wait(&[loading])).unwrap();
    assert!(landed(&fire(&mut net, "Assign")));
}

#[test]
fn the_net_s_tries_count_where_the_transition_declares_none() {
    let gate = Gate::new();
    let mut net = hall(vec![player(&gate)], |b, places| {
        b.tries(2);
        assign(b, places, &Gate::opened()).inline();
        b.transition(
            "Move",
            (TakeArc::new(places.waiting).named("x"),),
            (places.lobby.named("q").passing_on("x"),),
            |x: Lent<Net>| (x.pass_on(),),
        )
        .inline()
        .tries(1);
    });
    load(&mut net, &["Waiting"]);
    assert!(matches!(
        try_fire(&mut net, "Assign"),
        Err(NetError::CarrierBusy { .. })
    ));
    assert!(landed(&fire(&mut net, "Move")));
    gate.open();
}

fn retire<'b>(b: &'b mut NetBuilder, places: Places) -> TransitionBuilder<'b> {
    b.transition(
        "Retire",
        (TakeArc::new(places.waiting).named("x"),),
        (places.out.named("n"),),
        |_: Lent<Net>| (1u32,),
    )
}

/// `Retire` waits for the work inside. Above `Assign` it holds it back;
/// below, the player is moved first and `Retire` loses it.
#[test]
fn priority_decides_between_a_transition_that_consumes_and_one_that_moves() {
    for (priority, moved) in [(1.0, false), (-1.0, true)] {
        let gate = Gate::new();
        let mut net = hall(vec![player(&gate)], |b, places| {
            retire(b, places).priority(priority).inline();
            assign(b, places, &Gate::opened()).inline();
        });
        let returns = Returns::of(&mut net);
        load(&mut net, &["Waiting"]);
        net.step().unwrap();
        assert_eq!(count(&net, "Lobby"), usize::from(moved));
        gate.open();
        returns.next();
        net.step().unwrap();
        assert_eq!(count(&net, "Out"), usize::from(!moved));
    }
}

/// `Retire`, which consumes, holds the player's net still at a step.
/// `Assign`, fired by name, moves it; a step of the hall, which finds
/// `Retire` with no token, ends the hold.
#[test]
fn a_net_held_for_a_transition_that_waits_is_moved_and_let_go_at_the_next_step() {
    let gate = Gate::new();
    let carried = player_with(&gate, &[1, 2], |load| {
        load.auto_concurrency(2);
    });
    let mut net = hall(vec![carried], |b, places| {
        retire(b, places);
        assign(b, places, &Gate::opened()).inline();
    });
    let loading = load(&mut net, &["Waiting"]);
    let assign = net.transition_named("Assign").unwrap();
    net.switch_off(assign).unwrap();
    assert_eq!(net.step().unwrap(), []);
    net.switch_on(assign).unwrap();
    assert!(landed(&fire(&mut net, "Assign")));
    assert!(matches!(
        at(&mut net, &["Lobby"], |player| try_fire(player, "Load")),
        Err(NetError::NetHeld(_))
    ));
    assert_eq!(net.step().unwrap(), []);
    let second = load(&mut net, &["Lobby"]);
    gate.open();
    at(&mut net, &["Lobby"], |player| {
        player.wait(&[loading, second])
    })
    .unwrap();
}

/// `Assign` waits for a badge being read, not for the player's net, which
/// goes on.
#[test]
fn a_transition_that_moves_one_token_and_waits_for_another_holds_no_net_still() {
    let (gate, look) = (Gate::new(), Gate::new());
    let carried = player_with(&gate, &[1, 2], |load| {
        load.auto_concurrency(2);
    });
    let mut net = hall(vec![carried], |b, places| {
        let badges = b.place::<u32>("Badges");
        b.seed(badges, [7]);
        let held = look.clone();
        b.transition(
            "Look",
            (ReadArc::new(badges).named("x"),),
            (),
            move |_: &u32| held.pass(),
        );
        b.transition(
            "Assign",
            (
                TakeArc::new(places.waiting).named("x"),
                TakeArc::new(badges).named("badge"),
            ),
            (places.lobby.named("q").passing_on("x"),),
            |x: Lent<Net>, _: Lent<u32>| (x.pass_on(),),
        )
        .inline();
    });
    let first = load(&mut net, &["Waiting"]);
    let looking = fire(&mut net, "Look");
    assert_eq!(net.step().unwrap(), []);
    let Some(Waiting::FreeToken(waits)) = net.waiting() else {
        panic!("{:?}", net.waiting());
    };
    assert_eq!(waits.holder.unwrap().name, "Look");
    let second = load(&mut net, &["Waiting"]);
    look.open();
    gate.open();
    net.wait(&[looking]).unwrap();
    at(&mut net, &["Waiting"], |player| {
        player.wait(&[first, second])
    })
    .unwrap();
}

// ----- while the moving firing has the token --------------------------------------

/// The moving function goes on only once the work has returned: the run
/// neither lands it in the middle of the move nor ends.
#[test]
fn a_run_lands_the_work_that_returned_during_the_move_once_the_move_has_ended() {
    for mode in MODES {
        for before in [true, false] {
            let gate = Gate::new();
            let mut net = hall(vec![player(&gate)], |b, places| {
                b.stepping(places.waiting, Stepping::TakeTurns);
                assign(b, places, &gate);
            });
            // Each is through the gate only once both are at it.
            let heard = heard(&mut net);
            load(&mut net, &["Waiting"]);
            if before {
                fire(&mut net, "Assign");
            }
            let returns = Returns::of(&mut net);
            let opens = gate.clone();
            let opener = std::thread::spawn(move || {
                opens.arrivals(2);
                opens.open();
                returns.take(2);
            });
            let summary = patiently("the run", &mut net, move |net| {
                drivers::run(net, mode, Limits::default())
            })
            .unwrap();
            opener.join().unwrap();
            assert_eq!(
                heard.told(&mut net)[2..],
                [
                    say("landed", "Assign", &[]),
                    say("landed", "Load", &["Lobby"]),
                ],
                "{mode:?}, moved before the run: {before}"
            );
            assert!(summary.quiesced);
            assert_eq!(summary.counts.landed, 2, "{mode:?}, {before}");
        }
    }
}

/// However it ends, a run lands the move and then the work.
#[test]
fn a_run_that_ends_lands_the_work_once_the_move_has_ended() {
    for mode in MODES {
        for ends in ["its limit on launches", "its instant", "a stop"] {
            let (gate, moves) = (Gate::new(), Gate::new());
            let hand = ManualTime::new(nine());
            let carried = player_with(&gate, &[1, 2], |load| {
                load.real_time_limit(secs(1000));
            });
            let mut net = hall(vec![carried], |b, places| {
                b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
                assign(b, places, &moves).real_time_limit(secs(1000));
            });
            let returns = Returns::of(&mut net);
            let loading = load(&mut net, &["Waiting"]);
            let assigning = fire(&mut net, "Assign");
            hand.move_on(secs(6));
            gate.open();
            returns.next();
            let (signal, opens) = (RunSignal::new(), moves.clone());
            if ends == "a stop" {
                signal.stop();
            }
            // Nothing the run does can be heard while it waits: it has all of
            // the move ahead as it begins.
            let opener = std::thread::spawn(move || opens.open());
            patiently("the run", &mut net, move |net| match ends {
                "a stop" => drivers::run_indefinitely(net, mode, None, &signal, |_| {}),
                "its instant" => drivers::run(
                    net,
                    mode,
                    Limits {
                        until: Some(nine() + secs(6)),
                        ..Limits::default()
                    },
                ),
                _ => drivers::run(
                    net,
                    mode,
                    Limits {
                        stop_after_n_firings: Some(0),
                        ..Limits::default()
                    },
                ),
            })
            .unwrap();
            opener.join().unwrap();
            assert!(landed(&assigning), "{mode:?}, {ends}");
            assert!(landed(&loading), "{mode:?}, {ends}");
            assert_eq!(data(&mut net, &["Lobby"]), [1]);
        }
    }
}

/// The player's net has its turn first, then the hall, in one round of a
/// concurrent run.
#[test]
fn an_inline_firing_of_a_round_whose_net_is_moved_in_that_round_lands_after_the_move() {
    let mut net = hall(
        vec![player_with(&Gate::opened(), &[1], |load| {
            load.inline();
        })],
        |b, places| {
            b.stepping(places.waiting, Stepping::TakeTurns);
            // Fired once before the run, so that its next turn is the player's.
            let go = b.place::<u32>("Go");
            b.seed(go, [1]);
            b.transition(
                "Turn",
                (TakeArc::new(go).named("x"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .priority(1.0);
            assign(b, places, &Gate::opened());
        },
    );
    let turned = net.fire(None).unwrap().expect("Turn");
    assert!(landed(&turned));
    let heard = heard(&mut net);
    let summary = patiently("the run", &mut net, |net| {
        drivers::run(net, Mode::Concurrent, Limits::default())
    })
    .unwrap();
    assert_eq!(
        heard.told(&mut net),
        [
            say("launched", "Load", &["Waiting"]),
            say("launched", "Assign", &[]),
            say("landed", "Assign", &[]),
            say("landed", "Load", &["Lobby"]),
        ]
    );
    assert_eq!(summary.counts.landed, 2);
}

#[test]
fn the_call_that_lands_the_move_lands_the_work_that_has_returned() {
    let (gate, moves) = (Gate::new(), Gate::new());
    let mut net = hall(vec![player(&gate)], |b, places| {
        assign(b, places, &moves);
    });
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    let assigning = fire(&mut net, "Assign");
    gate.open();
    returns.next();
    assert_eq!(net.catch_up().unwrap(), []);
    assert!(loading.outcome().is_none());
    moves.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&assigning) && landed(&loading));
}

/// `Load`'s function has returned, and `Assign` has the player, as a wait
/// asked of the hall begins: the wait goes on until the move has landed, and
/// then lands `Load` where the player is (`rules/firing.md` 27).
#[test]
fn a_wait_asked_of_the_net_around_goes_on_while_the_move_has_the_net() {
    let (gate, moves) = (Gate::new(), Gate::new());
    let held = gate.clone();
    let mut net = hall(vec![player(&gate)], |b, places| {
        assign(b, places, &moves);
        b.seed(places.out, [1]);
        let taken = (TakeArc::new(places.out).named("x"),);
        b.transition("Note", taken, (), move |_: Lent<u32>| held.pass());
    });
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    fire(&mut net, "Note");
    fire(&mut net, "Assign");
    gate.open();
    returns.take(2);
    // The wait's first landing lands `Note`, and only then can `Assign` end.
    net.observe(move |event, way, _| {
        if way.is_empty() && matches!(event, Event::Landed { .. }) {
            moves.open();
        }
    });
    let asked = vec![loading];
    let waited = patiently("the wait", &mut net, move |net| net.wait(&asked));
    assert!(waited.unwrap()[0].landed());
    assert_eq!(data(&mut net, &["Lobby"]), [1]);
}

/// A loan that the program keeps holds the player, and nothing in a wait
/// would end that: the wait is refused, and says so.
#[test]
fn a_wait_for_work_in_a_net_that_a_loan_keeps_is_refused_until_the_loan_is_dropped() {
    let (keep, kept) = channel();
    let gate = Gate::new();
    let mut net = hall(vec![player(&gate)], |b, places| {
        keeps_its_loan(b, (places.waiting, places.lobby), keep);
    });
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    fire(&mut net, "Assign");
    returns.next();
    net.catch_up().unwrap();
    let loan = kept.recv().unwrap();
    gate.open();
    returns.next();
    let asked = vec![loading];
    let again = asked.clone();
    let refused = patiently("the wait", &mut net, move |net| net.wait(&asked));
    assert_eq!(
        refused.unwrap_err().to_string(),
        format!(
            "a wait on the net {:?} cannot end firing 1 of transition \"Load\": a loan that the \
             program has not dropped keeps the token that carries its net, and nothing lands \
             there until the loan is dropped",
            net.id()
        )
    );
    drop(loan);
    let waited = patiently("the wait", &mut net, move |net| net.wait(&again));
    assert!(waited.unwrap()[0].landed());
}

/// The hall whose `Assign` has ten seconds of `hand`'s time, with a player
/// whose `Load` has a thousand.
fn out_of_time(
    hand: &ManualTime,
    (gate, moves): (&Gate, &Gate),
    declare: impl FnOnce(&mut TransitionBuilder<'_>),
) -> Net {
    let carried = player_with(gate, &[1], |load| {
        load.real_time_limit(secs(1000));
    });
    hall(vec![carried], |b, places| {
        b.clock(Clock::simulated(nine()).source(hand.clone()));
        b.stepping(places.waiting, Stepping::TakeTurns);
        declare(assign(b, places, moves).real_time_limit(secs(10)));
    })
}

#[test]
fn work_waits_for_an_abandoned_moving_function_that_keeps_the_token() {
    let (gate, moves, hand) = (Gate::new(), Gate::new(), ManualTime::new(nine()));
    let mut net = out_of_time(&hand, (&gate, &moves), |_| {});
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    let assigning = fire(&mut net, "Assign");
    moves.arrivals(1);
    hand.move_on(secs(10));
    net.catch_up().unwrap();
    assert_eq!(kind(&assigning), Some(FailureKind::TimedOut));
    assert_eq!(count(&net, "Waiting"), 1);
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(loading.outcome().is_none());
    assert_eq!(net.abandoned().len(), 1);
    moves.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&loading));
    assert_eq!(data(&mut net, &["Waiting"]), [1]);
}

/// `Assign`'s failure switches it off, so the run goes on: it waits for its
/// function to return, and lands the work.
#[test]
fn a_run_waits_for_an_abandoned_moving_function_with_work_in_flight_inside() {
    for mode in MODES {
        for limit in [None, Some(0)] {
            for first in [true, false] {
                let (gate, moves, hand) = (Gate::new(), Gate::new(), ManualTime::new(nine()));
                let mut net = out_of_time(&hand, (&gate, &moves), |assign| {
                    assign.switched_off_when_failed(true);
                });
                let returns = Returns::of(&mut net);
                let loading = load(&mut net, &["Waiting"]);
                fire(&mut net, "Assign");
                gate.arrivals(1);
                moves.arrivals(1);
                hand.move_on(secs(10));
                if first {
                    // The work has returned before the run looks.
                    gate.open();
                    returns.next();
                }
                let (opens, lets) = (gate.clone(), moves.clone());
                let failed = Gate::new();
                opens_once_assigned(&mut net, &failed);
                let opener = std::thread::spawn(move || {
                    failed.pass();
                    opens.open();
                    if !first {
                        returns.next();
                    }
                    lets.open();
                });
                patiently("the run", &mut net, move |net| {
                    let limits = Limits {
                        stop_after_n_firings: limit,
                        ..Limits::default()
                    };
                    drivers::run(net, mode, limits)
                })
                .unwrap();
                opener.join().unwrap();
                assert!(landed(&loading), "{mode:?}, {limit:?}, {first}");
            }
        }
    }
}

/// A run that ends waits for no abandoned function (`rules/firing.md` 4).
#[test]
fn a_run_that_ends_leaves_work_in_a_net_an_abandoned_function_keeps_in_flight() {
    for mode in MODES {
        for first in [true, false] {
            let (gate, moves, hand) = (Gate::new(), Gate::new(), ManualTime::new(nine()));
            let mut net = out_of_time(&hand, (&gate, &moves), |_| {});
            let returns = Returns::of(&mut net);
            let loading = load(&mut net, &["Waiting"]);
            fire(&mut net, "Assign");
            moves.arrivals(1);
            hand.move_on(secs(10));
            if first {
                gate.open();
                returns.next();
            }
            let error = patiently("the run", &mut net, move |net| {
                drivers::run(net, mode, Limits::default())
            })
            .unwrap_err();
            assert!(
                matches!(&error, DriverError::FiringFailed { error, .. }
                    if error.kind == FailureKind::TimedOut),
                "{mode:?}: {error}"
            );
            assert!(loading.outcome().is_none(), "{mode:?}");
            gate.open();
            moves.open();
            returns.take(if first { 1 } else { 2 });
            net.catch_up().unwrap();
            assert!(landed(&loading), "{mode:?}");
        }
    }
}

#[test]
fn the_thread_of_the_function_inside_stays_counted_while_the_token_is_taken() {
    let (gate, moves) = (Gate::new(), Gate::new());
    let mut net = hall(vec![player(&gate)], |b, places| {
        assign(b, places, &moves);
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        b.transition(
            "Job",
            (TakeArc::new(jobs).named("x"),),
            (),
            |_: Lent<u32>| {},
        );
    });
    let returns = Returns::of(&mut net);
    net.set_thread_limit(2.try_into().unwrap());
    let calls = |net: &Net| net.threads_in_use().values().sum::<u64>();
    load(&mut net, &["Waiting"]);
    fire(&mut net, "Assign");
    assert_eq!(calls(&net), 2);
    gate.open();
    returns.next();
    assert!(matches!(
        try_fire(&mut net, "Job"),
        Err(NetError::WaitingForThread { .. })
    ));
    moves.open();
    returns.next();
    net.catch_up().unwrap();
    assert_eq!(calls(&net), 0);
    fire(&mut net, "Job");
}

#[test]
fn with_a_thread_limit_of_1_an_inline_move_goes_ahead_and_one_on_a_thread_waits() {
    let gate = Gate::new();
    let mut net = hall(vec![player(&gate)], |b, places| {
        assign(b, places, &Gate::opened());
        b.transition(
            "Slip",
            (TakeArc::new(places.waiting).named("x"),),
            (places.lobby.named("q").passing_on("x"),),
            |x: Lent<Net>| (x.pass_on(),),
        )
        .inline();
    });
    net.set_thread_limit(1.try_into().unwrap());
    let loading = load(&mut net, &["Waiting"]);
    assert!(matches!(
        try_fire(&mut net, "Assign"),
        Err(NetError::WaitingForThread { .. })
    ));
    assert!(landed(&fire(&mut net, "Slip")));
    assert_eq!(net.threads_in_use().values().sum::<u64>(), 1);
    gate.open();
    at(&mut net, &["Lobby"], |player| player.wait(&[loading])).unwrap();
}

/// A net that waits for a thread names the first firing that has one in the
/// order the tree is walked, by where each net is now: the player whose
/// `Load` was first, moved past another, comes after it.
#[test]
fn a_net_that_waits_for_a_thread_names_the_first_that_has_one_as_the_tree_now_is() {
    let gate = Gate::new();
    let (first, second) = (player(&gate), player(&gate));
    let named = second.id();
    let mut shop = NetBuilder::new();
    let jobs = shop.place::<u32>("Jobs");
    shop.seed(jobs, [1]);
    shop.transition(
        "Job",
        (TakeArc::new(jobs).named("x"),),
        (),
        |_: Lent<u32>| {},
    );
    let shop = shop.build().unwrap();
    let mut net = hall(vec![first], |b, places| {
        let booth = b.place_nested::<Net>("Booth");
        let exit = b.place_nested::<Net>("Exit");
        let mall = b.place_nested::<Net>("Mall");
        for place in [booth, exit, mall] {
            b.stepping(place, Stepping::Passive);
        }
        b.seed(booth, [second]);
        b.seed(mall, [shop]);
        b.transition(
            "Assign",
            (TakeArc::new(places.waiting).named("x"),),
            (exit.named("q").passing_on("x"),),
            |x: Lent<Net>| (x.pass_on(),),
        )
        .inline();
    });
    net.set_thread_limit(2.try_into().unwrap());
    load(&mut net, &["Waiting"]);
    load(&mut net, &["Booth"]);
    fire(&mut net, "Assign");
    let Some(Waiting::Thread(waits)) = at(&mut net, &["Mall"], |shop| shop.waiting()) else {
        panic!("Job waits for a thread");
    };
    let of = format!("of net \"{named:?}\" has one");
    assert!(waits.words.contains(&of), "{of}: {}", waits.words);
    gate.open();
}

/// A wait for a firing whose next try is due and waits for the thread of
/// work in a net a firing has: that thread comes free once the move lands.
#[test]
fn a_wait_for_a_try_that_needs_the_thread_of_work_in_a_taken_net_goes_on_once_the_move_lands() {
    let (gate, moves) = (Gate::new(), Gate::new());
    let hand = ManualTime::new(nine());
    let mut net = hall(vec![player(&gate)], |b, places| {
        b.clock(Clock::simulated(nine()).source(hand.clone()));
        assign(b, places, &moves).per_thread(1);
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let calls = AtomicU32::new(0);
        b.transition(
            "Job",
            (TakeArc::new(jobs).named("x"),),
            (),
            move |_: Lent<u32>| match calls.fetch_add(1, Ordering::SeqCst) {
                0 => Err(std::io::Error::other("declined")),
                _ => Ok(()),
            },
        )
        .tries(2)
        .wait_between_tries(Timing::after(secs(1)));
    });
    let returns = Returns::of(&mut net);
    net.set_thread_limit(2.try_into().unwrap());
    let job = fire(&mut net, "Job");
    returns.next();
    net.catch_up().unwrap();
    assert!(job.is_between_tries());
    let loading = load(&mut net, &["Waiting"]);
    fire(&mut net, "Assign");
    net.advance().unwrap();
    gate.open();
    returns.next();
    let opens = moves.clone();
    let opener = std::thread::spawn(move || opens.open());
    let waited = job.clone();
    patiently("the wait", &mut net, move |net| net.wait(&[waited])).unwrap();
    opener.join().unwrap();
    assert!(landed(&job) && landed(&loading));
}

#[test]
fn what_the_function_inside_returned_in_time_stays_in_time() {
    let (gate, moves, hand) = (Gate::new(), Gate::new(), ManualTime::new(nine()));
    let carried = player_with(&gate, &[1], |load| {
        load.real_time_limit(secs(5))
            .net_time_deadline(Timing::after(secs(5)));
    });
    let mut net = hall(vec![carried], |b, places| {
        b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        assign(b, places, &moves).real_time_limit(secs(1000));
    });
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    fire(&mut net, "Assign");
    hand.move_on(secs(4));
    gate.open();
    returns.next();
    hand.move_on(secs(4));
    net.catch_up().unwrap();
    assert!(loading.outcome().is_none());
    assert!(
        !matches!(net.waiting(), Some(Waiting::Clock(_))),
        "nothing there is late"
    );
    moves.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&loading), "{:?}", loading.outcome());
}

/// How the function inside goes on past its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Function {
    RunsOn,
    ReturnedLate,
    FailedLate,
}

#[test]
fn a_limit_passed_meanwhile_fails_the_work_at_the_first_landing_after_and_names_who_held_it() {
    for function in [
        Function::RunsOn,
        Function::ReturnedLate,
        Function::FailedLate,
    ] {
        for abandoned in [false, true] {
            let case = format!("{function:?}, abandoned {abandoned}");
            let (gate, moves, hand) = (Gate::new(), Gate::new(), ManualTime::new(nine()));
            let mut carried = NetBuilder::new();
            let ask = carried.place::<u32>("Ask");
            carried.seed(ask, [1]);
            let held = gate.clone();
            carried
                .transition(
                    "Load",
                    (TakeArc::new(ask).named("x"),),
                    (),
                    move |_: Lent<u32>| {
                        held.pass();
                        match function {
                            Function::FailedLate => Err(std::io::Error::other("the load failed")),
                            _ => Ok(()),
                        }
                    },
                )
                .real_time_limit(secs(5));
            let mut net = hall(vec![carried.build().unwrap()], |b, places| {
                b.clock(Clock::simulated(nine()).source(hand.clone()));
                assign(b, places, &moves).real_time_limit(secs(if abandoned { 8 } else { 1000 }));
            });
            let returns = Returns::of(&mut net);
            let loading = load(&mut net, &["Waiting"]);
            gate.arrivals(1);
            fire(&mut net, "Assign");
            moves.arrivals(1);
            hand.move_on(secs(9));
            if function != Function::RunsOn {
                gate.open();
                returns.next();
            }
            net.catch_up().unwrap();
            assert!(loading.outcome().is_none(), "{case}");
            moves.open();
            returns.next();
            net.catch_up().unwrap();
            let failure = loading.outcome().unwrap().failure().unwrap().clone();
            assert_eq!(failure.kind, FailureKind::TimedOut, "{case}");
            let error = failure.error.downcast_ref::<TimedOut>().unwrap();
            let id = net.id();
            let who = match abandoned {
                false => format!("firing 1 of transition \"Assign\" of net \"{id:?}\""),
                true => format!(
                    "the function of firing 1 of transition \"Assign\" of net \"{id:?}\", \
                     abandoned when its firing ran out of time,"
                ),
            };
            let late = "its limit passed 5 s after its launch, and it failed late, since";
            let how = match function {
                Function::RunsOn => format!(
                    "its function, abandoned, has not returned, and no net launches beside it \
                     until it returns; {late}"
                ),
                Function::ReturnedLate => {
                    format!("it ended late, and its result is refused; {late}")
                }
                Function::FailedLate => "it failed late, since".to_owned(),
            };
            assert_eq!(
                error.to_string(),
                format!(
                    "firing 1 of transition \"Load\" ran out of its real_time_limit of 5 s: \
                     {how} {who} held its net"
                ),
                "{case}"
            );
            gate.open();
        }
    }
}

/// A run past the limit of the work inside while the move goes on ends with
/// the failure as the net told it, at the new place.
#[test]
fn a_run_tells_the_limit_passed_meanwhile_as_the_net_does() {
    for mode in MODES {
        let (gate, moves, hand) = (Gate::new(), Gate::new(), ManualTime::new(nine()));
        let carried = player_with(&gate, &[1], |load| {
            load.real_time_limit(secs(5));
        });
        let mut net = hall(vec![carried], |b, places| {
            b.clock(Clock::simulated(nine()).source(hand.clone()));
            assign(b, places, &moves).real_time_limit(secs(1000));
        });
        let heard = heard(&mut net);
        let loading = load(&mut net, &["Waiting"]);
        gate.arrivals(1);
        fire(&mut net, "Assign");
        hand.move_on(secs(6));
        let opens = moves.clone();
        let opener = std::thread::spawn(move || opens.open());
        let error = patiently("the run", &mut net, move |net| {
            drivers::run(net, mode, Limits::default())
        })
        .unwrap_err();
        opener.join().unwrap();
        let DriverError::FiringFailed { error, summary } = &error else {
            panic!("{error}");
        };
        assert_eq!(error.kind, FailureKind::TimedOut, "{mode:?}");
        assert_eq!(kind(&loading), Some(FailureKind::TimedOut), "{mode:?}");
        let words = error.to_string();
        assert!(words.contains("held its net"), "{mode:?}: {words}");
        assert_eq!(error.path[0].place(), place(&net, "Lobby"), "{mode:?}");
        assert_eq!((summary.counts.landed, summary.counts.failed), (1, 1));
        let told = heard.told(&mut net);
        assert_eq!(told[2], say("landed", "Assign", &[]), "{mode:?}");
        assert_eq!(told[3], say("failed", "Load", &["Lobby"]), "{mode:?}");
        gate.open();
    }
}

/// A later try, which ran once the token was let go, says nothing of who
/// held the net before.
#[test]
fn a_try_after_the_move_that_runs_out_of_time_names_no_holder() {
    let (gate, moves, hand) = (Gate::new(), Gate::new(), ManualTime::new(nine()));
    let carried = player_with(&gate, &[1], |load| {
        load.real_time_limit(secs(5))
            .tries(2)
            .switched_off_when_failed(true)
            .wait_between_tries(Timing::after(MINUTE));
    });
    let mut net = hall(vec![carried], |b, places| {
        b.clock(Clock::simulated(nine()).source(hand.clone()));
        assign(b, places, &moves).real_time_limit(secs(1000));
    });
    let returns = Returns::of(&mut net);
    let errors = Arc::new(Mutex::new(Vec::new()));
    let tell = Arc::clone(&errors);
    net.observe(move |event: &Event, _, _: &Net| {
        if let Event::TryFailed { error, .. } | Event::Failed { error, .. } = event {
            tell.lock().unwrap().push(error.clone());
        }
    });
    let loading = load(&mut net, &["Waiting"]);
    fire(&mut net, "Assign");
    hand.move_on(secs(6));
    gate.open();
    moves.open();
    returns.take(2);
    net.catch_up().unwrap();
    assert!(loading.is_between_tries());
    net.advance().unwrap();
    hand.move_on(secs(1));
    // Its second try: its gate is open, and it returns in time.
    net.catch_up().unwrap();
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&loading));
    let errors = errors.lock().unwrap();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("held its net"), "{}", errors[0]);
}

/// On a clock that stands still the clock comes to the deadline while the
/// token is taken.
#[test]
fn a_deadline_of_an_async_function_inside_waits_for_the_move_and_is_told_so() {
    let (signal, moves) = (Signal::new(), Gate::new());
    let mut carried = NetBuilder::new();
    let ask = carried.place::<u32>("Ask");
    carried.seed(ask, [1]);
    let gives = signal.clone();
    carried
        .transition_async(
            "Load",
            (TakeArc::new(ask).named("x"),),
            (),
            move |_: Loan<u32>| {
                let gives = gives.clone();
                async move {
                    gives.wait().await;
                }
            },
        )
        .net_time_deadline(Timing::after(secs(5)));
    let mut net = hall(vec![carried.build().unwrap()], |b, places| {
        b.clock(Clock::simulated(nine()));
        assign(b, places, &moves);
    });
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    signal.arrivals(1);
    fire(&mut net, "Assign");
    assert_eq!(net.advance().unwrap(), nine() + secs(5));
    net.catch_up().unwrap();
    assert!(loading.outcome().is_none());
    let Some(Waiting::Clock(clock)) = net.waiting() else {
        panic!("{:?}", net.waiting());
    };
    assert_eq!((clock.name.as_str(), clock.at), ("Load", nine() + secs(5)));
    assert!(matches!(clock.what, petritype::DueKind::Deadline(id) if id == loading.id()));
    let holder = clock.holder.unwrap();
    assert_eq!(
        (holder.name.as_str(), holder.state),
        ("Assign", HolderState::InFlight)
    );
    moves.open();
    returns.next();
    net.catch_up().unwrap();
    let failure = loading.outcome().unwrap().failure().unwrap().clone();
    assert_eq!(failure.kind, FailureKind::DeadlinePassed);
    let words = failure
        .error
        .downcast_ref::<DeadlinePassed>()
        .unwrap()
        .to_string();
    assert_eq!(
        words,
        format!(
            "firing 1 of transition \"Load\" had not landed by its net-time deadline, \
             2026-12-12T09:00:05.000Z: its async function was stopped, and nothing runs on; it \
             failed late, since firing 1 of transition \"Assign\" of net \"{:?}\" held its net",
            net.id()
        )
    );
    assert_eq!(
        at(&mut net, &["Lobby"], |player| count(player, "Ask")),
        1,
        "its token is back"
    );
}

/// `Load` took a token that carries a net, and writes into it while the
/// player is moved: what it wrote lands with it.
#[test]
fn what_the_function_inside_writes_into_a_net_it_took_lands_after_the_move() {
    let (gate, moves) = (Gate::new(), Gate::new());
    let mut bag = NetBuilder::new();
    let items = bag.place::<u32>("Items");
    bag.port(items);
    let mut carried = NetBuilder::new();
    carried.exposed();
    let bags = carried.place_nested::<Net>("Bags");
    let packed = carried.place_nested::<Net>("Packed");
    carried.seed(bags, [bag.build().unwrap()]);
    let held = gate.clone();
    carried.transition(
        "Load",
        (TakeArc::new(bags)
            .reaching([Reach::new("Items")])
            .named("x"),),
        (packed.named("b").passing_on("x"),),
        move |x: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
            held.pass();
            let items = x.place_ref::<u32>("Items").expect("items");
            x.net().put(items, 5)?;
            Ok((x.pass_on(),))
        },
    );
    let mut net = hall(vec![carried.build().unwrap()], |b, places| {
        assign(b, places, &moves);
    });
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    fire(&mut net, "Assign");
    gate.open();
    returns.next();
    moves.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&loading), "{:?}", loading.outcome());
    assert_eq!(
        at(&mut net, &["Lobby", "Packed"], |bag| count(bag, "Items")),
        1
    );
}

// ----- after the move -------------------------------------------------------------

#[test]
fn a_move_that_fails_puts_the_token_back_and_the_work_lands_there() {
    let (gate, moves) = (Gate::new(), Gate::new());
    let mut net = hall(vec![player(&gate)], |b, places| {
        let held = moves.clone();
        b.transition(
            "Assign",
            (TakeArc::new(places.waiting).named("x"),),
            (places.lobby.named("q").passing_on("x"),),
            move |_: Lent<Net>| -> Result<(PassOn<Net>,), std::io::Error> {
                held.pass();
                Err(std::io::Error::other("no room in the lobby"))
            },
        );
    });
    let returns = Returns::of(&mut net);
    let heard = heard(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    let assigning = fire(&mut net, "Assign");
    gate.open();
    returns.next();
    moves.open();
    returns.next();
    net.catch_up().unwrap();
    assert_eq!(kind(&assigning), Some(FailureKind::TransitionFunction));
    assert!(landed(&loading));
    assert_eq!(data(&mut net, &["Waiting"]), [1]);
    assert_eq!(
        heard.told(&mut net).last(),
        Some(&say("landed", "Load", &["Waiting"]))
    );
}

#[test]
fn a_try_that_failed_during_the_move_is_followed_by_the_next_at_the_new_place() {
    let (gate, moves) = (Gate::new(), Gate::new());
    let mut carried = NetBuilder::new();
    let ask = carried.place::<u32>("Ask");
    carried.seed(ask, [1]);
    let (held, calls) = (gate.clone(), AtomicU32::new(0));
    carried
        .transition(
            "Load",
            (TakeArc::new(ask).named("x"),),
            (),
            move |_: Lent<u32>| {
                held.pass();
                match calls.fetch_add(1, Ordering::SeqCst) {
                    0 => Err(std::io::Error::other("the load failed")),
                    _ => Ok(()),
                }
            },
        )
        .tries(2)
        .wait_between_tries(Timing::after(Duration::ZERO));
    let mut net = hall(vec![carried.build().unwrap()], |b, places| {
        assign(b, places, &moves);
    });
    let returns = Returns::of(&mut net);
    let heard = heard(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    fire(&mut net, "Assign");
    gate.open();
    returns.next();
    moves.open();
    returns.next();
    net.catch_up().unwrap();
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&loading));
    let told = heard.told(&mut net);
    let of_load: Vec<_> = told.iter().filter(|(_, name, _)| name == "Load").collect();
    assert_eq!(
        of_load,
        [
            &say("launched", "Load", &["Waiting"]),
            &say("try failed", "Load", &["Lobby"]),
            &say("try launched", "Load", &["Lobby"]),
            &say("landed", "Load", &["Lobby"]),
        ]
    );
}

#[test]
fn the_stepping_rule_of_the_new_place_orders_the_net_from_then_on() {
    for mode in MODES {
        for (stepping, loads) in [
            (Stepping::Passive, vec![1]),
            (Stepping::TakeTurns, vec![1, 2]),
        ] {
            let gate = Gate::new();
            let mut net = hall(vec![player_with(&gate, &[1, 2], |_| {})], |b, places| {
                b.stepping(places.lobby, stepping);
                assign(b, places, &Gate::opened()).inline();
            });
            load(&mut net, &["Waiting"]);
            fire(&mut net, "Assign");
            gate.open();
            patiently("the run", &mut net, move |net| {
                drivers::run(net, mode, Limits::default())
            })
            .unwrap();
            assert_eq!(data(&mut net, &["Lobby"]), loads, "{mode:?}, {stepping:?}");
        }
    }
}

// ----- a cancel, a save, a copy ---------------------------------------------------

/// `Assign`'s function runs on, abandoned, and keeps the player: the work's
/// cancel is asked, and ends it at the first call that lands once that
/// function has returned.
#[test]
fn a_cancel_of_everything_ends_the_move_and_leaves_the_work_to_end_once_its_function_returns() {
    for runs_on in [false, true] {
        let (gate, moves) = (Gate::new(), Gate::new());
        let mut net = hall(vec![player(&gate)], |b, places| {
            assign(b, places, &moves);
        });
        let returns = Returns::of(&mut net);
        let loading = load(&mut net, &["Waiting"]);
        gate.arrivals(1);
        let assigning = fire(&mut net, "Assign");
        moves.arrivals(1);
        let ended = net.cancel_in_flight();
        assert_eq!(ended, [assigning.clone(), loading.clone()]);
        assert_eq!(kind(&assigning), Some(FailureKind::Cancelled));
        assert!(loading.outcome().is_none() && loading.cancel_asked());
        assert_eq!(count(&net, "Waiting"), 1);
        if !runs_on {
            gate.open();
            returns.next();
        }
        net.catch_up().unwrap();
        assert!(loading.outcome().is_none());
        moves.open();
        returns.next();
        net.catch_up().unwrap();
        assert_eq!(kind(&loading), Some(FailureKind::Cancelled));
        assert_eq!(data(&mut net, &["Waiting"]), Vec::<u32>::new());
        assert_eq!(at(&mut net, &["Waiting"], |player| count(player, "Ask")), 1);
        let abandoned = at(&mut net, &["Waiting"], |player| player.abandoned().len());
        assert_eq!(abandoned, usize::from(runs_on));
        gate.open();
    }
}

/// Work whose function had returned, or whose limit had passed, before the
/// cancel was asked is not cancelled: it lands, or fails by that limit, once
/// the move has let go of the player (`rules/firing.md` 23), here at the
/// first call that lands once the moving function has returned.
#[test]
fn a_cancel_leaves_work_that_had_ended_to_land_once_the_net_is_let_go() {
    for late in [false, true] {
        let (gate, moves, hand) = (Gate::new(), Gate::new(), ManualTime::new(nine()));
        let carried = player_with(&gate, &[1], |load| {
            load.real_time_limit(secs(5));
        });
        let mut net = hall(vec![carried], |b, places| {
            b.clock(Clock::simulated(nine()).source(hand.clone()));
            assign(b, places, &moves);
        });
        let returns = Returns::of(&mut net);
        let loading = load(&mut net, &["Waiting"]);
        gate.arrivals(1);
        let assigning = fire(&mut net, "Assign");
        moves.arrivals(1);
        if late {
            hand.move_on(secs(6));
        } else {
            gate.open();
            returns.next();
        }
        assert_eq!(net.cancel_in_flight(), [assigning]);
        assert!(!loading.cancel_asked());
        moves.open();
        returns.next();
        net.catch_up().unwrap();
        if late {
            assert_eq!(kind(&loading), Some(FailureKind::TimedOut));
        } else {
            assert!(landed(&loading));
        }
        gate.open();
    }
}

/// An async function in a net an abandoned function keeps is stopped as its
/// cancel is asked, and its firing says so as it ends.
#[test]
fn a_cancel_stops_an_async_function_inside_though_its_firing_ends_later() {
    let (signal, moves) = (Signal::new(), Gate::new());
    let mut carried = NetBuilder::new();
    let ask = carried.place::<u32>("Ask");
    carried.seed(ask, [1]);
    let (gives, dropped) = (signal.clone(), Arc::default());
    let drops = Arc::clone(&dropped);
    carried.transition_async(
        "Load",
        (TakeArc::new(ask).named("x"),),
        (),
        move |_: Loan<u32>| {
            let (gives, drops) = (gives.clone(), Dropped(Arc::clone(&drops)));
            async move {
                let _drops = drops;
                gives.wait().await;
            }
        },
    );
    let mut net = hall(vec![carried.build().unwrap()], |b, places| {
        assign(b, places, &moves);
    });
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    signal.arrivals(1);
    pool.steps_end();
    let assigning = fire(&mut net, "Assign");
    moves.arrivals(1);
    assert_eq!(net.cancel_in_flight(), [assigning, loading.clone()]);
    assert!(dropped.load(Ordering::SeqCst), "stopped now");
    assert!(loading.outcome().is_none());
    moves.open();
    returns.next();
    net.catch_up().unwrap();
    let failure = loading.outcome().unwrap().failure().unwrap().clone();
    assert_eq!(failure.kind, FailureKind::Cancelled);
    let words = failure.error.to_string();
    assert!(
        words.contains("its async function was stopped, and nothing runs on"),
        "{words}"
    );
    let abandoned = at(&mut net, &["Waiting"], |player| player.abandoned().len());
    assert_eq!(abandoned, 0);
}

/// A net about to be replaced ends the work in a net an abandoned function
/// keeps: as cancelled, or by a limit that had passed; its function, running
/// still, is abandoned.
#[test]
fn a_net_replaced_during_a_move_ends_the_work_inside_where_it_is() {
    for ended in ["runs on", "returned", "late"] {
        let (gate, moves, hand) = (Gate::new(), Gate::new(), ManualTime::new(nine()));
        let carried = player_with(&gate, &[1], |load| {
            load.real_time_limit(secs(5));
        });
        let mut net = hall(vec![carried], |b, places| {
            b.clock(Clock::simulated(nine()).source(hand.clone()));
            assign(b, places, &moves);
        });
        let returns = Returns::of(&mut net);
        let heard = heard(&mut net);
        let loading = load(&mut net, &["Waiting"]);
        gate.arrivals(1);
        fire(&mut net, "Assign");
        moves.arrivals(1);
        match ended {
            "late" => hand.move_on(secs(6)),
            "returned" => {
                gate.open();
                returns.next();
            }
            _ => {}
        }
        net.cancel_in_flight();
        assert!(loading.outcome().is_none(), "{ended}");
        net.end_left();
        let failure = loading.outcome().unwrap().failure().unwrap().clone();
        let (failed, word) = match ended {
            "late" => (FailureKind::TimedOut, "its function, abandoned"),
            _ => (FailureKind::Cancelled, "cancelled"),
        };
        assert_eq!(failure.kind, failed, "{ended}");
        let words = failure.error.to_string();
        assert!(words.contains(word), "{ended}: {words}");
        assert_eq!(
            heard.told(&mut net).last(),
            Some(&say("failed", "Load", &["Waiting"])),
            "{ended}"
        );
        gate.open();
        moves.open();
    }
}

/// The hall whose `Assign` is async and waits for `signal`.
fn hall_moved_by_a_task(carried: Net, signal: &Signal) -> Net {
    hall(vec![carried], |b, places| {
        let gives = signal.clone();
        b.transition_async(
            "Assign",
            (TakeArc::new(places.waiting).named("x"),),
            (places.lobby.named("q").passing_on("x"),),
            move |x: Loan<Net>| {
                let gives = gives.clone();
                async move {
                    gives.wait().await;
                    (x.pass_on(),)
                }
            },
        );
    })
}

#[test]
fn a_cancel_of_everything_ends_both_where_nothing_of_the_move_runs_on() {
    let (gate, signal) = (Gate::new(), Signal::new());
    let mut net = hall_moved_by_a_task(player(&gate), &signal);
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let loading = load(&mut net, &["Waiting"]);
    // The cancel of both is asked before it ends either.
    let (asked, of) = (Gate::new(), loading.clone());
    let seen = asked.clone();
    net.observe(move |event: &Event, _, net: &Net| {
        let assign = net.transition_named("Assign");
        if matches!(event, Event::Failed { transition, .. } if Some(*transition) == assign)
            && of.cancel_asked()
        {
            seen.open();
        }
    });
    let assigning = fire(&mut net, "Assign");
    signal.arrivals(1);
    pool.steps_end();
    assert_eq!(net.cancel_in_flight(), [assigning.clone(), loading.clone()]);
    for firing in [&assigning, &loading] {
        assert_eq!(kind(firing), Some(FailureKind::Cancelled));
    }
    asked.pass();
    assert_eq!(at(&mut net, &["Waiting"], |player| count(player, "Ask")), 1);
    gate.open();
}

/// An async function moves the player with the work inside.
#[test]
fn an_async_function_moves_the_token_with_the_work_inside() {
    let (gate, signal) = (Gate::new(), Signal::new());
    let mut net = hall_moved_by_a_task(player(&gate), &signal);
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    let assigning = fire(&mut net, "Assign");
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(loading.outcome().is_none());
    signal.give();
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&assigning) && landed(&loading));
    assert_eq!(data(&mut net, &["Lobby"]), [1]);
}

#[cfg(feature = "serde")]
#[test]
fn a_copy_made_during_a_move_has_the_token_in_its_old_place_and_the_work_never_made() {
    let (gate, moves) = (Gate::new(), Gate::new());
    use petritype::{BuildError, Params, Templates};
    let mut templates = Templates::new();
    let held = gate.clone();
    templates.register("Player", move |_: &Params| {
        Ok::<_, BuildError>(player(&held))
    });
    let (inner, held) = (templates.clone(), moves.clone());
    templates.register("Hall", move |_: &Params| {
        let player = inner.build("Player", &Params::new()).unwrap();
        Ok::<_, BuildError>(hall(vec![player], |b, places| {
            assign(b, places, &held);
        }))
    });
    let mut net = templates.build("Hall", &Params::new()).unwrap();
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    fire(&mut net, "Assign");
    let mut copy = templates.scope(|| net.duplicate()).unwrap();
    assert_eq!((count(&copy, "Waiting"), count(&copy, "Lobby")), (1, 0));
    at(&mut copy, &["Waiting"], |player| {
        assert_eq!((count(player, "Ask"), count(player, "Data")), (1, 0));
        assert_eq!(player.counts(), petritype::Counts::default());
    });
    gate.open();
    moves.open();
    returns.take(2);
    net.catch_up().unwrap();
    assert!(landed(&loading));
    assert_eq!(data(&mut copy, &["Waiting"]), Vec::<u32>::new());
}

// ----- a run that ends while the work inside is in flight -------------------------

/// How a run ends, nothing more to launch.
const ENDS: [&str; 3] = ["at rest", "its instant", "a stop"];

fn run_to(net: &mut Net, mode: Mode, end: &'static str) -> RunSummary {
    patiently("the run", net, move |net| match end {
        "a stop" => {
            let signal = RunSignal::new();
            signal.stop();
            drivers::run_indefinitely(net, mode, None, &signal, |_| {})
        }
        // The real clock may move on between the reading and the run, which
        // then refuses the instant as past and has done nothing: read again.
        _ => loop {
            let until = (end == "its instant").then(|| net.now());
            let limits = Limits {
                until,
                ..Limits::default()
            };
            match drivers::run(net, mode, limits) {
                Err(DriverError::BeforeNow { .. }) => {}
                ran => break ran,
            }
        },
    })
    .unwrap()
}

/// What `summary` says the work in the player is held by: the way to the
/// place of the player, that place, the name of the holder's transition and
/// the way to it.
#[track_caller]
fn held_by(summary: &RunSummary) -> (&str, usize, &str, &str, Option<usize>) {
    assert!(!summary.quiesced, "{summary:?}");
    let Some(Waiting::Held(held)) = &summary.waiting else {
        panic!("{summary:?}");
    };
    assert_eq!(held.holder.state, HolderState::Keeps);
    assert!(!held.holder.cancel_asked);
    let token = held.token.as_ref().expect("the token that carries it");
    let way = held.holder.path.as_ref().map(Vec::len);
    let holder = held.holder.name.as_str();
    (&held.words, held.path.len(), &token.name, holder, way)
}

/// Asserts that `summary`, of a run that was stopped, names `Load`, in flight
/// in the player's net, held back by the net's hold of `Assign` alone. It has
/// no one answer, for which functions would be asked (`rules/firing.md` 36).
#[track_caller]
fn stopped_beside_the_work(summary: &RunSummary) {
    assert_eq!(summary.reasons, [EndReason::Stopped, EndReason::Waiting]);
    assert!(
        !summary.quiesced && summary.waiting.is_none(),
        "{summary:?}"
    );
    let flying = |each: &&WaitedFor| each.kind == WaitedForKind::InFlight;
    let work: Vec<_> = summary.waits_for.iter().filter(flying).collect();
    let [work] = work[..] else {
        panic!("{summary:?}");
    };
    assert_eq!(work.name.as_deref(), Some("Load"));
    let [HeldBackBy::HeldNet { holder, .. }] = &work.held_back_by[..] else {
        panic!("{work:?}");
    };
    assert_eq!(holder.state, HolderState::Keeps);
    assert_eq!(holder.name, "Assign");
}

/// Asserts that `summary`, of a run that ended by `end`, waits for nothing. One
/// that was stopped does not say that the net is at rest.
#[track_caller]
fn waits_for_nothing(summary: &RunSummary, end: &str) {
    assert!(summary.waiting.is_none(), "{summary:?}");
    assert!(summary.waits_for.is_empty(), "{summary:?}");
    assert_eq!(summary.quiesced, end != "a stop", "{summary:?}");
}

/// `Assign`, async, fails as its future begins, which leaves the loan of the
/// player with the program.
fn keeps_its_loan(
    b: &mut NetBuilder,
    (from, to): (PlaceRef<Net>, PlaceRef<Net>),
    keep: Sender<Loan<Net>>,
) {
    let keep = Mutex::new(keep);
    b.transition_async(
        "Assign",
        (TakeArc::new(from).named("x"),),
        (to.named("q").passing_on("x"),),
        move |x: Loan<Net>| {
            keep.lock().unwrap().send(x).unwrap();
            async { Err::<(PassOn<Net>,), _>(std::io::Error::other("no seat")) }
        },
    )
    .switched_off_when_failed(true);
}

/// A run waits for no loan the program keeps, which nothing tells it of. It
/// ends, and says that the net is not at rest, and what keeps the work in
/// flight, until the loan is dropped (`rules/firing.md` 4).
#[test]
fn a_run_that_ends_while_a_loan_kept_holds_work_in_flight_is_not_at_rest() {
    for mode in MODES {
        for end in ENDS {
            let (gate, hand) = (Gate::new(), ManualTime::new(nine()));
            let (keep, kept) = channel();
            let mut net = hall(vec![player(&gate)], |b, places| {
                b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
                keeps_its_loan(b, (places.waiting, places.lobby), keep);
            });
            let pool = Pool::new(1);
            net.set_spawner(pool.spawner()).unwrap();
            let returns = Returns::of(&mut net);
            let loading = load(&mut net, &["Waiting"]);
            let assigning = fire(&mut net, "Assign");
            returns.next();
            net.catch_up().unwrap();
            assert_eq!(kind(&assigning), Some(FailureKind::TransitionFunction));
            let loan = kept.recv().unwrap();
            let token = net.tokens(place(&net, "Waiting")).next().unwrap().0;
            for returned in [false, true] {
                if returned {
                    gate.open();
                    returns.next();
                }
                let summary = run_to(&mut net, mode, end);
                let words = format!(
                    "a net of token {token} of place \"Waiting\" has a firing in flight and is \
                     held still: a loan that firing {} of transition \"Assign\" was handed keeps \
                     the token that carries it, until it is dropped",
                    assigning.id()
                );
                let holder = (words.as_str(), 0, "Waiting", "Assign", Some(0));
                match end {
                    "a stop" => stopped_beside_the_work(&summary),
                    _ => assert_eq!(held_by(&summary), holder, "{mode:?}, {end}"),
                }
                assert!(loading.outcome().is_none(), "{mode:?}, {end}");
            }
            drop(loan);
            net.catch_up().unwrap();
            let summary = run_to(&mut net, mode, end);
            assert!(landed(&loading), "{mode:?}, {end}");
            waits_for_nothing(&summary, end);
        }
    }
}

/// The hall of `keeps_its_loan` on a clock that stands still, beside what
/// `declare` adds, inside a town where `inside` says so: `Load` is in flight
/// in the player's net, and the program keeps the loan of the player.
fn kept_on_a_still_clock(
    gate: &Gate,
    inside: bool,
    declare: impl FnOnce(&mut NetBuilder),
) -> (Net, Loan<Net>, Returns, Pool) {
    let (keep, kept) = channel();
    let mut net = hall(vec![player(gate)], |b, places| {
        b.clock(Clock::simulated(nine()));
        keeps_its_loan(b, (places.waiting, places.lobby), keep);
        declare(b);
    });
    if inside {
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(nine()));
        b.subnet_place("Hall", net);
        net = b.build().unwrap();
    }
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    in_the_hall(&mut net, inside, |hall| {
        load(hall, &["Waiting"]);
        fire(hall, "Assign");
    });
    returns.next();
    net.catch_up().unwrap();
    (net, kept.recv().unwrap(), returns, pool)
}

fn in_the_hall<R>(net: &mut Net, inside: bool, act: impl FnOnce(&mut Net) -> R) -> R {
    match inside {
        true => net.subnet_scope(place(net, "Hall"), act).unwrap(),
        false => act(net),
    }
}

/// A run until an instant moves a clock that stands still only while nothing
/// is in flight anywhere in its tree, a net that a kept loan holds included
/// (`rules/firing.md` 4, `rules/time.md` 26): it ends where the clock stands,
/// and names what keeps the firing in flight. A run with no instant ends so
/// too. Once the loan is dropped, a run goes on to its instant.
#[test]
fn a_run_moves_no_clock_while_a_loan_kept_holds_work_in_flight() {
    for mode in MODES {
        for inside in [false, true] {
            let gate = Gate::new();
            let (mut net, loan, returns, _pool) = kept_on_a_still_clock(&gate, inside, |_| {});
            let run = |net: &mut Net, until| {
                in_the_hall(net, inside, |hall| {
                    let limits = Limits {
                        until,
                        ..Limits::default()
                    };
                    drivers::run(hall, mode, limits).unwrap()
                })
            };
            for until in [Some(nine() + MINUTE), None] {
                let summary = run(&mut net, until);
                let (_, _, at, holder, _) = held_by(&summary);
                assert_eq!((at, holder), ("Waiting", "Assign"));
                assert_eq!(net.now(), nine(), "{mode:?}, inside: {inside}, {until:?}");
            }
            gate.open();
            returns.next();
            drop(loan);
            let summary = run(&mut net, Some(nine() + MINUTE));
            assert!(summary.quiesced && summary.waiting.is_none(), "{summary:?}");
            assert_eq!(net.now(), nine() + MINUTE, "{mode:?}, inside: {inside}");
        }
    }
}

/// Nor does it move the clock to what is due on its way.
#[test]
fn a_run_comes_to_nothing_due_while_a_loan_kept_holds_work_in_flight() {
    for mode in MODES {
        for inside in [false, true] {
            let gate = Gate::new();
            let (mut net, loan, returns, _pool) = kept_on_a_still_clock(&gate, inside, |b| {
                b.transition("Ring", (), (), || {})
                    .inline()
                    .timing(Timing::every(secs(40)));
            });
            for until in [Some(nine() + MINUTE), None] {
                let limits = Limits {
                    until,
                    ..Limits::default()
                };
                let summary = in_the_hall(&mut net, inside, |hall| {
                    drivers::run(hall, mode, limits).unwrap()
                });
                assert_eq!((summary.counts.landed, net.now()), (0, nine()), "{mode:?}");
                let (_, _, at, holder, _) = held_by(&summary);
                assert_eq!((at, holder), ("Waiting", "Assign"));
            }
            gate.open();
            returns.next();
            drop(loan);
        }
    }
}

/// So too where the function that moved the player is abandoned, and the run
/// ends without waiting for its return.
#[test]
fn a_run_that_ends_while_an_abandoned_function_holds_work_in_flight_is_not_at_rest() {
    for mode in MODES {
        for end in ["its instant", "a stop"] {
            let (gate, moves, hand) = (Gate::new(), Gate::new(), ManualTime::new(nine()));
            let mut net = hall(vec![player(&gate)], |b, places| {
                b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
                assign(b, places, &moves)
                    .real_time_limit(secs(10))
                    .switched_off_when_failed(true);
            });
            let returns = Returns::of(&mut net);
            let loading = load(&mut net, &["Waiting"]);
            let assigning = fire(&mut net, "Assign");
            moves.arrivals(1);
            hand.move_on(secs(10));
            net.catch_up().unwrap();
            assert_eq!(kind(&assigning), Some(FailureKind::TimedOut));
            let summary = run_to(&mut net, mode, end);
            if end == "a stop" {
                stopped_beside_the_work(&summary);
            } else {
                let (words, path, at, holder, way) = held_by(&summary);
                assert_eq!((path, at), (0, "Waiting"));
                assert_eq!((holder, way), ("Assign", Some(0)));
                assert!(
                    words.ends_with(
                        "has a firing in flight and is held still: the function of firing 1 of \
                         transition \"Assign\", abandoned when its firing ran out of time, was \
                         handed the token that carries it, until it returns"
                    ),
                    "{words}"
                );
            }
            assert!(loading.outcome().is_none());
            gate.open();
            moves.open();
            returns.take(2);
            net.catch_up().unwrap();
            let summary = run_to(&mut net, mode, end);
            assert!(landed(&loading), "{mode:?}, {end}");
            waits_for_nothing(&summary, end);
        }
    }
}

/// Stopped with something it could still launch, a run names nothing it waits
/// for, as whatever is in flight.
#[test]
fn a_run_stopped_with_something_to_launch_waits_for_nothing() {
    let gate = Gate::new();
    let (keep, kept) = channel();
    let mut net = hall(vec![player(&gate)], |b, places| {
        keeps_its_loan(b, (places.waiting, places.lobby), keep);
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let inputs = (TakeArc::new(jobs).named("x"),);
        b.transition("Job", inputs, (), |_: Lent<u32>| {}).inline();
    });
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let loading = load(&mut net, &["Waiting"]);
    fire(&mut net, "Assign");
    returns.next();
    net.catch_up().unwrap();
    let stopped = run_to(&mut net, Mode::Concurrent, "a stop");
    assert_eq!((stopped.quiesced, stopped.waiting), (false, None));
    let summary = run_to(&mut net, Mode::Concurrent, "at rest");
    assert_eq!(summary.counts.landed, 1, "Job");
    assert_eq!(held_by(&summary).3, "Assign");
    drop(kept);
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&loading));
}

/// The player is named where it is, and the holder where that is: in a net
/// inside, and at the port of a subnet, taken from it by the net around.
#[test]
fn a_run_names_the_loan_that_holds_work_in_flight_wherever_that_is() {
    for (at_a_port, end) in [false, true]
        .into_iter()
        .flat_map(|at| ENDS.map(|end| (at, end)))
    {
        let gate = Gate::new();
        let (keep, kept) = channel();
        let mut b = NetBuilder::new();
        b.exposed();
        let door = b.place_nested::<Net>("Door");
        b.port(door);
        let hall = b.place_nested::<Net>("Hall");
        let players = vec![deeper(player(&gate), 1)];
        b.seed(door, players);
        if !at_a_port {
            keeps_its_loan(&mut b, (door, hall), keep.clone());
        }
        let room = b.build().unwrap();
        let mut b = NetBuilder::new();
        b.exposed();
        let lobby = b.place_nested::<Net>("Lobby");
        let room = b.subnet_place("Room", room);
        let door = b.port_of::<Net>(room, "Door");
        if at_a_port {
            keeps_its_loan(&mut b, (door, lobby), keep);
        }
        let mut net = b.build().unwrap();
        let pool = Pool::new(1);
        net.set_spawner(pool.spawner()).unwrap();
        let loading = load(&mut net, &["Room", "Door", "Seats"]);
        let assigning = match at_a_port {
            true => fire(&mut net, "Assign"),
            false => at(&mut net, &["Room"], |room| fire(room, "Assign")),
        };
        let summary = run_to(&mut net, Mode::Concurrent, end);
        assert!(kind(&assigning).is_some(), "the run failed it");
        if end == "a stop" {
            stopped_beside_the_work(&summary);
        } else {
            let (words, path, place, holder, way) = held_by(&summary);
            assert_eq!((path, place, holder), (1, "Door", "Assign"));
            assert_eq!(way, Some(usize::from(!at_a_port)));
            assert!(
                words.ends_with("until it is dropped (in the net of the subnet place \"Room\")"),
                "{words}"
            );
        }
        drop(kept);
        gate.open();
        run_to(&mut net, Mode::Concurrent, "at rest");
        assert!(landed(&loading));
    }
}

/// A hall whose player, at a place its step enters, has `Load` enabled.
fn hall_stepping(gate: &Gate, declare: impl FnOnce(&mut NetBuilder, Places)) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let places = Places {
        waiting: b.place_nested::<Net>("Waiting"),
        lobby: b.place_nested::<Net>("Lobby"),
        out: b.place::<u32>("Out"),
    };
    b.seed(places.waiting, [player(gate)]);
    declare(&mut b, places);
    b.build().unwrap()
}

/// With something enabled in the player's net and nothing in flight, the net
/// that holds the player waits for what keeps it: the loan, as it does for an
/// abandoned function (`rules/time.md` 20). It is so asked at any time, and
/// as a run ends.
#[test]
fn a_loan_kept_holds_what_is_enabled_in_the_token_s_net_and_is_named() {
    for mode in MODES {
        for end in ENDS {
            let (gate, hand) = (Gate::opened(), ManualTime::new(nine()));
            let (keep, kept) = channel();
            let mut net = hall_stepping(&gate, |b, places| {
                b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
                keeps_its_loan(b, (places.waiting, places.lobby), keep);
            });
            let pool = Pool::new(1);
            net.set_spawner(pool.spawner()).unwrap();
            let returns = Returns::of(&mut net);
            let assigning = fire(&mut net, "Assign");
            returns.next();
            net.catch_up().unwrap();
            assert_eq!(kind(&assigning), Some(FailureKind::TransitionFunction));
            let loan = kept.recv().unwrap();
            let token = net.tokens(place(&net, "Waiting")).next().unwrap().0;
            let summary = run_to(&mut net, mode, end);
            let words = format!(
                "a net of token {token} of place \"Waiting\" has something enabled and is held \
                 still: a loan that firing {} of transition \"Assign\" was handed keeps the token \
                 that carries it, until it is dropped",
                assigning.id()
            );
            let holder = (words.as_str(), 0, "Waiting", "Assign", Some(0));
            if end == "a stop" {
                // What is enabled there would have to be asked.
                waits_for_nothing(&summary, end);
            } else {
                assert_eq!(held_by(&summary), holder, "{mode:?}, {end}");
                assert_eq!(net.waiting(), summary.waiting, "{mode:?}, {end}");
            }
            assert_eq!(summary.counts.launched, 0);
            drop(loan);
            let summary = run_to(&mut net, mode, "at rest");
            assert!(summary.quiesced && summary.waiting.is_none(), "{summary:?}");
            assert_eq!(data(&mut net, &["Waiting"]), [1], "{mode:?}, {end}");
        }
    }
}

/// So too of a loan of a token read, kept once its firing has landed.
#[test]
fn a_read_loan_kept_past_its_firing_s_landing_is_named() {
    let (keep, kept) = channel();
    let keep = Mutex::new(keep);
    let mut net = hall_stepping(&Gate::opened(), |b, places| {
        let bell = b.place::<u32>("Bell");
        b.seed(bell, [1]);
        b.transition_async(
            "Look",
            (
                ReadArc::new(places.waiting).named("player"),
                TakeArc::new(bell).named("bell"),
            ),
            (),
            move |player: ReadLoan<Net>, _: Loan<u32>| {
                keep.lock().unwrap().send(player).unwrap();
                async {}
            },
        );
    });
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let looking = fire(&mut net, "Look");
    returns.next();
    net.catch_up().unwrap();
    assert!(landed(&looking));
    let summary = run_to(&mut net, Mode::Concurrent, "at rest");
    let (words, .., holder, _) = held_by(&summary);
    assert_eq!(holder, "Look");
    assert!(
        words.contains("has something enabled and is held still: a loan that firing 1 of"),
        "{words}"
    );
    drop(kept);
    let summary = run_to(&mut net, Mode::Concurrent, "at rest");
    assert!(summary.quiesced, "{summary:?}");
}

/// The player stands at the port of a subnet, and a firing of the net around
/// had taken it: the way to each is told, for a loan and for an abandoned
/// function.
#[test]
fn what_keeps_a_token_at_a_port_from_the_net_around_is_named_with_something_enabled_in_it() {
    for loan in [true, false] {
        let (moves, hand) = (Gate::new(), ManualTime::new(nine()));
        let (keep, kept) = channel();
        let mut b = NetBuilder::new();
        b.exposed();
        let door = b.place_nested::<Net>("Door");
        b.port(door);
        b.seed(door, [player(&Gate::opened())]);
        let room = b.build().unwrap();
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let lobby = b.place_nested::<Net>("Lobby");
        let out = b.place::<u32>("Out");
        let room = b.subnet_place("Room", room);
        let waiting = b.port_of::<Net>(room, "Door");
        if loan {
            keeps_its_loan(&mut b, (waiting, lobby), keep);
        } else {
            let places = Places {
                waiting,
                lobby,
                out,
            };
            assign(&mut b, places, &moves)
                .real_time_limit(secs(10))
                .switched_off_when_failed(true);
        }
        let mut net = b.build().unwrap();
        let pool = Pool::new(1);
        net.set_spawner(pool.spawner()).unwrap();
        let returns = Returns::of(&mut net);
        fire(&mut net, "Assign");
        if loan {
            returns.next();
        } else {
            moves.arrivals(1);
            hand.move_on(secs(10));
        }
        net.catch_up().unwrap();
        let summary = run_to(&mut net, Mode::Concurrent, "its instant");
        let (words, path, at, holder, way) = held_by(&summary);
        assert_eq!((path, at, holder, way), (1, "Door", "Assign", Some(0)));
        assert!(
            words.contains("has something enabled and is held still: "),
            "{words}"
        );
        drop(kept);
        moves.open();
    }
}

// ----- what a loan the program keeps refuses -------------------------------------------

/// `Assign`, async, whose loan of the unit in `Bay` the program keeps, and `Take`,
/// which would take the unit: in one net, or, `at_a_port`, `Bay` being the port of a subnet `Yard`.
fn a_loan_is_kept(at_a_port: bool) -> (Net, PlaceRef<u32>, Loan<u32>, Pool) {
    let mut b = NetBuilder::new();
    b.exposed();
    let bay = if at_a_port {
        let mut yard = NetBuilder::new();
        let bay = yard.place::<u32>("Bay");
        yard.port(bay);
        yard.seed(bay, [7]);
        let yard = b.subnet_place("Yard", yard.build().unwrap());
        b.port_of::<u32>(yard, "Bay")
    } else {
        let bay = b.place::<u32>("Bay");
        b.seed(bay, [7]);
        bay
    };
    let (keep, kept) = channel();
    let keep = Mutex::new(keep);
    b.transition_async(
        "Assign",
        (TakeArc::new(bay).named("unit"),),
        (),
        move |unit: Loan<u32>| {
            keep.lock().unwrap().send(unit).unwrap();
            async { Err::<(), _>(std::io::Error::other("no seat")) }
        },
    )
    .switched_off_when_failed(true);
    b.transition(
        "Take",
        (TakeArc::new(bay).named("unit"),),
        (),
        |_: Lent<u32>| (),
    );
    let mut net = b.build().unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    fire(&mut net, "Assign");
    returns.next();
    net.catch_up().unwrap();
    let loan = kept.recv().unwrap();
    (net, bay, loan, pool)
}

/// The refusals of a token that a loan keeps, the wait for it and the list of
/// who holds it name the loan and the firing it was handed in
/// (`rules/in-rust.md` 16).
#[test]
fn what_a_kept_loan_refuses_names_the_loan() {
    for at_a_port in [false, true] {
        let (mut net, bay, loan, _pool) = a_loan_is_kept(at_a_port);
        let (assign, take) = {
            let named = |name| net.transition_named(name).unwrap();
            (named("Assign"), named("Take"))
        };
        let (token, _) = net.tokens(bay.id()).next().unwrap();
        let refused = net.fire(take).unwrap_err();
        let NetError::TokensBeingRead {
            reader: Some((reader, _)),
            firing: Some(firing),
            abandoned: None,
            loan: true,
            takes: true,
            ref path,
            ..
        } = refused
        else {
            panic!("{refused:?}")
        };
        assert_eq!((reader, path.len()), (assign, 0));
        let words = format!(
            "transition \"Take\" waits for a free token: a loan that firing {firing} of transition \
             \"Assign\" was handed keeps a token it would take, until it is dropped"
        );
        assert_eq!(refused.to_string(), words);

        let Some(Waiting::FreeToken(waiting)) = net.waiting() else {
            panic!("{:?}", net.waiting())
        };
        assert_eq!(waiting.words, words);
        let holder = waiting.holder.expect("the firing the loan was handed in");
        assert_eq!((holder.firing, holder.name.as_str()), (firing, "Assign"));
        assert_eq!(holder.state, HolderState::Keeps);

        let held_by = net.token_held_by(bay.id(), token);
        assert_eq!(held_by.len(), 1, "{held_by:?}");
        assert_eq!((held_by[0].firing, held_by[0].transition), (firing, assign));
        assert!(!held_by[0].reserved && !held_by[0].between_tries);

        let refused = net.remove(bay.id(), token).unwrap_err();
        assert!(
            matches!(&refused, NetError::BeingRead { firing: Some(id), loan: true, .. } if *id == firing),
            "{refused:?}"
        );
        assert_eq!(
            refused.to_string(),
            format!(
                "cannot remove a token from place \"Bay\" ({:?}): a loan that firing {firing} of \
                 transition \"Assign\" was handed keeps token {token:?}, until it is dropped",
                bay.id()
            )
        );

        drop(loan);
        net.catch_up().unwrap();
        assert!(net.token_held_by(bay.id(), token).is_empty());
        assert_eq!(net.waiting(), None);
        net.fire(take).unwrap();
    }
}

/// A loan that a function of a subnet was handed of a token at its port is listed and
/// named in the net around, with the way down to the firing.
#[test]
fn a_loan_of_a_subnet_s_function_is_named_in_the_net_around() {
    let (keep, kept) = channel();
    let keep = Mutex::new(keep);
    let mut yard = NetBuilder::new();
    yard.exposed();
    let bay = yard.place::<u32>("Bay");
    yard.port(bay);
    yard.seed(bay, [7]);
    yard.transition_async(
        "Assign",
        (TakeArc::new(bay).named("unit"),),
        (),
        move |unit: Loan<u32>| {
            keep.lock().unwrap().send(unit).unwrap();
            async { Err::<(), _>(std::io::Error::other("no seat")) }
        },
    )
    .switched_off_when_failed(true);
    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.subnet_place("Yard", yard.build().unwrap());
    let bay = b.port_of::<u32>(yard, "Bay");
    let take = TakeArc::new(bay).named("unit");
    b.transition("Take", (take,), (), |_: Lent<u32>| ());
    let mut net = b.build().unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    net.subnet_scope(yard.id(), |yard| drop(fire(yard, "Assign")))
        .unwrap();
    returns.next();
    net.catch_up().unwrap();
    let loan = kept.recv().unwrap();

    let (token, _) = net.tokens(bay.id()).next().unwrap();
    let held_by = net.token_held_by(bay.id(), token);
    let inside = net.subnet(yard.id()).unwrap();
    assert_eq!(held_by, inside.token_held_by(place(inside, "Bay"), token));
    assert_eq!(held_by.len(), 1, "{held_by:?}");
    let take = net.transition_named("Take").unwrap();
    let refused = net.fire(take).unwrap_err();
    let NetError::TokensBeingRead {
        reader: Some((reader, _)),
        firing: Some(firing),
        loan: true,
        ref path,
        ..
    } = refused
    else {
        panic!("{refused:?}")
    };
    assert_eq!(
        (reader, firing, path.len()),
        (held_by[0].transition, held_by[0].firing, 1)
    );
    let Some(Waiting::FreeToken(waiting)) = net.waiting() else {
        panic!("{:?}", net.waiting())
    };
    assert!(
        waiting.words.contains("transition \"Assign\" of net \""),
        "{waiting:?}"
    );
    drop(loan);
    net.subnet_scope(yard.id(), |yard| drop(yard.catch_up()))
        .unwrap();
    assert!(net.token_held_by(bay.id(), token).is_empty());
}

/// A firing between tries still reads its token, whatever loan of an earlier try is
/// kept: it is listed once, and named as what reads.
#[test]
fn a_firing_between_tries_is_named_before_a_loan_of_its_own() {
    let mut b = NetBuilder::new();
    b.exposed();
    let bay = b.place::<u32>("Bay");
    b.seed(bay, [7]);
    let (keep, kept) = channel();
    let keep = Mutex::new(keep);
    b.clock(Clock::simulated(nine()));
    b.transition_async(
        "Look",
        (ReadArc::new(bay).named("unit"),),
        (),
        move |unit: ReadLoan<u32>| {
            keep.lock().unwrap().send(unit).unwrap();
            async { Err::<(), _>(std::io::Error::other("too dark")) }
        },
    )
    .tries(2)
    .wait_between_tries(Timing::after(MINUTE));
    let mut net = b.build().unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let looking = fire(&mut net, "Look");
    returns.next();
    net.catch_up().unwrap();
    let _loan = kept.recv().unwrap();
    let (token, _) = net.tokens(bay.id()).next().unwrap();
    let held_by = net.token_held_by(bay.id(), token);
    assert_eq!(held_by.len(), 1, "{held_by:?}");
    assert!(held_by[0].between_tries, "{held_by:?}");
    let refused = net.remove(bay.id(), token).unwrap_err();
    assert!(
        matches!(&refused, NetError::BeingRead { firing: Some(id), loan: false, .. }
            if *id == looking.id()),
        "{refused:?}"
    );
}
