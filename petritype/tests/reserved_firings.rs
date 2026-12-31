//! A firing reserved, then launched on request: a transition that waits for
//! its launch has its firing reserved when it is chosen, its tokens held and
//! its transition function not started, until a `launch`, a launch control
//! or a cancelling, of every firing or of that one. While its transition is
//! switched off, it is not launched.

use crate::support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::control::{Action, Control, ControlKind, Node, Pressed, Value};
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    AskFiring, BuildError, Counts, Event, FailureKind, Firing, FiringId, FiringInfo, Launch, Lent,
    Net, NetBuilder, NetError, NotEnabledReason, Outcome, Param, PlaceRef, PressError, ReadArc,
    Reservation, TakeArc, TransitionId, Waited, Waiting,
};
#[cfg(feature = "serde")]
use petritype::{CommandError, Marking, Params, Templates};
use support::gate::Gate;
use support::{UNTIMED, timeless};

/// What the functions of [`approval`] saw: each launch value, in the order
/// the functions started.
type Seen = Arc<Mutex<Vec<Value>>>;

/// A net whose `Approve` waits for its launch, with `concurrency` of its
/// firings at once: it takes a number from `Inbox` and puts it in `Out`, plus
/// a number its launch hands it. `Inbox` holds `seed`.
fn approval(seed: &[u32], concurrency: u32) -> (Net, Places, TransitionId, Seen) {
    let seen: Seen = Arc::default();
    let saw = Arc::clone(&seen);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, seed.iter().copied());
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"), AskFiring),
            (out.named("out"),),
            move |n: Lent<u32>, firing: FiringInfo| {
                let value = firing.launch_value().clone();
                saw.lock().unwrap().push(value.clone());
                let plus = match value {
                    Value::Number(number) => number as u32,
                    _ => 0,
                };
                (*n + plus,)
            },
        )
        .auto_concurrency(concurrency)
        .waits_for_launch()
        .id();
    let net = b.build().expect("the approval net builds");
    (net, Places { inbox, out }, approve, seen)
}

struct Places {
    inbox: PlaceRef<u32>,
    out: PlaceRef<u32>,
}

fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(id, _)| *net.token::<u32>(place.id(), id).expect("a number"))
        .collect()
}

fn no_thread(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    Err(std::io::Error::other("no threads here"))
}

fn counts(reserved: u64, launched: u64, landed: u64, failed: u64) -> Counts {
    Counts {
        reserved,
        launched,
        landed,
        failed,
    }
}

/// A transition declares that it waits for its launch; one that does not
/// says so too, and the net's topology carries it.
#[test]
fn a_transition_declares_that_it_waits_for_its_launch() {
    let (net, _, approve, _) = approval(&[], 1);
    let info = net
        .transitions()
        .find(|(id, _)| *id == approve)
        .expect("declared")
        .1;
    assert!(info.waits_for_launch);
    assert!(net.topology().transitions[0].waits_for_launch);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.transition(
        "Copy",
        (TakeArc::new(inbox).named("inbox"),),
        (),
        |_: Lent<u32>| (),
    );
    let plain = b.build().unwrap();
    assert!(!plain.transitions().all(|(_, info)| info.waits_for_launch));
    assert!(!plain.topology().transitions[0].waits_for_launch);
}

/// The topology writes the declaration for every transition, and a
/// duplicate, rebuilt from the net's template, carries it.
#[cfg(feature = "serde")]
#[test]
fn a_written_topology_and_a_duplicate_carry_the_declaration() {
    let net_of = |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.serializable(inbox);
        b.serializable(out);
        b.transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch();
        b.transition(
            "Copy",
            (TakeArc::new(out).named("out"),),
            (inbox.named("inbox").passing_on("out"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        b.build()
    };
    let mut templates = Templates::new();
    templates.register("Approval", net_of);
    let net = templates.build("Approval", &Params::new()).expect("builds");
    let declared = |net: &Net| -> Vec<(String, bool)> {
        net.transitions()
            .map(|(_, info)| (info.name.to_owned(), info.waits_for_launch))
            .collect()
    };
    let expected = vec![("Approve".to_owned(), true), ("Copy".to_owned(), false)];
    assert_eq!(declared(&net), expected);
    let topology = petritype::serde_json::to_value(net.topology()).expect("writes");
    let written: Vec<bool> = topology["transitions"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|transition| {
            transition["waits_for_launch"]
                .as_bool()
                .expect("always written")
        })
        .collect();
    assert_eq!(written, [true, false]);
    assert_eq!(declared(&net.duplicate().expect("duplicates")), expected);
}

/// A transition that does not wait for its launch is reserved and launched
/// in one moment: one `Launched`, with its tokens, and the first two counts
/// move together.
#[test]
fn a_transition_that_does_not_wait_is_reserved_and_launched_in_one_moment() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let firing = net.fire_with(copy, Launch::WAIT).unwrap().expect("named");
    assert!(!firing.is_reserved() && firing.reserved_at().is_none());
    assert!(firing.launched_at().is_some());
    let events = timeless(net.drain_events());
    assert!(
        matches!(&events[..], [
            Event::Launched { tokens: Some(tokens), launch_value: Value::None, .. },
            Event::Landed { .. },
        ] if tokens.len() == 1),
        "{events:?}"
    );
    assert_eq!(net.counts(), counts(1, 1, 1, 0));
}

/// A named fire of a transition that waits for its launch reserves it: the
/// firing has the next id, its tokens are taken, its `Reserved` is logged
/// with them and it is counted as reserved, but its transition function
/// does not start and it is not in flight. The firing handed back says it
/// is reserved.
#[test]
fn a_fire_reserves_takes_the_tokens_and_starts_nothing() {
    let (mut net, places, approve, seen) = approval(&[5], 1);
    net.record_events(true);
    let first = net.next_firing_id();
    let reserved = net.fire(approve).unwrap().expect("named");
    assert_eq!(reserved.id(), first);
    assert!(reserved.is_reserved());
    assert!(reserved.reserved_at().is_some() && reserved.launched_at().is_none());
    assert!(reserved.outcome().is_none());
    assert_eq!(net.count(places.inbox.id()), 0, "its token is taken");
    assert!(
        seen.lock().unwrap().is_empty(),
        "its function has not started"
    );
    assert!(net.in_flight().is_empty() && net.firings_in_flight().is_empty());
    assert!(!net.is_in_flight(approve));
    assert_eq!(net.counts(), counts(1, 0, 0, 0));
    let listed = net.firings_reserved();
    assert_eq!(listed.len(), 1);
    assert_eq!((listed[0].firing, listed[0].transition), (first, approve));
    assert_eq!(Some(listed[0].reserved_at), reserved.reserved_at());
    let taken = listed[0].tokens[0];
    assert_eq!(
        net.taken_token(taken.place, taken.id)
            .and_then(|token| token.value::<u32>().copied()),
        Some(5)
    );
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&events[..], [Event::Reserved { firing, transition, tokens, .. }]
            if *firing == first && *transition == approve && tokens == &listed[0].tokens),
        "{events:?}"
    );
    assert_eq!(
        net.transitions()
            .find(|(id, _)| *id == approve)
            .map(|(_, info)| (info.reserved, info.in_flight)),
        Some((true, false))
    );
}

/// A step reserves every firing it chooses, and a run, finite, reserves
/// what it can and returns with nothing in flight, saying it waits for a
/// launch, in both modes.
#[test]
fn a_step_and_a_run_reserve_and_a_finite_run_says_it_waits_for_a_launch() {
    let (mut net, _, approve, _) = approval(&[1, 2], 2);
    let reserved = net.step().unwrap();
    assert_eq!(reserved.len(), 2, "both reserved in one step");
    assert!(
        reserved
            .iter()
            .all(|firing| firing.is_reserved() && firing.transition() == approve)
    );
    assert!(matches!(
        net.waiting(),
        Some(Waiting::Launch(launch)) if launch.transition == approve
            && launch.firing == reserved[0].id() && launch.path.is_empty()
    ));
    assert!(
        !net.is_quiescent_deep(),
        "a reserved firing is under way, though nothing is enabled"
    );

    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (mut net, places, _, seen) = approval(&[1, 2], 2);
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert!(!summary.quiesced, "{mode:?}");
        assert!(
            matches!(&summary.waiting, Some(Waiting::Launch(launch))
                if launch.words == "firing 1 of transition \"Approve\" waits for a launch"),
            "{mode:?}: {summary:?}"
        );
        assert_eq!(summary.counts, counts(2, 0, 0, 0), "{mode:?}");
        assert_eq!(net.firings_reserved().len(), 2, "{mode:?}");
        assert_eq!(net.count(places.inbox.id()), 0, "{mode:?}");
        assert!(seen.lock().unwrap().is_empty(), "{mode:?}");
    }
}

