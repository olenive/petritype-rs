//! `PlaceInfo::serializable`, the owned `Topology`, `Snapshot::arcs`, and
//! `Serialize` on `Event`, `ArcInfo` and `ArcKind`.
//!
//! All of it is additive, for a reader that lives on another thread (a
//! runner serving a net to a viewer, or the Bevy visualiser) and needs the
//! net's *shape* without a borrow, and its events as JSON (DESIGN §19.2). A
//! **topology** is that shape: places, transitions and arcs in the core's
//! ids, with no tokens and no switches, so most of what is tested here is
//! that it agrees with the read API item for item, that `Net` and `Snapshot`
//! give the same one, and that state does not leak into it.
//!
//! An output arc reads back as its name, its ends and what it declares, in
//! declared order, whatever form the transition function gives its results
//! in (a tuple, a routed enum, a `Result`, a placement function), and a
//! transition in flight lists the same arcs as an idle one.

use petritype::{
    ArcInfo, ArcKind, AtMost, Command, Count, Does, InhibitorArc, Lent, Net, NetBuilder,
    OutputCount, Param, PassOn, PlaceId, Placement, PlacementFunction, ReadArc, ResetArc, Routed,
    TakeArc, Topology,
};

use crate::support;
use support::Waiting;

/// A read arc of one token, lent where it lies.
const READ: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::One,
};
/// A reset arc that waits for a token.
const RESET_AT_LEAST_1: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::All {
        at_least: 1,
        at_most: None,
    },
};
/// A take arc of one token.
const TAKE: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::One,
};

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Scale(u32);

/// `Inbox -Take-> Weigh -> Heavy`, with a `Scale` parameter, and
/// `Heavy -Reset-> Batch -> Batches`, with `Limit` read by `Batch`. A
/// take, a reset arc with a least of 1 and a read, two transitions, and a
/// parameter.
fn mixed_net() -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let heavy = b.place::<u32>("Heavy");
    let batches = b.place::<Vec<u32>>("Batches");
    let limit = b.place::<u32>("Limit");
    b.port(inbox);
    b.seed(inbox, [3, 30]);
    b.seed(limit, [100]);
    b.param("scale", Scale(1));
    b.transition(
        "Weigh",
        (
            TakeArc::new(inbox).named("inbox"),
            Param::<Scale>::named("scale"),
        ),
        (heavy.named("heavy").at_most(1),),
        |n: Lent<u32>, scale: Scale| (Some(*n * scale.0).filter(|w| *w > 10),),
    );
    b.transition(
        "Batch",
        (
            ResetArc::new(heavy).at_least(1).named("heavy"),
            ReadArc::new(limit).named("limit"),
        ),
        (batches.named("batches"),),
        |all: Vec<Lent<u32>>, limit: &u32| {
            let under = all.iter().map(|n| **n).filter(|n| *n <= *limit);
            (under.collect::<Vec<u32>>(),)
        },
    );
    b.build().expect("the net is well formed")
}

#[test]
fn an_ordinary_place_is_not_serializable() {
    let net = mixed_net();
    assert!(net.places().all(|(_, info)| !info.serializable));
    assert!(net.topology().places.iter().all(|p| !p.serializable));
}

#[cfg(feature = "serde")]
#[test]
fn a_place_marked_serializable_says_so() {
    let mut b = NetBuilder::new();
    let counts = b.place::<u32>("Counts");
    let notes = b.place::<String>("Notes");
    b.serializable(counts);
    let net = b.build().unwrap();

    let flags: Vec<_> = net.places().map(|(_, info)| info.serializable).collect();
    assert_eq!(flags, [true, false]);

    let topology = net.topology();
    assert_eq!(topology.places[0].id, counts.id());
    assert!(topology.places[0].serializable);
    assert_eq!(topology.places[1].id, notes.id());
    assert!(!topology.places[1].serializable, "Notes was not marked");
}