/// A run's firing limit and its fuse count launches, as its `launched`
/// count does: a reservation counts toward neither, and neither stops one,
/// while a launch past either is stopped.
#[test]
fn the_limit_and_the_fuse_of_a_run_count_launches_alone() {
    let limit = |n| Limits {
        stop_after_n_firings: Some(n),
        ..Limits::default()
    };
    let fuse = |n| Limits {
        error_after_n_firings: Some(n),
        ..Limits::default()
    };
    // Approve waits for its launch, with two firings at once; Copy does not.
    let mixed = |approvals: &[u32], copies: &[u32]| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        let other = b.place::<u32>("Other");
        b.seed(inbox, approvals.iter().copied());
        b.seed(other, copies.iter().copied());
        b.transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .auto_concurrency(2)
        .waits_for_launch();
        b.transition(
            "Copy",
            (TakeArc::new(other).named("other"),),
            (out.named("out").passing_on("other"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline();
        (b.build().expect("the net builds"), other)
    };
    for mode in [Mode::Sequential, Mode::Concurrent] {
        // Reservations alone: the limit and the fuse let every one be made.
        let (mut net, _) = mixed(&[1, 2], &[]);
        let summary = drivers::run(&mut net, mode, limit(1)).unwrap();
        assert_eq!(summary.counts, counts(2, 0, 0, 0), "{mode:?}");
        assert!(
            matches!(&summary.waiting, Some(Waiting::Launch(_))),
            "{mode:?}: {summary:?}"
        );
        let (mut net, _) = mixed(&[1, 2], &[]);
        let summary = drivers::run(&mut net, mode, fuse(0)).unwrap();
        assert_eq!(summary.counts, counts(2, 0, 0, 0), "{mode:?}");
        assert_eq!(net.firings_reserved().len(), 2, "{mode:?}");

        // A launch counts, and the limit stops the next.
        let (mut net, other) = mixed(&[1], &[10, 20]);
        let summary = drivers::run(&mut net, mode, limit(1)).unwrap();
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(
            (summary.counts.launched, summary.counts.landed),
            (1, 1),
            "{mode:?}"
        );
        assert_eq!(net.count(other.id()), 1, "{mode:?}: one copy launched");

        // The fuse blows before a launch past it, never before a reservation.
        let (mut net, other) = mixed(&[1], &[10, 20]);
        let blown = drivers::run(&mut net, mode, fuse(1)).unwrap_err();
        assert!(
            matches!(&blown, drivers::DriverError::TooManyFirings { limit: 1, name, .. } if name == "Copy"),
            "{mode:?}: {blown}"
        );
        assert_eq!(net.count(other.id()), 1, "{mode:?}: one copy launched");
    }
}

/// The fuse passes over a transition that would only reserve in every net
/// inside, as in the net itself: with `Approve` two nets down, a spent fuse
/// lets both its reservations be made, before any launch and after one.
#[test]
fn the_fuse_passes_over_a_reservation_at_every_depth() {
    let fuse = |n| Limits {
        error_after_n_firings: Some(n),
        ..Limits::default()
    };
    // `Copy` in the outer net copies each of `copies`; the approval net is
    // carried by a net its `Middle` carries.
    let deep = |copies: &[u32]| {
        let (approvals, ..) = approval(&[1, 2], 2);
        let mut b = NetBuilder::new();
        let inner = b.place_nested::<Net>("Inner");
        b.seed(inner, [approvals]);
        let middle = b.build().expect("the middle net builds");
        let mut b = NetBuilder::new();
        let carried = b.place_nested::<Net>("Middle");
        b.seed(carried, [middle]);
        let other = b.place::<u32>("Other");
        let out = b.place::<u32>("Out");
        b.seed(other, copies.iter().copied());
        b.transition(
            "Copy",
            (TakeArc::new(other).named("other"),),
            (out.named("out").passing_on("other"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline();
        b.build().expect("the outer net builds")
    };
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for (copies, spent, made) in [
            (&[][..], 0, counts(2, 0, 0, 0)),
            (&[10], 1, counts(3, 1, 1, 0)),
        ] {
            let mut net = deep(copies);
            let summary = drivers::run(&mut net, mode, fuse(spent))
                .unwrap_or_else(|error| panic!("{mode:?}, fuse {spent}: {error}"));
            assert_eq!(summary.counts, made, "{mode:?}, fuse {spent}");
            assert_eq!(
                net.in_flight_summary().reserved,
                2,
                "{mode:?}, fuse {spent}: both reserved two nets down"
            );
        }
    }
}

/// An unnamed fire whose turn falls to a net inside reserves the firing
/// there and hands it back as it stands, with the way down to its net,
/// without running it; the summary counts it, apart from those in flight.
#[test]
fn an_unnamed_fire_reserves_a_firing_inside_and_hands_it_back() {
    let (inner, _, approve, seen) = approval(&[1], 1);
    let inner_id = inner.id();
    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Net>("Depot");
    b.seed(depot, [inner]);
    let mut net = b.build().unwrap();
    let firing = net.fire(None).unwrap().expect("the net inside had a turn");
    assert!(firing.is_reserved());
    assert_eq!((firing.transition(), firing.net()), (approve, inner_id));
    assert_eq!(firing.path().len(), 1);
    assert_eq!(firing.nested_ids(), [inner_id]);
    assert!(seen.lock().unwrap().is_empty());
    let summary = net.in_flight_summary();
    assert_eq!((summary.in_flight, summary.reserved), (0, 1));
    assert!(
        summary.longest.is_none(),
        "the longest is among the launched"
    );
    assert!(matches!(
        net.waiting(),
        Some(Waiting::Launch(launch)) if launch.transition == approve
            && launch.firing == firing.id() && launch.path == firing.path()
    ));
    assert!(
        matches!(&net.wait(std::slice::from_ref(&firing)).unwrap()[..],
            [Waited::Reserved(handed)] if *handed == firing && handed.is_reserved()),
        "nothing waits on a reservation, which is handed back as it is"
    );
}

/// The program launches a reservation in a net inside as it fires by name
/// there: through `nested_scope` into a net a token carries, and through
/// `subnet_scope` into a subnet, launching the reservation a deep step
/// made, on an encapsulated net as on any. The launch and the landing come
/// out lifted into the net around, as anything done through a scope does.
#[test]
fn the_program_launches_a_reservation_in_a_net_inside_through_a_scope() {
    let launched_inside = |event: &Event, value: &Value| match event {
        Event::Nested { event, .. } | Event::Subnet { event, .. } => matches!(
            &**event,
            Event::Launched { tokens: None, launch_value, .. } if launch_value == value
        ),
        _ => false,
    };

    // A net a token carries.
    let (inner, places, approve, seen) = approval(&[1], 1);
    assert!(inner.is_encapsulated());
    let inner_id = inner.id();
    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Net>("Depot");
    b.seed(depot, [inner]);
    let mut net = b.build().unwrap();
    net.record_events(true);
    let reserved = net
        .fire(None)
        .unwrap()
        .expect("a deep step reserves inside");
    assert!(reserved.is_reserved() && reserved.net() == inner_id);
    net.drain_events().for_each(drop);
    let (token, _) = net.tokens(depot.id()).next().unwrap();
    let launched = net
        .nested_scope(depot.id(), token, |nets| {
            nets[0]
                .1
                .launch_with(approve, Value::Number(3.0), Launch::WAIT)
        })
        .unwrap()
        .expect("the oldest reservation launches");
    assert_eq!(launched, reserved);
    assert!(launched.outcome().is_some_and(Outcome::landed));
    assert_eq!(*seen.lock().unwrap(), [Value::Number(3.0)]);
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        events
            .iter()
            .any(|event| launched_inside(event, &Value::Number(3.0))),
        "{events:?}"
    );
    let inside = net.nested(depot.id(), token).unwrap()[0].1;
    assert_eq!(values(inside, places.out), [4]);

    // A subnet, its reservation launched by its id.
    let (level, places, _, seen) = approval(&[1], 1);
    let mut b = NetBuilder::new();
    let level_3 = b.subnet_place("Level 3", level);
    let mut world = b.build().unwrap();
    world.record_events(true);
    let reserved = world
        .fire(None)
        .unwrap()
        .expect("a deep step reserves in the subnet");
    assert!(reserved.is_reserved() && reserved.path().len() == 1);
    world.drain_events().for_each(drop);
    let launched = world
        .subnet_scope(level_3.id(), |level| {
            level.launch_with(reserved.id(), Value::Bool(true), Launch::WAIT)
        })
        .unwrap()
        .expect("the firing named launches");
    assert_eq!(launched.id(), reserved.id());
    assert!(launched.outcome().is_some_and(Outcome::landed));
    assert_eq!(*seen.lock().unwrap(), [Value::Bool(true)]);
    let events: Vec<Event> = world.drain_events().collect();
    assert!(
        events
            .iter()
            .any(|event| launched_inside(event, &Value::Bool(true))),
        "{events:?}"
    );
    assert_eq!(values(world.subnet(level_3.id()).unwrap(), places.out), [1]);
}

/// A reservation takes no thread, so a net that can start none still
/// reserves; its launch, which takes one, is refused, and the reservation
/// stands.
#[test]
fn a_reservation_takes_no_thread_and_a_launch_without_one_leaves_it_standing() {
    let (mut net, places, approve, seen) = approval(&[1], 1);
    net.set_thread_starter(no_thread);
    let reserved = net
        .fire(approve)
        .unwrap()
        .expect("reserved without a thread");
    assert!(reserved.is_reserved());
    assert!(matches!(
        net.launch(approve, Value::None),
        Err(NetError::ThreadUnavailable(_))
    ));
    assert!(reserved.is_reserved(), "it stands");
    assert_eq!(net.firings_reserved().len(), 1);
    assert_eq!(net.counts(), counts(1, 0, 0, 0));
    assert_eq!(net.count(places.inbox.id()), 0);
    assert!(seen.lock().unwrap().is_empty());
}

/// The function is handed the net's parameters as they are at its launch,
/// not as they were at its reservation.
#[test]
fn a_reserved_firing_reads_the_parameters_at_its_launch() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [3]);
    b.param("scale", 2_u32);
    let scale = b
        .transition(
            "Scale",
            (
                TakeArc::new(inbox).named("inbox"),
                Param::<u32>::named("scale"),
            ),
            (out.named("out"),),
            |n: Lent<u32>, scale: u32| (*n * scale,),
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.fire(scale).unwrap();
    net.set_param("scale", 5_u32).unwrap();
    net.launch_with(scale, Value::None, Launch::WAIT).unwrap();
    assert_eq!(values(&net, out), [15], "the scale at the launch");
}

/// At its launch the transition function is handed the value, its
/// `Launched` tells the value and no tokens, which its `Reserved` told, and
/// it is counted as launched; every other firing's value is none.
#[test]
fn the_launch_hands_the_transition_function_its_value_and_tells_no_tokens_again() {
    let (mut net, places, approve, seen) = approval(&[1, 2], 2);
    net.record_events(true);
    let first = net.fire(approve).unwrap().expect("named");
    let launched = net
        .launch_with(approve, Value::Number(40.0), Launch::WAIT)
        .unwrap();
    assert_eq!(launched, first, "the firing its reservation handed back");
    assert!(!launched.is_reserved());
    assert!(
        launched
            .launched_at()
            .is_some_and(|at| Some(at) >= launched.reserved_at())
    );
    assert!(launched.outcome().is_some_and(Outcome::landed));
    assert_eq!(values(&net, places.out), [41]);
    let events = timeless(net.drain_events());
    let id = first.id();
    assert_eq!(events.len(), 3, "{events:?}");
    assert!(
        matches!(&events[0], Event::Reserved { firing, tokens, .. } if *firing == id && tokens.len() == 1)
    );
    assert_eq!(
        events[1],
        Event::Launched {
            firing: id,
            transition: approve,
            launched_at: UNTIMED,
            tokens: None,
            launch_value: Value::Number(40.0),
            due_at: None,
            deadline_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: vec![],
        }
    );
    assert!(matches!(&events[2], Event::Landed { firing, .. } if *firing == id));
    assert_eq!(*seen.lock().unwrap(), [Value::Number(40.0)]);

    // A firing of a transition that does not wait has no value.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1]);
    let asked: Seen = Arc::default();
    let asks = Arc::clone(&asked);
    b.transition(
        "Look",
        (ReadArc::new(inbox).named("inbox"), AskFiring),
        (),
        move |_: &u32, firing: FiringInfo| {
            asks.lock().unwrap().push(firing.launch_value().clone());
        },
    );
    let mut plain = b.build().unwrap();
    plain.fire_with(None, Launch::WAIT).unwrap();
    assert_eq!(*asked.lock().unwrap(), [Value::None]);
}

/// A launch names a transition, for its oldest reservation, or a firing by
/// its id; what it hands back is the firing its reservation handed back.
#[test]
fn a_launch_names_the_oldest_reservation_or_a_firing() {
    let (mut net, places, approve, seen) = approval(&[1, 2, 3], 3);
    let reserved = net.step().unwrap();
    assert_eq!(reserved.len(), 3);
    let middle = net
        .launch_with(
            Reservation::Firing(reserved[1].id()),
            Value::Number(10.0),
            Launch::WAIT,
        )
        .unwrap();
    assert_eq!(middle, reserved[1]);
    let oldest = net
        .launch_with(approve, Value::Number(20.0), Launch::WAIT)
        .unwrap();
    assert_eq!(oldest, reserved[0], "the oldest still reserved");
    let last = net
        .launch_with(reserved[2].id(), Value::Number(30.0), Launch::WAIT)
        .unwrap();
    assert_eq!(last, reserved[2]);
    assert_eq!(values(&net, places.out), [12, 21, 33]);
    assert_eq!(seen.lock().unwrap().len(), 3);
    assert!(net.firings_reserved().is_empty());
}

/// A launch of nothing reserved is refused, naming the net and what it
/// named; so is an unknown transition, as `fire` refuses it, and a number
/// that is not finite, before anything else. Nothing changes, and a
/// reservation stands.
#[test]
fn a_launch_of_nothing_reserved_is_refused_and_changes_nothing() {
    let (mut net, _, approve, _) = approval(&[1], 1);
    let id = net.id();
    let refused = net.launch(approve, Value::None).unwrap_err();
    assert!(
        matches!(&refused, NetError::NotReserved(not) if not.waits_for_launch && not.firing.is_none())
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "transition \"Approve\" of the net {id:?} has no firing reserved; a launch launches \
             a firing that waits for it"
        )
    );

    let reserved = net.fire(approve).unwrap().expect("named");
    net.record_events(true);
    let after = net.next_firing_id();
    let refused = net.launch(after, Value::None).unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!(
            "firing {after} of the net {id:?} is not reserved; a launch launches a firing that \
             waits for it"
        )
    );
    assert!(matches!(
        net.launch(TransitionId::new(9), Value::None),
        Err(NetError::UnknownTransition { .. })
    ));
    for number in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(matches!(
            net.launch(approve, Value::Number(number)),
            Err(NetError::LaunchValueNotFinite { .. })
        ));
    }
    assert_eq!(
        net.launch(approve, Value::Number(f64::NAN))
            .unwrap_err()
            .to_string(),
        "a launch value is a finite number, not NaN"
    );
    assert!(reserved.is_reserved(), "it stands");
    assert_eq!(net.drain_events().count(), 0, "nothing changed");

    // A transition that does not wait has nothing reserved, ever.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let mut plain = b.build().unwrap();
    let refused = plain.launch(copy, Value::None).unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!(
            "transition \"Copy\" of the net {:?} does not wait for its launch; its firings \
             launch as they are chosen",
            plain.id()
        )
    );
}

/// While a function the engine abandoned still runs, a launch is refused as
/// a launch is, and the reservation stands.
#[test]
fn a_launch_is_refused_while_an_abandoned_function_runs() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let slow_in = b.place::<u32>("Slow in");
    b.seed(slow_in, [1]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("n"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .id();
    let mut before = b.build().unwrap();
    before.fire(slow).unwrap();
    gate.arrivals(1);

    let (mut net, _, approve, seen) = approval(&[1], 1);
    let reserved = net.fire(approve).unwrap().expect("named");
    net.continue_abandoned(&before);
    let refused = net.launch(approve, Value::None);
    assert!(
        matches!(refused, Err(NetError::FunctionStillRunning(_))),
        "{refused:?}"
    );
    assert!(reserved.is_reserved(), "it stands");
    assert!(seen.lock().unwrap().is_empty());
    gate.open();
    before.cancel_in_flight();
}

/// A run that goes on, with only a reservation left, does nothing until it
/// is launched: here by its round's own code, after which the run lands it
/// as any firing.
#[test]
fn a_run_that_goes_on_lands_a_reservation_once_it_is_launched() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (mut net, places, approve, _) = approval(&[1], 1);
        let signal = drivers::RunSignal::new();
        let summary = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
            if net.firings_reserved().len() == 1 {
                net.launch(approve, Value::Number(1.0)).unwrap();
            } else if net.count(places.out.id()) == 1 {
                signal.stop();
            }
        })
        .unwrap();
        assert_eq!(values(&net, places.out), [2], "{mode:?}");
        assert_eq!(
            summary.counts,
            counts(1, 1, 1, 0),
            "{mode:?}: reserved by the run, launched by each_round, landed by the run"
        );
    }
}

/// A run's summary counts everything that happens while it goes on,
/// whoever made it: here all of it is its `each_round`'s. In the net, the
/// launch of a reservation made before the run, waited for, and a firing
/// reserved and then cancelled, which fails it; in a net a token carries, a
/// fire that reserves and a launch waited for. Nothing is left for the run
/// to land, and the failure does not stop it.
#[test]
fn a_run_counts_all_its_each_round_reserves_launches_lands_and_fails() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (inner, inner_places, approve, _) = approval(&[1], 1);
        let mut b = NetBuilder::new();
        let depot = b.place_nested::<Net>("Depot");
        let orders = b.place::<u32>("Orders");
        let done = b.place::<u32>("Done");
        let doubts = b.place::<u32>("Doubts");
        b.seed(depot, [inner]);
        b.seed(orders, [7]);
        b.seed(doubts, [3]);
        let pack = b
            .transition(
                "Pack",
                (TakeArc::new(orders).named("order"),),
                (done.named("done").passing_on("order"),),
                |order: Lent<u32>| (order.pass_on(),),
            )
            .waits_for_launch()
            .id();
        let doubt = b
            .transition(
                "Doubt",
                (TakeArc::new(doubts).named("doubt"),),
                (),
                |_: Lent<u32>| (),
            )
            .waits_for_launch()
            .id();
        let mut net = b.build().unwrap();
        assert!(net.fire(pack).unwrap().expect("named").is_reserved());
        let (token, _) = net.tokens(depot.id()).next().unwrap();
        let signal = drivers::RunSignal::new();
        let summary = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
            if net.count(done.id()) == 0 {
                let packed = net.launch_with(pack, Value::None, Launch::WAIT).unwrap();
                assert!(packed.outcome().is_some_and(Outcome::landed));
                let doubted = net.fire(doubt).unwrap().expect("named");
                assert!(doubted.is_reserved());
                assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&doubted));
                let approved = net
                    .nested_scope(depot.id(), token, |nets| {
                        let inside = &mut nets[0].1;
                        assert!(inside.fire(approve)?.expect("named").is_reserved());
                        inside.launch_with(approve, Value::None, Launch::WAIT)
                    })
                    .unwrap()
                    .unwrap();
                assert!(approved.outcome().is_some_and(Outcome::landed));
            }
            signal.stop();
        })
        .unwrap();
        assert_eq!(net.count(done.id()), 1, "{mode:?}");
        assert_eq!(
            net.count(doubts.id()),
            1,
            "{mode:?}: the cancel put it back"
        );
        let inside = net.nested(depot.id(), token).unwrap()[0].1;
        assert_eq!(values(inside, inner_places.out), [1], "{mode:?}");
        assert_eq!(
            summary.counts,
            counts(2, 2, 2, 1),
            "{mode:?}: Doubt and Approve reserved, Pack and Approve launched \
             and landed, Doubt failed; Pack's reservation came before the run"
        );
    }
}