#[test]
fn a_topology_agrees_with_the_read_api_item_for_item() {
    let net = mixed_net();
    let topology = net.topology();

    assert_eq!(topology.places.len(), net.places().count());
    for (place, (id, info)) in topology.places.iter().zip(net.places()) {
        assert_eq!(place.id, id);
        assert_eq!(place.name, info.name);
        assert_eq!(place.type_name, info.type_name);
        assert_eq!(place.serializable, info.serializable);
    }

    assert_eq!(topology.transitions.len(), net.transitions().count());
    for (transition, (id, info)) in topology.transitions.iter().zip(net.transitions()) {
        assert_eq!(transition.id, id);
        assert_eq!(transition.name, info.name);
        assert_eq!(transition.inputs, info.inputs);
        assert_eq!(transition.params, info.params);
        assert_eq!(transition.outputs, info.outputs);
    }

    assert_eq!(topology.arcs, net.arcs().collect::<Vec<_>>());
    assert_eq!(topology.topology_counter, net.topology_counter());

    // Spot checks, so that agreement is not agreement on nothing.
    assert_eq!(topology.transitions[0].params.len(), 1);
    assert_eq!(
        topology.transitions[1].inputs[1].1, READ,
        "Limit is read through a read arc"
    );
    assert_eq!(topology.arcs.len(), 5);
}

#[test]
fn index_is_id() {
    let topology = mixed_net().topology();
    for (index, place) in topology.places.iter().enumerate() {
        assert_eq!(place.id.to_string(), index.to_string());
    }
    for (index, transition) in topology.transitions.iter().enumerate() {
        assert_eq!(transition.id.to_string(), index.to_string());
    }
}

#[test]
fn tokens_and_firings_do_not_change_the_topology() {
    let mut net = mixed_net();
    let before = net.topology();

    let inbox = net.place_named("Inbox").unwrap();
    net.apply(Command::Extend {
        place: inbox,
        tokens: vec![Box::new(99_u32)],
        net: None,
    })
    .expect("Inbox holds u32");
    assert_eq!(net.count(inbox), 3);
    assert_eq!(net.topology(), before, "a token is state");

    net.step_one().unwrap();
    let batch = net.transition_named("Batch").unwrap();
    net.switch_off(batch).unwrap();
    assert_eq!(net.topology(), before, "a firing and a switch are state");
}

#[test]
fn a_snapshot_has_the_same_arcs_and_topology_as_its_net() {
    let mut net = mixed_net();
    net.step_one().unwrap();
    let snapshot = net.snapshot().unwrap();

    assert_eq!(
        snapshot.arcs().collect::<Vec<_>>(),
        net.arcs().collect::<Vec<_>>()
    );
    assert_eq!(snapshot.topology(), net.topology());
}

#[test]
fn a_topology_can_be_held_anywhere() {
    fn assert_owned<T: Send + Sync + Clone + 'static>() {}
    assert_owned::<Topology>();

    let topology = mixed_net().topology();
    let elsewhere = std::thread::spawn({
        let topology = topology.clone();
        move || topology.places.len()
    })
    .join()
    .unwrap();
    assert_eq!(elsewhere, topology.places.len());
}

#[test]
fn arcs_are_inputs_then_outputs_transition_by_transition() {
    let net = mixed_net();
    let place = |name| net.place_named(name).unwrap();
    let weigh = net.transition_named("Weigh").unwrap();
    let batch = net.transition_named("Batch").unwrap();
    let expected: Vec<ArcInfo> = vec![
        ArcInfo::Input {
            name: "inbox".to_owned(),
            place: place("Inbox"),
            transition: weigh,
            kind: TAKE,
            filter: None,
            reaches: Vec::new(),
            cancels_reserved: false,
        },
        ArcInfo::Output {
            name: "heavy".to_owned(),
            transition: weigh,
            place: place("Heavy"),
            count: OutputCount::Range {
                at_least: 0,
                at_most: AtMost::Number(1),
            },
            passes_on: None,
        },
        ArcInfo::Input {
            name: "heavy".to_owned(),
            place: place("Heavy"),
            transition: batch,
            kind: RESET_AT_LEAST_1,
            filter: None,
            reaches: Vec::new(),
            cancels_reserved: false,
        },
        ArcInfo::Input {
            name: "limit".to_owned(),
            place: place("Limit"),
            transition: batch,
            kind: READ,
            filter: None,
            reaches: Vec::new(),
            cancels_reserved: false,
        },
        ArcInfo::Output {
            name: "batches".to_owned(),
            transition: batch,
            place: place("Batches"),
            count: OutputCount::ONE,
            passes_on: None,
        },
    ];
    assert_eq!(net.arcs().collect::<Vec<_>>(), expected);
    assert_eq!(net.snapshot().unwrap().arcs().collect::<Vec<_>>(), expected);
}