/// A reserved firing counts against its transition's auto-concurrency, so
/// by default one is reserved at a time.
#[test]
fn a_reservation_counts_against_auto_concurrency() {
    let (mut net, _, approve, _) = approval(&[1, 2], 1);
    net.fire(approve).unwrap();
    assert!(!net.transition_status(approve).unwrap().enabled);
    assert!(matches!(
        net.fire(approve),
        Err(NetError::NotEnabled { .. })
    ));
    assert_eq!(net.fire(None).unwrap(), None);
    assert_eq!(net.firings_reserved().len(), 1);
}

/// A reservation holds no lower priority back, and nothing names it as
/// what outranks; from its launch to its end it holds lower transitions
/// back.
#[test]
fn a_reservation_holds_lower_priorities_back_only_from_its_launch() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let high_in = b.place::<u32>("High in");
    let low_in = b.place::<u32>("Low in");
    b.seed(high_in, [1]);
    b.seed(low_in, [1, 2]);
    let high = b
        .transition(
            "High",
            (TakeArc::new(high_in).named("n"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .priority(1.0)
        .waits_for_launch()
        .id();
    let low = b
        .transition(
            "Low",
            (TakeArc::new(low_in).named("n"),),
            (),
            |_: Lent<u32>| (),
        )
        .auto_concurrency(2)
        .id();
    let mut net = b.build().unwrap();
    let reserved = net.fire(high).unwrap().expect("named");
    assert_eq!(
        net.transition_status(low).unwrap().outranked_by,
        None,
        "a reservation outranks nothing"
    );
    net.fire_with(low, Launch::WAIT).unwrap();
    net.launch(high, Value::None).unwrap();
    gate.arrivals(1);
    let refused = net.fire(low).unwrap_err();
    assert!(
        matches!(&refused, NetError::Outranked(outranked) if outranked.outranked_by.transition == high),
        "{refused:?}"
    );
    assert_eq!(
        net.transition_status(low)
            .unwrap()
            .outranked_by
            .and_then(|by| by.firing),
        Some(reserved.id()),
        "launched, it outranks"
    );
    gate.open();
    net.wait(&[reserved]).unwrap();
}

/// No wait waits on a reservation: a wait handed one hands it back as it
/// is, still reserved, in its place, so that what it hands back lines up
/// one for one with what it was handed; a fire that waits returns it
/// reserved.
#[test]
fn no_wait_waits_on_a_reservation() {
    let (mut net, _, approve, _) = approval(&[1, 2, 3], 2);
    let first = net.fire(approve).unwrap().expect("named");
    let launched = net.launch(first.id(), Value::None).unwrap();
    let reserved = net.fire(approve).unwrap().expect("named");
    let waited = net
        .wait(&[reserved.clone(), launched, reserved.clone()])
        .unwrap();
    assert!(
        matches!(&waited[..], [Waited::Reserved(one), Waited::Ended(ended), Waited::Reserved(again)]
            if *one == reserved && *again == reserved && one.is_reserved() && ended.landed()),
        "{waited:?}"
    );
    assert_eq!(waited[0].reserved(), Some(&reserved));
    assert!(waited[0].outcome().is_none() && !waited[0].landed());
    assert!(waited[0].failure().is_none() && waited[1].reserved().is_none());
    assert!(reserved.is_reserved(), "it stands");
    let waited = net
        .fire_with(approve, Launch::WAIT)
        .unwrap()
        .expect("named");
    assert!(waited.is_reserved());
    let stepped = {
        let (mut net, _, _, _) = approval(&[1], 1);
        net.step_with(Launch::WAIT).unwrap()
    };
    assert!(stepped.len() == 1 && stepped[0].is_reserved());
}

/// A reservation has no real-time limit: however short its transition's,
/// it is never timed out while it waits for its launch.
#[test]
fn a_reservation_is_never_timed_out() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1]);
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| (),
        )
        .real_time_limit(Duration::from_nanos(1))
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    let reserved = net.fire(approve).unwrap().expect("named");
    assert_eq!(net.catch_up().unwrap(), []);
    assert_eq!(net.cancel_in_flight().len(), 1);
    assert!(
        matches!(reserved.outcome(), Some(Outcome::Failed(failed)) if failed.kind == FailureKind::Cancelled),
        "cancelled, never timed out"
    );
}

/// A reserved firing holds what it reads and the nets it takes, as a
/// launched one does: the readings name it, and say it is reserved until
/// its launch.
#[test]
fn a_reserved_firing_holds_its_tokens_and_their_nets() {
    let (inner, _, _, _) = approval(&[], 1);
    let inner_id = inner.id();
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let rates = b.place::<u32>("Rates");
    let depot = b.place_nested::<Net>("Depot");
    b.seed(rates, [7]);
    b.seed(depot, [inner]);
    let hold = b
        .transition(
            "Hold",
            (
                ReadArc::new(rates).named("rate"),
                TakeArc::new(depot).named("net"),
            ),
            (),
            move |_: &u32, _: Lent<Net>| held.pass(),
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    let rate = net.tokens(rates.id()).next().expect("seeded").0;
    let reserved = net.fire(hold).unwrap().expect("named");
    let holders = |held: Vec<petritype::Holder>| -> Vec<_> {
        held.into_iter()
            .map(|each| (each.firing, each.transition, each.reserved))
            .collect()
    };
    assert_eq!(
        holders(net.token_held_by(rates.id(), rate)),
        [(reserved.id(), hold, true)]
    );
    assert_eq!(
        holders(net.net_held_by(inner_id)),
        [(reserved.id(), hold, true)]
    );

    // Launched, its transition function at the gate: it holds them still,
    // no longer reserved.
    let launched = net.launch(reserved.id(), Value::None).unwrap();
    gate.arrivals(1);
    assert_eq!(
        holders(net.token_held_by(rates.id(), rate)),
        [(launched.id(), hold, false)]
    );
    assert_eq!(
        holders(net.net_held_by(inner_id)),
        [(launched.id(), hold, false)]
    );
    gate.open();
    assert!(net.wait(&[launched]).unwrap()[0].landed());
}

/// A net whose only firings are reserved is at rest: a token that carries
/// it may be taken and moved, and its reservation travels with it.
#[test]
fn a_net_with_only_reservations_is_at_rest_and_travels_with_its_token() {
    let (inner, _, approve, _) = approval(&[1], 1);
    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Net>("Depot");
    let yard = b.place_nested::<Net>("Yard");
    b.seed(depot, [inner]);
    let haul = b
        .transition(
            "Haul",
            (TakeArc::new(depot).named("net"),),
            (yard.named("net").passing_on("net"),),
            |net: Lent<Net>| (net.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.had_its_turn();
    let inside = net
        .fire(None)
        .unwrap()
        .expect("the net inside reserves first");
    assert!(inside.is_reserved() && inside.transition() == approve);
    let hauled = net.fire_with(haul, Launch::WAIT).unwrap().expect("named");
    assert!(
        hauled.outcome().is_some_and(Outcome::landed),
        "its carrier was free"
    );
    assert_eq!(
        net.in_flight_summary().reserved,
        1,
        "the reservation travelled"
    );
    assert_eq!(net.count(yard.id()), 1);
    assert!(net.enabled().is_empty() && net.in_flight().is_empty());
    assert!(!net.is_quiescent_deep(), "the reservation is under way");
}

/// A duplicate copies a reserved firing as a firing in flight is copied:
/// not launched, its tokens in their places, and nothing reserved.
#[cfg(feature = "serde")]
#[test]
fn a_duplicate_copies_a_reservation_as_never_made() {
    let net_of = |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        b.serializable(inbox);
        b.seed(inbox, [4]);
        b.transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| (),
        )
        .waits_for_launch();
        b.build()
    };
    let mut templates = Templates::new();
    templates.register("Approval", net_of);
    let mut net = templates.build("Approval", &Params::new()).unwrap();
    net.fire(None).unwrap().expect("reserved");
    let copy = net.duplicate().unwrap();
    let inbox = copy.place_named("Inbox").expect("a place");
    assert_eq!(copy.count(inbox), 1, "its token in its place");
    assert!(copy.firings_reserved().is_empty());
    assert_eq!(
        net.firings_reserved().len(),
        1,
        "the original keeps its own"
    );
}

/// A duplicate treats a reservation, and a firing in flight whose
/// transition function it cannot carry, as never made: their tokens in
/// their places, nothing reserved or in flight, and counts that leave both
/// out, so that the room of their transition is whole. A duplicate's counts
/// are the landed and the failed of the original, and its reserved and
/// launched their sum, as a save gives them: a reservation a cancel ended
/// reads as launched there.
#[cfg(feature = "serde")]
#[test]
fn a_duplicate_counts_neither_a_reservation_nor_a_firing_in_flight() {
    let gate = Gate::new();
    let held = gate.clone();
    let net_of = move |_: &Params| -> Result<Net, BuildError> {
        let held = held.clone();
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        b.serializable(inbox);
        b.seed(inbox, [1, 2, 3, 4]);
        b.transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"), AskFiring),
            (),
            move |_: Lent<u32>, firing: FiringInfo| {
                if *firing.launch_value() == Value::Bool(true) {
                    held.pass();
                }
            },
        )
        .auto_concurrency(2)
        .waits_for_launch();
        b.build()
    };
    let mut templates = Templates::new();
    templates.register("Approval", net_of);
    let mut net = templates.build("Approval", &Params::new()).unwrap();
    let approve = net.transition_named("Approve").expect("a transition");
    let inbox = net.place_named("Inbox").expect("a place");

    net.fire(approve).unwrap().expect("reserved");
    assert_eq!(net.cancel_in_flight().len(), 1, "a reservation cancelled");
    net.fire(approve).unwrap().expect("reserved");
    net.launch_with(approve, Value::None, Launch::WAIT).unwrap();
    net.fire(approve).unwrap().expect("reserved");
    let held_open = net.launch(approve, Value::Bool(true)).unwrap();
    gate.arrivals(1);
    net.fire(approve).unwrap().expect("reserved");
    assert_eq!(net.transition_counts(approve), counts(4, 2, 1, 1));
    assert_eq!(
        (net.firings_in_flight().len(), net.firings_reserved().len()),
        (1, 1)
    );
    assert_eq!(
        net.transition_status(approve).unwrap().enabling_degree,
        0,
        "its room is full"
    );

    let copy = net.duplicate().unwrap();
    assert_eq!(copy.count(inbox), 3, "their tokens in their places");
    assert!(copy.firings_reserved().is_empty() && copy.firings_in_flight().is_empty());
    assert_eq!(
        copy.transition_counts(approve),
        counts(2, 2, 1, 1),
        "the landed and the failed, and their sum"
    );
    assert_eq!(copy.transition_counts(approve).unended(), 0);
    assert_eq!(copy.counts(), counts(2, 2, 1, 1));
    assert_eq!(
        copy.transition_status(approve).unwrap().enabling_degree,
        2,
        "its room is whole"
    );

    gate.open();
    net.wait(&[held_open]).unwrap();
}