/// The order of a topology's arcs that PROTOCOL.md §5.1 states: transition
/// by transition, each one's inputs as declared, then its inhibitor arcs in
/// the order of the calls, then its outputs as declared. `Ship`'s outputs
/// stand before `Close`'s input, its inhibitor arcs between its inputs and
/// its outputs, and every arc on a place declared out of the arcs' order,
/// so listing the net's inputs first, an inhibitor arc first or last, or
/// arcs by place would each fail.
#[test]
fn arcs_are_inputs_then_inhibitor_arcs_then_outputs_transition_by_transition() {
    let mut b = NetBuilder::new();
    let alarms = b.place::<u32>("Alarms");
    let hold = b.place::<u32>("Hold");
    let rates = b.place::<u32>("Rates");
    let orders = b.place::<u32>("Orders");
    let shipped = b.place::<u32>("Shipped");
    let log = b.place::<u32>("Log");
    let done = b.place::<u32>("Done");
    let ship = b
        .transition(
            "Ship",
            (
                TakeArc::new(orders).named("order"),
                ReadArc::new(rates).named("rate"),
            ),
            (
                shipped.named("shipped").passing_on("order"),
                log.named("log"),
            ),
            |order: Lent<u32>, rate: &u32| (order.pass_on(), *rate),
        )
        .inhibitor(InhibitorArc::new(hold).named("unheld"))
        .inhibitor(InhibitorArc::new(alarms).named("calm"))
        .id();
    let close = b
        .transition(
            "Close",
            (TakeArc::new(shipped).named("parcel"),),
            (done.named("done").passing_on("parcel"),),
            |parcel: Lent<u32>| (parcel.pass_on(),),
        )
        .id();
    let net = b.build().unwrap();
    let inhibit = ArcKind {
        does: Does::Inhibit,
        count: Count::Number(1),
    };
    let input = |name: &str, place: PlaceId, transition, kind| ArcInfo::Input {
        name: name.to_owned(),
        place,
        transition,
        kind,
        filter: None,
        reaches: Vec::new(),
        cancels_reserved: false,
    };
    let output =
        |name: &str, transition, place: PlaceId, passes_on: Option<&str>| ArcInfo::Output {
            name: name.to_owned(),
            transition,
            place,
            count: passes_on.map_or(OutputCount::ONE, |arc| {
                OutputCount::AsManyAs(arc.to_owned())
            }),
            passes_on: passes_on.map(str::to_owned),
        };
    let expected = vec![
        input("order", orders.id(), ship, TAKE),
        input("rate", rates.id(), ship, READ),
        input("unheld", hold.id(), ship, inhibit),
        input("calm", alarms.id(), ship, inhibit),
        output("shipped", ship, shipped.id(), Some("order")),
        output("log", ship, log.id(), None),
        input("parcel", shipped.id(), close, TAKE),
        output("done", close, done.id(), Some("parcel")),
    ];
    assert_eq!(net.arcs().collect::<Vec<_>>(), expected);
    assert_eq!(net.snapshot().unwrap().arcs().collect::<Vec<_>>(), expected);
    assert_eq!(net.topology().arcs, expected);
}

// ----- output arcs, whatever the form -------------------------------------------

#[derive(Debug, Clone, PartialEq, Routed)]
struct Small(u32);

#[derive(Debug, Clone, PartialEq, Routed)]
struct Large(u32);

#[derive(Routed)]
enum Size {
    Small(Small),
    Large(Large),
}

#[derive(Debug)]
struct Never;

impl std::fmt::Display for Never {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("never")
    }
}

impl std::error::Error for Never {}

/// Each output form reads back the same way: the output arcs as declared,
/// by name and place, in declared order, and nothing about the form.
#[test]
fn every_output_form_reads_back_as_its_arcs() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let small = b.place::<Small>("Small");
    let large = b.place::<Large>("Large");
    let a = b.place::<u32>("A");
    let z = b.place::<u32>("Z");
    let tuple = b
        .transition(
            "Tuple",
            (TakeArc::new(inbox).named("inbox"),),
            (a.named("a"), z.named("z")),
            |n: Lent<u32>| (*n, *n),
        )
        .id();
    let none = b
        .transition("Sink", (TakeArc::new(z).named("z"),), (), |_: Lent<u32>| {})
        .id();
    let routed = b
        .transition(
            "Sort",
            (TakeArc::new(a).named("a"),),
            (
                small.named("small").at_most(1),
                large.named("large").at_most(1),
            ),
            |n: Lent<u32>| {
                if *n < 10 {
                    Size::Small(Small(*n))
                } else {
                    Size::Large(Large(*n))
                }
            },
        )
        .id();
    let arcs = (
        a.named("a").passing_on("inbox").at_least(0),
        z.named("z").passing_on("inbox").at_least(0),
    );
    let (to_a, to_z) = (arcs.0.arc_ref(), arcs.1.arc_ref());
    let named = b
        .transition(
            "Pick",
            (TakeArc::new(inbox).named("inbox"),),
            arcs,
            (|n: Lent<u32>| (n.is_multiple_of(2), n.pass_on())).placement_function(
                "by_parity",
                move |(even, n): (bool, PassOn<u32>)| {
                    Placement::new().along(if even { &to_a } else { &to_z }, n)
                },
            ),
        )
        .id();
    let arcs = (
        a.named("a").passing_on("z"),
        inbox.named("inbox").at_most(1),
    );
    let to_a = arcs.0.arc_ref();
    let fallible = b
        .transition(
            "Maybe",
            (TakeArc::new(z).named("z"),),
            arcs,
            (|n: Lent<u32>| -> Result<PassOn<u32>, Never> { Ok(n.pass_on()) })
                .placement_function("along_a", move |n: PassOn<u32>| {
                    Placement::new().along(&to_a, n)
                }),
        )
        .id();
    let arcs = (z.named("z"), inbox.named("inbox").at_most(1));
    let to_z = arcs.0.arc_ref();
    let wrapped = b
        .transition(
            "Wrapped",
            (TakeArc::new(a).named("a"),),
            arcs,
            (|n: Lent<u32>| *n)
                .placement_function("along_z", move |n: u32| Placement::new().along(&to_z, n)),
        )
        .id();
    let net = b.build().unwrap();

    let outputs = |t| {
        let (_, info) = net.transitions().find(|(id, _)| *id == t).unwrap();
        let names: Vec<&str> = info.output_names.iter().map(String::as_str).collect();
        (names, info.outputs.to_vec())
    };
    let ids = |places: &[petritype::PlaceId]| places.to_vec();
    assert_eq!(outputs(tuple), (vec!["a", "z"], ids(&[a.id(), z.id()])));
    assert_eq!(outputs(none), (vec![], vec![]), "`()` is the empty tuple");
    assert_eq!(
        outputs(routed),
        (vec!["small", "large"], ids(&[small.id(), large.id()])),
        "routed by type"
    );
    assert_eq!(
        outputs(named),
        (vec!["a", "z"], ids(&[a.id(), z.id()])),
        "a placement function names its arcs"
    );
    assert_eq!(
        outputs(fallible),
        (vec!["a", "inbox"], ids(&[a.id(), inbox.id()])),
        "a `Result` before a placement function"
    );
    assert_eq!(
        outputs(wrapped),
        (vec!["z", "inbox"], ids(&[z.id(), inbox.id()])),
        "a transition function with a placement function"
    );

    let topology = net.topology();
    assert_eq!(net.arcs().collect::<Vec<_>>(), topology.arcs);
}