/// An import of a marking into a net with a reservation, its own or a
/// subnet's at any depth, is refused as while a firing is in flight, until
/// the program cancels it; so is a scope into a subnet whose port a
/// reservation took from. The words say the transition is reserved, where a
/// firing in flight's say it is in flight.
#[cfg(feature = "serde")]
#[test]
fn an_import_and_a_subnet_scope_are_refused_while_a_reservation_stands() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.serializable(inbox);
    b.seed(inbox, [1, 2]);
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    let refusal = |net: &mut Net| match net.import_marking(&Marking::new()) {
        Err(CommandError::Net(error @ NetError::InFlight { .. })) => Some(error),
        _ => None,
    };

    net.fire(approve).unwrap().expect("reserved");
    let refused = refusal(&mut net).expect("refused while a reservation stands");
    assert!(
        matches!(refused, NetError::InFlight { transition, reserved: true, .. } if transition == approve)
    );
    assert_eq!(
        refused.to_string(),
        format!("transition \"Approve\" ({approve:?}) is reserved")
    );
    let launched = net.launch(approve, Value::None).unwrap();
    gate.arrivals(1);
    let refused = refusal(&mut net).expect("refused while a firing is in flight");
    assert_eq!(
        refused.to_string(),
        format!("transition \"Approve\" ({approve:?}) is in flight")
    );
    gate.open();
    net.wait(&[launched]).unwrap();
    net.fire(approve).unwrap().expect("reserved");
    assert!(refusal(&mut net).is_some());
    assert_eq!(net.cancel_in_flight().len(), 1, "the program cancels");
    net.import_marking(&Marking::new())
        .expect("nothing is reserved any more");

    // In a subnet: a reservation of its own, and one at its port.
    let mut inner = NetBuilder::new();
    let lobby = inner.place::<u32>("Lobby");
    let hall = inner.place::<u32>("Hall");
    inner.port(lobby);
    inner.seed(hall, [5]);
    let wait = inner
        .transition(
            "Wait",
            (TakeArc::new(hall).named("guest"),),
            (),
            |_: Lent<u32>| (),
        )
        .waits_for_launch()
        .id();
    let level = inner.build().unwrap();
    let mut b = NetBuilder::new();
    let level_3 = b.subnet_place("Level 3", level);
    let door = b.port_of::<u32>(level_3, "Lobby");
    b.seed(door, [7]);
    let leave = b
        .transition(
            "Leave",
            (TakeArc::new(door).named("guest"),),
            (),
            |_: Lent<u32>| (),
        )
        .waits_for_launch()
        .id();
    let mut world = b.build().unwrap();
    world.had_its_turn();
    let inside = world
        .fire(None)
        .unwrap()
        .expect("the subnet reserves first");
    assert_eq!((inside.transition(), inside.path().len()), (wait, 1));
    let Err(CommandError::Net(refused)) = world.import_marking(&Marking::new()) else {
        panic!("a subnet's reservation");
    };
    let reasons: Vec<&NetError> = refused.reasons().collect();
    assert!(
        matches!(reasons[..], [
            NetError::SubnetNotSaved { .. },
            NetError::InFlight { transition, path, reserved: true, .. },
        ] if *transition == wait && path.len() == 1),
        "no template built the level either"
    );
    let level = world.subnet(level_3.id()).unwrap().id();
    assert_eq!(
        refused.to_string(),
        format!(
            "subnet place \"Level 3\" ({:?}) holds a net built without a template, so it has no \
             saved form to load; also, firing 1 of transition \"Wait\" is reserved in net \
             \"{level:?}\", the subnet of place \"Level 3\"",
            level_3.id()
        )
    );
    world.fire(leave).unwrap().expect("reserved");
    let refused = world.subnet_scope(level_3.id(), |_| ()).unwrap_err();
    assert!(
        matches!(refused, NetError::SubnetHeld { transition, reserved: true, .. } if transition == leave)
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "the subnet of place \"Level 3\" is held still while firing 1 of transition \"Leave\" \
             ({leave:?}), which has an arc on one of its ports, is reserved"
        )
    );
}

/// The engine's cancelling of every firing ends a reservation: failed as
/// cancelled, its tokens back where they stood, no function abandoned, and
/// counted as failed.
#[test]
fn a_cancel_ends_a_reservation_as_cancelled() {
    let (mut net, places, approve, seen) = approval(&[1], 1);
    let reserved = net.fire(approve).unwrap().expect("named");
    let token = net.firings_reserved()[0].tokens[0].id;
    net.record_events(true);
    assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&reserved));
    let Some(Outcome::Failed(failed)) = reserved.outcome() else {
        panic!("{reserved:?}")
    };
    assert_eq!(failed.kind, FailureKind::Cancelled);
    assert!(!reserved.is_reserved());
    assert_eq!(
        net.tokens(places.inbox.id())
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        [token]
    );
    assert!(net.abandoned().is_empty(), "no function abandoned");
    assert_eq!(net.counts(), counts(1, 0, 0, 1));
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&events[..], [Event::Failed { kind: FailureKind::Cancelled, abandoned: false, put_back, .. }]
            if put_back.len() == 1 && put_back[0].id == token),
        "{events:?}"
    );
    assert!(seen.lock().unwrap().is_empty());
    assert!(matches!(
        net.launch(approve, Value::None),
        Err(NetError::NotReserved(_))
    ));
}

/// The four counts move at the four moments: reserved, launched, landed,
/// failed.
#[test]
fn the_four_counts_move_at_the_four_moments() {
    let (mut net, _, approve, _) = approval(&[1, 2], 2);
    net.fire(approve).unwrap();
    assert_eq!(net.counts(), counts(1, 0, 0, 0));
    assert_eq!(net.counts().unended(), 1);
    net.launch_with(approve, Value::None, Launch::WAIT).unwrap();
    assert_eq!(net.counts(), counts(1, 1, 1, 0));
    net.fire(approve).unwrap();
    net.cancel_in_flight();
    assert_eq!(net.transition_counts(approve), counts(2, 1, 1, 1));
    assert_eq!(net.counts().unended(), 0);
}

/// A launch control of any kind launches the oldest reservation of its
/// transition with the value its kind carries, answered at launch; with
/// nothing reserved it is refused as `launch` is. A fire control on such a
/// transition reserves.
#[test]
fn a_launch_control_launches_the_oldest_with_the_value_its_kind_carries() {
    let seen: Seen = Arc::default();
    let saw = Arc::clone(&seen);
    let started = Arc::new(AtomicUsize::new(0));
    let starts = Arc::clone(&started);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1, 2, 3, 4, 5]);
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"), AskFiring),
            (),
            move |_: Lent<u32>, firing: FiringInfo| {
                starts.fetch_add(1, Ordering::SeqCst);
                saw.lock().unwrap().push(firing.launch_value().clone());
            },
        )
        .auto_concurrency(5)
        .waits_for_launch()
        .id();
    b.control(Control::fire("reserve", "Reserve", approve));
    b.control(Control::launch("button", "Go", approve));
    b.control(
        Control::launch("toggle", "Go?", approve)
            .with_kind(ControlKind::Toggle)
            .unwrap(),
    );
    b.control(
        Control::launch("slider", "How far", approve)
            .with_kind(ControlKind::Slider {
                start: 0.0,
                stop: 10.0,
                step: 0.5,
            })
            .unwrap(),
    );
    b.control(
        Control::launch("text", "Why", approve)
            .with_kind(ControlKind::Text { placeholder: None })
            .unwrap(),
    );
    let mut net = b.build().unwrap();
    assert_eq!(
        net.controls()
            .iter()
            .filter_map(|control| control.action())
            .map(|action| action.name())
            .collect::<Vec<_>>(),
        ["fire", "launch", "launch", "launch", "launch"]
    );

    let refused = net.press("button", Value::None);
    assert!(
        matches!(refused, Err(PressError::Launch(NetError::NotReserved(_)))),
        "{refused:?}"
    );
    let mut reserved = Vec::new();
    for _ in 0..4 {
        let Pressed::Fired(firing) = net.press("reserve", Value::None).unwrap() else {
            panic!("a fire control fires");
        };
        assert!(firing.is_reserved(), "a fire control reserves");
        reserved.push(firing);
    }
    assert_eq!(started.load(Ordering::SeqCst), 0);
    let presses = [
        ("button", Value::None),
        ("toggle", Value::Bool(true)),
        ("slider", Value::Number(2.5)),
        ("text", Value::Text("because".into())),
    ];
    for (at, (name, value)) in presses.iter().enumerate() {
        let pressed = net.press_with(name, value.clone(), Launch::WAIT).unwrap();
        let Pressed::Launched(firing) = pressed else {
            panic!("{name}: {pressed:?}");
        };
        assert_eq!(firing, reserved[at], "{name}: the oldest");
        assert!(firing.outcome().is_some_and(Outcome::landed));
    }
    assert_eq!(*seen.lock().unwrap(), presses.map(|(_, value)| value));
}

/// The build refuses a launch control whose transition does not wait for
/// its launch.
#[test]
fn a_launch_control_on_a_transition_that_does_not_wait_is_refused_at_build() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    b.control(Control::launch("go", "Go", copy));
    let refused = b.build().unwrap_err();
    assert!(
        matches!(refused, BuildError::LaunchControlNode { .. }),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "control \"go\" launches transition \"Copy\", which is not a transition that waits for its launch"
    );
}

/// A reservation dropped with its net goes as a firing in flight does: it
/// never ends, and its handle keeps no outcome.
#[test]
fn a_reservation_dropped_with_its_net_goes_with_it() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let slow_in = b.place::<u32>("Slow in");
    b.seed(inbox, [1]);
    b.seed(slow_in, [1]);
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| (),
        )
        .waits_for_launch()
        .id();
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("n"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .id();
    let mut net = b.build().unwrap();
    let reserved = net.fire(approve).unwrap().expect("named");
    let launched = net.fire(slow).unwrap().expect("named");
    gate.arrivals(1);
    drop(net);
    gate.open();
    assert!(reserved.outcome().is_none() && launched.outcome().is_none());
}

// ----- a switched-off transition launches nothing; one reservation cancelled --

/// `Stock` waits for its launch, two firings at once: it takes an item from
/// `Inbox`, which holds 1, 2 and 3, and passes it on to `Shelf`, which holds
/// three at most.
fn stocking() -> (Net, PlaceRef<u32>, PlaceRef<u32>, TransitionId) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 3);
    b.seed(inbox, [1, 2, 3]);
    let stock = b
        .transition(
            "Stock",
            (TakeArc::new(inbox).named("item"),),
            (shelf.named("shelf").passing_on("item"),),
            |item: Lent<u32>| (item.pass_on(),),
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .id();
    (b.build().unwrap(), inbox, shelf, stock)
}

/// The reason a launch of `firing`, reserved, of a switched-off transition
/// is refused with.
fn switched_off(firing: FiringId) -> NotEnabledReason {
    NotEnabledReason::SwitchedOff {
        firing: Some(firing),
    }
}

/// Whether `refused` is the refusal of a launch of `firing`, reserved, of
/// the switched-off `transition`.
fn is_switched_off(refused: &NetError, transition: TransitionId, firing: FiringId) -> bool {
    matches!(refused, NetError::NotEnabled { transition: t, reason, .. }
        if *t == transition && **reason == switched_off(firing))
}

/// A reserved firing of a transition switched off is not launched, by the
/// oldest or by its id: refused as a named fire of a switched-off
/// transition is, `NotEnabled`, the reason naming the firing, which stays
/// reserved. Nothing changes: it holds its tokens and its room, and counts
/// against auto-concurrency as before.
#[test]
fn a_reservation_of_a_switched_off_transition_is_not_launched_and_stands() {
    let (mut net, inbox, shelf, stock) = stocking();
    let reserved = net.step().unwrap();
    assert_eq!(reserved.len(), 2);
    net.switch_off(stock).unwrap();
    net.record_events(true);
    let before = (net.holding(inbox.id()), net.holding(shelf.id()));
    assert_eq!((before.0.out, before.1.coming), (2, 2), "held as reserved");

    for (named, firing) in [
        (Reservation::Oldest(stock), reserved[0].id()),
        (Reservation::Firing(reserved[1].id()), reserved[1].id()),
    ] {
        for launch in [Launch::default(), Launch::WAIT] {
            let refused = net.launch_with(named, Value::None, launch).unwrap_err();
            assert!(is_switched_off(&refused, stock, firing), "{refused:?}");
            assert_eq!(
                refused.to_string(),
                format!(
                    "transition \"Stock\" is not enabled: switched off; its firing {firing} \
                     stays reserved"
                )
            );
        }
    }
    assert_eq!(net.drain_events().count(), 0, "nothing changed");
    assert!(reserved.iter().all(Firing::is_reserved));
    assert_eq!(net.firings_reserved().len(), 2);
    assert_eq!((net.holding(inbox.id()), net.holding(shelf.id())), before);
    assert_eq!(net.counts(), counts(2, 0, 0, 0));

    net.switch_on(stock).unwrap();
    let refused = net.fire(stock).unwrap_err();
    assert!(
        matches!(&refused, NetError::NotEnabled { reason, .. }
            if **reason == NotEnabledReason::AutoConcurrencyReached { auto_concurrency: 2 }),
        "both reservations count against auto-concurrency: {refused:?}"
    );
}

/// The refusal for a transition switched off comes after every refusal for
/// naming the reservation and before those for a thread, by the
/// transition and by the firing's id alike: a number that is not finite,
/// a function still running and nothing reserved come first, and no thread
/// comes after.
#[test]
fn a_switched_off_launch_is_refused_after_the_naming_and_before_a_thread() {
    let (mut net, _, _, stock) = stocking();
    net.switch_off(stock).unwrap();
    assert!(matches!(
        net.launch(stock, Value::None),
        Err(NetError::NotReserved(_))
    ));
    net.switch_on(stock).unwrap();
    let reserved = net.fire(stock).unwrap().expect("named");
    net.switch_off(stock).unwrap();
    let names = [
        Reservation::Oldest(stock),
        Reservation::Firing(reserved.id()),
    ];
    assert!(matches!(
        net.launch(net.next_firing_id(), Value::None),
        Err(NetError::NotReserved(_))
    ));
    for named in names {
        assert!(matches!(
            net.launch(named, Value::Number(f64::NAN)),
            Err(NetError::LaunchValueNotFinite { .. })
        ));
    }

    net.set_thread_starter(no_thread);
    for named in names {
        let refused = net.launch(named, Value::None).unwrap_err();
        assert!(
            is_switched_off(&refused, stock, reserved.id()),
            "{refused:?}"
        );
    }
    net.switch_on(stock).unwrap();
    for named in names {
        assert!(matches!(
            net.launch(named, Value::None),
            Err(NetError::ThreadUnavailable(_))
        ));
    }
    net.switch_off(stock).unwrap();

    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let slow_in = b.place::<u32>("Slow in");
    b.seed(slow_in, [1]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("n"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .id();
    let mut before = b.build().unwrap();
    before.fire(slow).unwrap();
    gate.arrivals(1);
    net.continue_abandoned(&before);
    for named in names {
        assert!(matches!(
            net.launch(named, Value::None),
            Err(NetError::FunctionStillRunning(_))
        ));
    }
    assert!(reserved.is_reserved(), "it stands");
    gate.open();
    before.cancel_in_flight();
}

/// A launch control's press of a switched-off transition is refused as its
/// launch is, and so is a launch the program makes in a net inside, a net
/// a token carries and a subnet alike.
#[test]
fn a_switched_off_reservation_is_not_launched_by_a_control_or_inside() {
    let (net, _, _, stock) = stocking();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1]);
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| (),
        )
        .waits_for_launch()
        .id();
    b.control(Control::launch("go", "Go", approve));
    let mut pressed = b.build().unwrap();
    let reserved = pressed.fire(approve).unwrap().expect("named");
    pressed.switch_off(approve).unwrap();
    let refused = pressed.press("go", Value::None).unwrap_err();
    assert!(
        matches!(&refused, PressError::Launch(error) if is_switched_off(error, approve, reserved.id())),
        "{refused:?}"
    );
    assert!(reserved.is_reserved());

    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Net>("Depot");
    b.seed(depot, [net]);
    let mut around = b.build().unwrap();
    let reserved = around
        .fire(None)
        .unwrap()
        .expect("a deep step reserves inside");
    let (token, _) = around.tokens(depot.id()).next().unwrap();
    let refused = around
        .nested_scope(depot.id(), token, |nets| {
            nets[0].1.switch_off(stock).unwrap();
            nets[0].1.launch(stock, Value::None)
        })
        .unwrap()
        .unwrap_err();
    assert!(
        is_switched_off(&refused, stock, reserved.id()),
        "{refused:?}"
    );

    let (level, _, _, stock) = stocking();
    let mut b = NetBuilder::new();
    let level_3 = b.subnet_place("Level 3", level);
    let mut world = b.build().unwrap();
    let reserved = world
        .fire(None)
        .unwrap()
        .expect("a deep step reserves in the subnet");
    let refused = world
        .subnet_scope(level_3.id(), |level| {
            level.switch_off(stock).unwrap();
            level.launch(reserved.id(), Value::None)
        })
        .unwrap()
        .unwrap_err();
    assert!(
        is_switched_off(&refused, stock, reserved.id()),
        "{refused:?}"
    );
}