/// A transition whose function is out on a firing, and a snapshot taken
/// then, list its output arcs as the net does when idle.
#[test]
fn an_in_flight_transition_and_a_snapshot_still_list_its_arcs() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let arcs = (
        out.named("out").passing_on("inbox"),
        inbox.named("inbox").at_most(1),
    );
    let to_out = arcs.0.arc_ref();
    let pick = b
        .transition(
            "Pick",
            (TakeArc::new(inbox).named("inbox"),),
            arcs,
            (|n: Lent<u32>| n.pass_on()).placement_function("along_out", move |n: PassOn<u32>| {
                Placement::new().along(&to_out, n)
            }),
        )
        .id();
    let mut net = b.build().unwrap();
    let idle: Vec<_> = net.arcs().collect();
    // Nothing lands until a call on the net: the firing stays in flight
    // while it is looked at.
    let firing = net.fire(pick).unwrap().expect("named");
    let in_flight = net.transitions().find(|(id, _)| *id == pick).unwrap().1;
    assert!(in_flight.in_flight);
    assert_eq!(in_flight.output_names, ["out", "inbox"]);
    assert_eq!(net.arcs().collect::<Vec<_>>(), idle);
    let snapshot = net.snapshot().unwrap();
    assert_eq!(snapshot.arcs().collect::<Vec<_>>(), idle);
    assert!(net.wait(&[firing]).unwrap()[0].landed());
}

#[cfg(feature = "serde")]
mod json {
    use super::*;
    use petritype::Event;
    use petritype::serde_json::{self, json};

    #[test]
    fn arc_kinds_are_what_they_do_and_how_many() {
        let kinds = [TAKE, RESET_AT_LEAST_1, READ].map(|kind| serde_json::to_value(kind).unwrap());
        assert_eq!(
            kinds,
            [
                json!({"does": "take"}),
                json!({"does": "take", "list_of": "all", "at_least": 1}),
                json!({"does": "read"})
            ]
        );
    }

    #[test]
    fn arcs_are_tagged_by_direction() {
        let net = mixed_net();
        let arcs: Vec<_> = net.arcs().collect();

        // Inbox is place 0, Weigh transition 0, Heavy place 1.
        assert_eq!(
            serde_json::to_value(&arcs[0]).unwrap(),
            json!({"arc": "input", "name": "inbox", "place": 0, "transition": 0,
                   "does": "take"}),
        );
        assert_eq!(
            serde_json::to_value(&arcs[1]).unwrap(),
            json!({"arc": "output", "name": "heavy", "transition": 0, "place": 1,
                   "count": {"at_least": 0, "at_most": 1}}),
        );
    }