/// Switched on again, a reservation launches as if nothing had happened:
/// its launch and its landing are told as those of a reservation never
/// switched off. Cancelling every firing fails it while its transition is
/// off, as it would were it on.
#[test]
fn switched_on_again_a_reservation_launches_as_if_nothing_had_happened() {
    let run = |switch: bool| {
        let (mut net, places, approve, seen) = approval(&[1], 1);
        net.record_events(true);
        let reserved = net.fire(approve).unwrap().expect("named");
        if switch {
            net.switch_off(approve).unwrap();
            assert!(net.launch(approve, Value::None).is_err());
            net.switch_on(approve).unwrap();
        }
        let launched = net
            .launch_with(reserved.id(), Value::Number(5.0), Launch::WAIT)
            .unwrap();
        assert_eq!(launched, reserved);
        assert!(launched.outcome().is_some_and(Outcome::landed));
        let events: Vec<Event> = timeless(net.drain_events())
            .into_iter()
            .filter(|event| !matches!(event, Event::Switched { .. }))
            .collect();
        (
            events,
            values(&net, places.out),
            net.counts(),
            seen.lock().unwrap().clone(),
        )
    };
    let switched = run(true);
    assert_eq!(switched, run(false));
    assert_eq!(switched.1, [6]);
    assert_eq!(switched.2, counts(1, 1, 1, 0));

    let (mut net, places, approve, _) = approval(&[1], 1);
    let reserved = net.fire(approve).unwrap().expect("named");
    net.switch_off(approve).unwrap();
    assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&reserved));
    assert!(matches!(reserved.outcome(), Some(Outcome::Failed(failed))
        if failed.kind == FailureKind::Cancelled));
    assert_eq!(values(&net, places.inbox), [1]);
    assert_eq!(net.counts(), counts(1, 0, 0, 1));
}

/// A cancel of one reservation, the oldest of a transition or one by its
/// id, switched on or off, fails it as cancelling every firing fails it:
/// the same event, the same failure and the same counts, its tokens back
/// with their ids where they stood, the room it held free. It hands back
/// the firing, ended.
#[test]
fn a_cancel_fails_one_reservation_as_cancelling_every_firing_does() {
    let (mut net, inbox, shelf, stock) = stocking();
    let ids: Vec<_> = net.tokens(inbox.id()).map(|(id, _)| id).collect();
    let reserved = net.step().unwrap();
    let (mut every, _, _, _) = stocking();
    let all = every.step().unwrap();
    net.record_events(true);
    every.record_events(true);

    net.switch_off(stock).unwrap();
    net.drain_events().for_each(drop);
    let second = net.cancel(reserved[1].id()).unwrap();
    assert_eq!(second, reserved[1]);
    assert!(!second.is_reserved());
    assert_eq!(
        net.tokens(inbox.id()).map(|(id, _)| id).collect::<Vec<_>>(),
        ids[1..],
        "back where it stood, before the token never taken"
    );
    assert_eq!(net.holding(shelf.id()).coming, 1, "its room is free");
    assert_eq!(net.transition_counts(stock), counts(2, 0, 0, 1));

    net.switch_on(stock).unwrap();
    let first = net.cancel(stock).unwrap();
    assert_eq!(first, reserved[0], "the oldest");
    assert_eq!(
        net.tokens(inbox.id()).map(|(id, _)| id).collect::<Vec<_>>(),
        ids
    );
    assert_eq!(values(&net, inbox), [1, 2, 3]);
    assert_eq!(net.holding(shelf.id()).coming, 0);
    assert_eq!(net.counts(), counts(2, 0, 0, 2));
    assert!(net.firings_reserved().is_empty());
    assert!(net.abandoned().is_empty(), "no function abandoned");

    assert_eq!(every.cancel_in_flight(), all);
    assert_eq!(every.counts(), net.counts());
    let told = |net: &mut Net| -> Vec<Event> {
        let mut events: Vec<Event> = net
            .drain_events()
            .filter(|event| !matches!(event, Event::Switched { .. }))
            .collect();
        events.sort_by_key(|event| match event {
            Event::Failed { firing, .. } => firing.get(),
            _ => 0,
        });
        events
    };
    let (cancelled, cancelled_all) = (told(&mut net), told(&mut every));
    assert_eq!(cancelled, cancelled_all);
    assert!(
        matches!(
            &cancelled[..],
            [
                Event::Failed {
                    kind: FailureKind::Cancelled,
                    abandoned: false,
                    ..
                },
                _
            ]
        ),
        "{cancelled:?}"
    );
    let failure = |firing: &Firing| {
        let Some(Outcome::Failed(failed)) = firing.outcome() else {
            panic!("{firing:?}")
        };
        (failed.kind, failed.error.to_string())
    };
    assert_eq!(failure(&first), failure(&all[0]));
    assert_eq!(failure(&second), failure(&all[1]));
}

/// A cancel is refused as a launch is for naming what it cancels, and
/// changes nothing: an unknown transition; nothing reserved, its words
/// saying what a cancel cancels; a transition that does not wait; a firing
/// unknown, in flight or ended. A firing in flight is not cancelled, and
/// lands.
#[test]
fn a_cancel_is_refused_as_a_launch_is_for_naming_what_it_cancels() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .id();
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(out).named("n"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let mut net = b.build().unwrap();
    net.switch_off(copy).unwrap();
    let id = net.id();
    net.record_events(true);

    assert!(matches!(
        net.cancel(TransitionId::new(9)),
        Err(NetError::UnknownTransition { .. })
    ));
    let not_reserved = |net: &mut Net, named: Reservation| {
        let refused = net.cancel(named).unwrap_err();
        let NetError::NotReserved(not) = &refused else {
            panic!("{refused:?}")
        };
        assert!(not.cancel);
        refused.to_string()
    };
    assert_eq!(
        not_reserved(&mut net, approve.into()),
        format!(
            "transition \"Approve\" of the net {id:?} has no firing reserved; a cancel cancels \
             a firing that waits for its launch"
        )
    );
    assert_eq!(
        not_reserved(&mut net, copy.into()),
        format!(
            "transition \"Copy\" of the net {id:?} does not wait for its launch; its firings \
             launch as they are chosen"
        )
    );
    let unknown = net.next_firing_id();
    assert_eq!(
        not_reserved(&mut net, unknown.into()),
        format!(
            "firing {unknown} of the net {id:?} is not reserved; a cancel cancels a firing that \
             waits for its launch"
        )
    );

    let flying = net.fire(approve).unwrap().expect("named");
    let standing = net.fire(approve).unwrap().expect("named");
    net.launch(flying.id(), Value::None).unwrap();
    gate.arrivals(1);
    net.drain_events().for_each(drop);
    not_reserved(&mut net, flying.id().into());
    assert_eq!(net.drain_events().count(), 0, "nothing changed");
    assert!(flying.outcome().is_none() && standing.is_reserved());
    assert_eq!(
        net.cancel(approve).unwrap(),
        standing,
        "the oldest reserved, not the one in flight"
    );
    gate.open();
    net.wait(std::slice::from_ref(&flying)).unwrap();
    assert!(flying.outcome().is_some_and(Outcome::landed), "it lands");
    not_reserved(&mut net, flying.id().into());
    not_reserved(&mut net, standing.id().into());
    assert_eq!(values(&net, out), [1]);
}