    #[test]
    fn the_firing_events_are_tagged_and_speak_in_bare_ids() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [21]);
        b.transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        );
        let mut net = b.build().unwrap();
        net.record_events(true);

        let taken = net.tokens(inbox.id()).next().unwrap().0;
        net.step_one().unwrap();
        let produced = net.tokens(out.id()).next().unwrap().0;
        let events: Vec<Event> = net.drain_events().collect();
        assert_eq!(events.len(), 2);

        // A launch's time as serde writes a `SystemTime`.
        let Event::Launched { launched_at, .. } = events[0] else {
            panic!("a launch first: {events:?}");
        };
        let since = launched_at
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .expect("after the epoch");
        let launched = serde_json::to_value(&events[0]).unwrap();
        assert_eq!(
            launched,
            json!({
                "event": "launched",
                "firing": 1,
                "transition": 0,
                "launched_at": {
                    "secs_since_epoch": since.as_secs(),
                    "nanos_since_epoch": since.subsec_nanos(),
                },
                "tokens": [{"arc": 0, "place": 0, "id": taken, "does": "take"}],
            }),
        );
        let landed = serde_json::to_value(&events[1]).unwrap();
        assert_eq!(
            landed,
            json!({
                "event": "landed",
                "firing": 1,
                "transition": 0,
                "produced": [{"arc": 0, "place": 1, "id": produced}],
            }),
        );
        // Bare numbers, not wrappers.
        assert_eq!(
            launched["tokens"][0]["id"].as_u64(),
            Some(taken.to_string().parse().unwrap())
        );
        assert!(landed["produced"][0]["id"].is_u64());
        assert!(launched["firing"].is_u64());
    }

    #[test]
    fn a_param_change_carries_only_the_name() {
        let mut net = mixed_net();
        net.record_events(true);
        net.set_param("scale", Scale(2)).unwrap();
        let event = net.drain_events().next().unwrap();
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            json!({"event": "param_changed", "name": "scale"}),
        );
    }

    #[test]
    fn a_topology_serialises_with_ids_names_and_kinds() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.serializable(inbox);
        b.transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        );
        let net = b.build().unwrap();

        assert_eq!(
            serde_json::to_value(net.topology()).unwrap(),
            json!({
                "places": [
                    {"id": 0, "name": "Inbox", "type_name": "u32", "serializable": true},
                    {"id": 1, "name": "Out", "type_name": "u32", "serializable": false},
                ],
                "transitions": [{
                    "id": 0,
                    "name": "Double",
                    "inputs": [[0, {"does": "take"}]],
                    "input_names": ["inbox"],
                    "params": [],
                    "outputs": [1],
                    "output_names": ["out"],
                    "priority": 0.0,
                    "auto_concurrency": 1,
                    "per_thread": 1,
                    "runs": "thread",
                    "waits_for_launch": false,
                    "real_time_limit": 300.0,
                }],
                "arcs": [
                    {"arc": "input", "name": "inbox", "place": 0, "transition": 0,
                     "does": "take"},
                    {"arc": "output", "name": "out", "transition": 0, "place": 1},
                ],
                "tie_break": "first_declared",
                "topology_counter": 0,
            }),
        );
    }

    /// How a net settles a conflict is part of its shape: its tie-break
    /// always, in snake case, and its selector's name where it has one;
    /// and each transition says how many calls of its function count as
    /// one thread against the thread limit. A snapshot says the same.
    #[test]
    fn a_topology_carries_the_tie_break_the_selector_and_per_thread() {
        use petritype::{Offered, Selector, TieBreak};

        let build = |tie_break: TieBreak, selector: bool| {
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            b.transition(
                "Fetch",
                (TakeArc::new(inbox).named("inbox"),),
                (),
                |_: Lent<u32>| (),
            )
            .per_thread(10);
            b.tie_break(tie_break);
            if selector {
                b.selector(Selector::function(
                    "prefer_reject",
                    (),
                    |offered: &[Offered]| offered.first().map(|offered| offered.transition),
                ));
            }
            b.build().unwrap()
        };
        for (tie_break, written) in [
            (TieBreak::FirstDeclared, "first_declared"),
            (TieBreak::LastDeclared, "last_declared"),
            (TieBreak::RoundRobin, "round_robin"),
        ] {
            let net = build(tie_break, false);
            let topology = net.topology();
            assert_eq!(topology.tie_break, tie_break);
            assert_eq!(topology.selector, None);
            assert_eq!(topology.transitions[0].per_thread, 10);
            let value = serde_json::to_value(&topology).unwrap();
            assert_eq!(value["tie_break"], json!(written));
            assert!(value.get("selector").is_none(), "{written}: no selector");
            assert_eq!(value["transitions"][0]["per_thread"], json!(10));
            assert_eq!(net.snapshot().unwrap().topology(), topology);
        }
        let net = build(TieBreak::RoundRobin, true);
        assert_eq!(net.selector_name(), Some("prefer_reject"));
        let snapshot = net.snapshot().unwrap();
        assert_eq!(snapshot.selector_name(), Some("prefer_reject"));
        assert_eq!(snapshot.tie_break(), TieBreak::RoundRobin);
        let value = serde_json::to_value(net.topology()).unwrap();
        assert_eq!(value["selector"], json!("prefer_reject"));
        assert_eq!(value["tie_break"], json!("round_robin"), "always written");
        assert_eq!(snapshot.topology(), net.topology());
    }

    /// A transition that declares it reads external state carries the
    /// declaration: nothing for one that declares none, `{}` for the
    /// declaration alone, and `recheck_every` in seconds and `what` each
    /// when stated. A snapshot says the same.
    #[test]
    fn a_topology_carries_what_a_transition_reads_beyond_the_net() {
        use petritype::ExternalState;
        use std::time::Duration;

        let declared = [
            None,
            Some(ExternalState::new()),
            Some(
                ExternalState::new()
                    .what("the clock")
                    .recheck_every(Duration::from_millis(1500)),
            ),
            Some(ExternalState::new().recheck_every(Duration::from_millis(250))),
        ];
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        for (name, external) in ["Plain", "Marked", "Clock", "Poll"].iter().zip(&declared) {
            let mut transition = b.transition(
                *name,
                (ReadArc::new(inbox).named("inbox"),),
                (),
                |_: &u32| (),
            );
            if let Some(external) = external {
                transition.reads_external_state(external.clone());
            }
        }
        let net = b.build().unwrap();
        let topology = net.topology();
        let carried: Vec<_> = topology
            .transitions
            .iter()
            .map(|t| t.reads_external_state.clone())
            .collect();
        assert_eq!(carried, declared);
        let value = serde_json::to_value(&topology).unwrap();
        let written: Vec<_> = value["transitions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.get("reads_external_state").cloned())
            .collect();
        assert_eq!(
            written,
            [
                None,
                Some(json!({})),
                Some(json!({"recheck_every": 1.5, "what": "the clock"})),
                Some(json!({"recheck_every": 0.25})),
            ]
        );
        assert_eq!(net.snapshot().unwrap().topology(), topology);
    }

    /// A tuple and a placement function give their results per output arc,
    /// so the topology writes their output arcs alike: an output arc is its
    /// name, its ends and what it declares. Each transition passes a token
    /// on along `right`, so each declares something beside the default. Of
    /// how a transition gives its results it says one thing: the name of
    /// its placement function, where it has one, in a designer's guard's
    /// shape.
    #[test]
    fn a_topology_says_of_how_a_function_gives_its_results_only_its_placement_function() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let left = b.place::<u32>("Left");
        let right = b.place::<u32>("Right");
        b.transition(
            "Split",
            (TakeArc::new(inbox).named("inbox"),),
            (left.named("left"), right.named("right").passing_on("inbox")),
            |n: Lent<u32>| (*n, n.pass_on()),
        );
        let arcs = (
            inbox.named("inbox").at_most(1),
            right.named("right").passing_on("left"),
        );
        let to_right = arcs.1.arc_ref();
        b.transition(
            "Route",
            (TakeArc::new(left).named("left"),),
            arcs,
            (|n: Lent<u32>| n.pass_on()).placement_function("route", move |n: PassOn<u32>| {
                Placement::new().along(&to_right, n)
            }),
        );
        let net: Net = b.build().unwrap();
        let topology = serde_json::to_value(net.topology()).unwrap();
        let keys = |transition: &serde_json::Value| {
            let mut keys: Vec<String> = transition.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        let mut placed = keys(&topology["transitions"][1]);
        placed.retain(|key| key != "placement_function");
        assert_eq!(keys(&topology["transitions"][0]), placed);
        assert_eq!(
            topology["transitions"][1]["placement_function"],
            json!({"function": "route"})
        );
        let outputs: Vec<&serde_json::Value> = topology["arcs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|arc| arc["arc"] == "output")
            .collect();
        assert_eq!(
            outputs,
            [
                &json!({"arc": "output", "name": "left", "transition": 0, "place": 1}),
                &json!({"arc": "output", "name": "right", "transition": 0, "place": 2,
                        "count": {"as_many_as": "inbox"}, "passes_on": "inbox"}),
                &json!({"arc": "output", "name": "inbox", "transition": 1, "place": 0,
                        "count": {"at_least": 0, "at_most": 1}}),
                &json!({"arc": "output", "name": "right", "transition": 1, "place": 2,
                        "count": {"as_many_as": "left"}, "passes_on": "left"}),
            ]
        );
    }
}