/// What refuses a launch for starting a transition function refuses no
/// cancel: no thread, a function still running, and a net held still.
#[test]
fn a_cancel_is_not_refused_for_what_starting_a_transition_function_needs() {
    let (mut net, _, approve, _) = approval(&[1, 2], 2);
    net.step().unwrap();
    net.set_thread_starter(no_thread);
    assert!(matches!(
        net.launch(approve, Value::None),
        Err(NetError::ThreadUnavailable(_))
    ));
    net.cancel(approve).expect("no thread is needed");

    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let slow_in = b.place::<u32>("Slow in");
    b.seed(slow_in, [1]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("n"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .id();
    let mut before = b.build().unwrap();
    before.fire(slow).unwrap();
    gate.arrivals(1);
    net.continue_abandoned(&before);
    assert!(matches!(
        net.launch(approve, Value::None),
        Err(NetError::FunctionStillRunning(_))
    ));
    net.cancel(approve).expect("no function is waited for");
    gate.open();
    before.cancel_in_flight();

    // A desk's net: `Work`, held at the gate, and `Approve`, which waits for
    // its launch. `Ship`, around it, takes the desk's token.
    let gate = Gate::new();
    let held = gate.clone();
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    let inbox = inner.place::<u32>("Inbox");
    inner.seed(todo, [1]);
    inner.seed(inbox, [2]);
    let work = inner
        .transition(
            "Work",
            (TakeArc::new(todo).named("in"),),
            (done.named("out").passing_on("in"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .id();
    let approve = inner
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("in"),),
            (done.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch()
        .id();
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.autonomous(desk, false);
    b.seed(desk, [inner]);
    b.transition(
        "Ship",
        (TakeArc::new(desk).named("desk"),),
        (),
        |_: Lent<Net>| {},
    );
    let mut net = b.build().unwrap();
    let token = net.tokens(desk.id()).next().unwrap().0;
    let inside = |net: &mut Net, f: &mut dyn FnMut(&mut Net) -> Result<Firing, NetError>| {
        net.nested_scope(desk.id(), token, |nets| f(nets[0].1))
            .unwrap()
    };
    let reserved = inside(&mut net, &mut |inner| {
        inner.fire(approve).map(|fired| fired.expect("named"))
    })
    .unwrap();
    let working = inside(&mut net, &mut |inner| {
        inner.fire(work).map(|fired| fired.expect("named"))
    })
    .unwrap();
    gate.arrivals(1);
    net.step().unwrap();
    assert!(matches!(
        inside(&mut net, &mut |inner| inner.launch(approve, Value::None)),
        Err(NetError::NetHeld(_))
    ));
    assert_eq!(
        inside(&mut net, &mut |inner| inner.cancel(approve)).expect("the net held still"),
        reserved
    );
    gate.open();
    net.nested_scope(desk.id(), token, |nets| nets[0].1.wait(&[working]))
        .unwrap()
        .unwrap();
}

/// A hold ends at the next choice once its transition waits only for a
/// firing reserved: `Ship`, which consumes the desk's carrier, holds the
/// desk's net still while its `Work` is in flight; once `Work` has landed,
/// `Ship` waits only for `Approve`, reserved there, a wait only the
/// reservation's launch or cancel can end, so the next step lets the net
/// go and `Approve` launches.
#[test]
fn a_hold_ends_once_its_transition_waits_only_for_a_firing_reserved() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    let inbox = inner.place::<u32>("Inbox");
    inner.seed(todo, [1]);
    inner.seed(inbox, [2]);
    let work = inner
        .transition(
            "Work",
            (TakeArc::new(todo).named("in"),),
            (done.named("out").passing_on("in"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .id();
    let approve = inner
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("in"),),
            (done.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch()
        .inline()
        .id();
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.autonomous(desk, false);
    b.seed(desk, [inner]);
    let ship = b
        .transition(
            "Ship",
            (TakeArc::new(desk).named("desk"),),
            (),
            |_: Lent<Net>| (),
        )
        .id();
    let mut net = b.build().unwrap();
    let token = net.tokens(desk.id()).next().unwrap().0;
    let inside = |net: &mut Net, f: &mut dyn FnMut(&mut Net) -> Result<Firing, NetError>| {
        net.nested_scope(desk.id(), token, |nets| f(nets[0].1))
            .unwrap()
    };
    inside(&mut net, &mut |inner| {
        inner.fire(approve).map(|fired| fired.expect("named"))
    })
    .unwrap();
    let working = inside(&mut net, &mut |inner| {
        inner.fire(work).map(|fired| fired.expect("named"))
    })
    .unwrap();
    net.step().unwrap();
    assert!(matches!(
        inside(&mut net, &mut |inner| inner.launch(approve, Value::None)),
        Err(NetError::NetHeld(refused)) if refused.transition == ship
    ));

    gate.open();
    net.nested_scope(desk.id(), token, |nets| nets[0].1.wait(&[working]))
        .unwrap()
        .unwrap();
    assert!(
        net.transition_status(ship).unwrap().waiting_for_free_token,
        "Ship waits for Approve"
    );
    net.step().unwrap();
    let launched = inside(&mut net, &mut |inner| {
        inner.launch_with(approve, Value::None, Launch::WAIT)
    })
    .expect("the hold has ended");
    assert!(launched.outcome().is_some_and(Outcome::landed));
}

/// The program cancels a reservation in a net inside as it launches one
/// there: through `nested_scope` and `subnet_scope`, its `Failed` lifted
/// into the net around.
#[test]
fn the_program_cancels_a_reservation_in_a_net_inside_through_a_scope() {
    let cancelled_inside = |event: &Event| match event {
        Event::Nested { event, .. } | Event::Subnet { event, .. } => matches!(
            &**event,
            Event::Failed {
                kind: FailureKind::Cancelled,
                ..
            }
        ),
        _ => false,
    };

    let (inner, places, approve, _) = approval(&[1], 1);
    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Net>("Depot");
    b.seed(depot, [inner]);
    let mut net = b.build().unwrap();
    net.record_events(true);
    let reserved = net.fire(None).unwrap().expect("a deep step reserves");
    net.drain_events().for_each(drop);
    let (token, _) = net.tokens(depot.id()).next().unwrap();
    let cancelled = net
        .nested_scope(depot.id(), token, |nets| nets[0].1.cancel(approve))
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.id(), reserved.id());
    assert!(cancelled.outcome().is_some_and(|outcome| !outcome.landed()));
    assert!(net.drain_events().any(|event| cancelled_inside(&event)));
    let inside = net.nested(depot.id(), token).unwrap()[0].1;
    assert_eq!(values(inside, places.inbox), [1]);

    let (level, places, _, _) = approval(&[1], 1);
    let mut b = NetBuilder::new();
    let level_3 = b.subnet_place("Level 3", level);
    let mut world = b.build().unwrap();
    world.record_events(true);
    let reserved = world.fire(None).unwrap().expect("a deep step reserves");
    world.drain_events().for_each(drop);
    let cancelled = world
        .subnet_scope(level_3.id(), |level| level.cancel(reserved.id()))
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.id(), reserved.id());
    assert!(world.drain_events().any(|event| cancelled_inside(&event)));
    assert_eq!(
        values(world.subnet(level_3.id()).unwrap(), places.inbox),
        [1]
    );
}

/// A cancel control of any kind cancels the oldest reservation of its
/// transition, switched on or off, its value checked and not used, and
/// hands back the firing; with nothing reserved it is refused as `cancel`
/// is. Its action is `cancel` and its node the transition.
#[test]
fn a_cancel_control_cancels_the_oldest_switched_on_or_off() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1, 2]);
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| (),
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .id();
    b.control(Control::cancel("drop", "Drop", approve));
    b.control(
        Control::cancel("drop_some", "Drop some", approve)
            .with_kind(ControlKind::Slider {
                start: 0.0,
                stop: 1.0,
                step: 1.0,
            })
            .unwrap(),
    );
    let mut net = b.build().unwrap();
    let control = &net.controls()[0];
    assert_eq!(
        (control.kind(), control.node(), control.action()),
        (
            &ControlKind::Button,
            Some(Node::Transition(approve)),
            Some(Action::Cancel)
        )
    );

    let reserved = net.step().unwrap();
    net.switch_off(approve).unwrap();
    let Pressed::Cancelled(first) = net.press("drop", Value::None).unwrap() else {
        panic!("a cancel control cancels");
    };
    assert_eq!(first, reserved[0], "the oldest");
    assert!(matches!(first.outcome(), Some(Outcome::Failed(failed))
        if failed.kind == FailureKind::Cancelled));
    net.switch_on(approve).unwrap();
    assert!(matches!(
        net.press("drop_some", Value::None),
        Err(PressError::WrongKind { .. })
    ));
    let Pressed::Cancelled(second) = net.press("drop_some", Value::Number(1.0)).unwrap() else {
        panic!("a cancel control of any kind cancels");
    };
    assert_eq!(second, reserved[1]);
    assert_eq!(values(&net, inbox), [1, 2]);
    assert_eq!(net.counts(), counts(2, 0, 0, 2));
    let refused = net.press("drop", Value::None);
    assert!(
        matches!(&refused, Err(PressError::Cancel(NetError::NotReserved(not))) if not.cancel),
        "{refused:?}"
    );
}

/// The build refuses a cancel control whose transition does not wait for
/// its launch.
#[test]
fn a_cancel_control_on_a_transition_that_does_not_wait_is_refused_at_build() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    b.control(Control::cancel("drop", "Drop", copy));
    let refused = b.build().unwrap_err();
    assert!(
        matches!(refused, BuildError::CancelControlNode { .. }),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "control \"drop\" cancels transition \"Copy\", which is not a transition that waits for its launch"
    );
}
