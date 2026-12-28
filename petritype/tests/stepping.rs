//! Integration tests for the stepping rule per place (DESIGN §6.6, §13).
//!
//! Each place that holds nets has one rule, [`Stepping`]: inner first (the
//! default), take turns, outer first, or passive. A deep step tries three
//! bands, inner-first nets, then the ring of the net and its take-turns
//! nets, then outer-first nets, and a member's turn is a deep step of its
//! own, so every level follows the rules of its own places. These tests are
//! the bands on one net, two levels with rules of their own, the ring and
//! its cursor, the default, a net that never comes to rest, the in-flight
//! rule of outer first, and the drivers. `tests/taking_turns.rs` tests one
//! level of take turns, and the transit example's tests outer first at
//! every place.

use std::num::NonZeroUsize;

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{Event, Firing, Launch, Lent, Net, NetBuilder, NetId, PlaceRef, Stepping, TakeArc};

use crate::support;
use support::Waiting;
use support::gate::Gate;

// ----- a few nets -----------------------------------------------------------------

/// A bare inner net with `jobs` things to do: `Todo -Work-> Done`. More
/// jobs arrive at `Todo`, its port.
fn worker(jobs: u32) -> Net {
    worker_that(jobs, false)
}

/// A [`worker`] whose `Work` is inline or not.
fn worker_that(jobs: u32, inline: bool) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.port(todo);
    b.seed(todo, 0..jobs);
    let mut work = b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    if inline {
        work.inline();
    }
    b.build().expect("a worker")
}

/// An inner net that never comes to rest: `Spin` puts back what it takes.
fn spinner() -> Net {
    let mut b = NetBuilder::new();
    let wheel = b.place::<u32>("Wheel");
    b.seed(wheel, [0]);
    b.transition(
        "Spin",
        (TakeArc::new(wheel).named("wheel"),),
        (wheel.named("wheel"),),
        |n: Lent<u32>| (*n + 1,),
    );
    b.build().expect("a spinner")
}

/// How much a worker has left to do.
fn todo(net: &Net) -> usize {
    net.count(net.place_named("Todo").expect("a worker has a Todo"))
}

/// The nets of the front tokens of `place`, one each, in token order.
fn nets_in(net: &Net, place: petritype::PlaceId) -> Vec<&Net> {
    net.tokens(place)
        .map(|(token, _)| net.nested(place, token).expect("a nested place")[0].1)
        .collect()
}

/// Where a firing of the net's choice was: the nested id of the net it
/// fired in, `None` for the net that was asked.
fn fired_in(firing: &Firing) -> Option<NetId> {
    firing.nested_ids().last().copied()
}

/// Where each of `n` firings of the net's choice was, each waited for,
/// named by `names` (`"outer"` for the net asked, `"-"` when nothing could
/// fire).
fn story(net: &mut Net, n: usize, names: &[(NetId, &'static str)]) -> Vec<&'static str> {
    (0..n)
        .map(
            |_| match net.fire_choice_and_wait().expect("nothing fails") {
                None => "-",
                Some(step) => match fired_in(&step) {
                    None => "outer",
                    Some(id) => {
                        names
                            .iter()
                            .find(|(named, _)| *named == id)
                            .expect("every net is named")
                            .1
                    }
                },
            },
        )
        .collect()
}

/// An outer net with `inbox` jobs of its own (`Inbox -Forward-> Outbox`)
/// and a `Desk` under `stepping` holding one worker with `jobs`. Workers
/// are seated at `Desk`, its port.
struct Office {
    net: Net,
    desk: PlaceRef<Net>,
    inbox: PlaceRef<u32>,
    worker: NetId,
}

fn office(stepping: Option<Stepping>, inbox: u32, jobs: u32) -> Office {
    office_that(stepping, inbox, worker(jobs), None, false)
}

/// An [`office`] whose functions are inline, each landed by the end of the
/// round that launched it.
fn inline_office(stepping: Stepping, inbox: u32, jobs: u32) -> Office {
    office_that(Some(stepping), inbox, worker_that(jobs, true), None, true)
}

/// An [`office`] whose `Forward` waits at `gate` before it hands its job on.
fn gated_office(stepping: Stepping, inbox: u32, jobs: u32, gate: Gate) -> Office {
    office_that(Some(stepping), inbox, worker(jobs), Some(gate), false)
}

fn office_that(
    stepping: Option<Stepping>,
    inbox: u32,
    worker: Net,
    gate: Option<Gate>,
    inline: bool,
) -> Office {
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let tray = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    let id = worker.id();
    b.port(desk);
    b.seed(desk, [worker]);
    b.seed(tray, 0..inbox);
    let mut forward = b.transition(
        "Forward",
        (TakeArc::new(tray).named("tray"),),
        (outbox.named("outbox").passing_on("tray"),),
        move |n: Lent<u32>| {
            if let Some(gate) = &gate {
                gate.pass();
            }
            (n.pass_on(),)
        },
    );
    if inline {
        forward.inline();
    }
    if let Some(stepping) = stepping {
        b.stepping(desk, stepping);
    }
    Office {
        net: b.build().expect("an office"),
        desk,
        inbox: tray,
        worker: id,
    }
}

// ----- the default ----------------------------------------------------------------

#[test]
fn the_default_is_inner_first() {
    let mut o = office(None, 2, 2);
    assert_eq!(o.net.stepping(o.desk.id()), Some(Stepping::InnerFirst));
    assert_eq!(Stepping::default(), Stepping::InnerFirst);
    let names = [(o.worker, "worker")];
    assert_eq!(
        story(&mut o.net, 5, &names),
        ["worker", "worker", "outer", "outer", "-"],
        "the inner net that can fire goes before the outer transition that can"
    );
}

#[test]
fn inner_first_fires_one_transition_a_deep_step() {
    let mut o = office(Some(Stepping::InnerFirst), 0, 5);
    let step = o
        .net
        .fire_choice_and_wait()
        .expect("nothing fails")
        .expect("work");
    assert_eq!(fired_in(&step), Some(o.worker));
    let worker = nets_in(&o.net, o.desk.id())[0];
    assert_eq!(todo(worker), 4, "one firing, not a run to rest");
    assert_eq!(worker.counts().landed, 1);
}

#[test]
fn an_inner_net_that_never_rests_stops_the_net_around_it_under_inner_first_only() {
    let build = |stepping| {
        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        let inbox = b.place::<u32>("Inbox");
        let outbox = b.place::<u32>("Outbox");
        let spin = spinner();
        let id = spin.id();
        b.seed(desk, [spin]);
        b.seed(inbox, [1]);
        b.transition(
            "Forward",
            (TakeArc::new(inbox).named("inbox"),),
            (outbox.named("outbox").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        b.stepping(desk, stepping);
        (b.build().expect("builds"), id)
    };

    let (mut net, spin) = build(Stepping::InnerFirst);
    let names = [(spin, "spinner")];
    assert_eq!(
        story(&mut net, 20, &names),
        ["spinner"; 20],
        "the outer net never fires"
    );
    assert_eq!(net.counts().landed, 0);

    let (mut net, spin) = build(Stepping::TakeTurns);
    let names = [(spin, "spinner")];
    assert_eq!(
        story(&mut net, 4, &names),
        ["outer", "spinner", "spinner", "spinner"],
        "the outer net has its turn, and then nothing left to fire"
    );
    assert_eq!(net.counts().landed, 1);
}

// ----- the bands ------------------------------------------------------------------

/// One net with a place of each rule, declared in the opposite order to the
/// bands': `Late` (outer first) holding a worker with one job, `Ring` (take
/// turns) one with two, `Early` (inner first) one with two, and `Shelf`
/// (passive) one with five; and three jobs of its own. Declared exposed, so
/// that the program may hand its workers more jobs through `nested_scope`:
/// an encapsulated net shields the nets inside it.
struct Bands {
    net: Net,
    late: PlaceRef<Net>,
    early: PlaceRef<Net>,
    inbox: PlaceRef<u32>,
    names: Vec<(NetId, &'static str)>,
}

fn bands() -> Bands {
    let mut b = NetBuilder::new();
    let late = b.place_nested::<Net>("Late");
    let ring = b.place_nested::<Net>("Ring");
    let early = b.place_nested::<Net>("Early");
    let shelf = b.place_nested::<Net>("Shelf");
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    b.port(inbox);
    let (l, t, e, s) = (worker(1), worker(2), worker(2), worker(5));
    let names = vec![
        (l.id(), "late"),
        (t.id(), "ring"),
        (e.id(), "early"),
        (s.id(), "shelf"),
    ];
    b.seed(late, [l]);
    b.seed(ring, [t]);
    b.seed(early, [e]);
    b.seed(shelf, [s]);
    b.seed(inbox, 0..3);
    b.transition(
        "Forward",
        (TakeArc::new(inbox).named("inbox"),),
        (outbox.named("outbox").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.stepping(late, Stepping::OuterFirst);
    b.stepping(ring, Stepping::TakeTurns);
    b.stepping(early, Stepping::InnerFirst);
    b.stepping(shelf, Stepping::Passive);
    b.exposed();
    Bands {
        net: b.build().expect("one net, four rules"),
        late,
        early,
        inbox,
        names,
    }
}

#[test]
fn a_deep_step_tries_inner_first_then_the_ring_then_outer_first() {
    let mut c = bands();
    assert_eq!(
        story(&mut c.net, 9, &c.names),
        [
            // The inner-first net until it is at rest.
            "early", "early",
            // The ring, from the net itself: it and the take-turns net in
            // turn, until both are at rest.
            "outer", "ring", "outer", "ring", "outer",
            // Then the outer-first net, and nothing: the shelf is passive.
            "late", "-",
        ],
    );
    assert!(
        c.net.is_quiescent_deep(),
        "the passive shelf does not count"
    );

    // Work everywhere again: each band in its order, the ring going on
    // after the net itself, which took its last turn.
    for place in [c.early, c.late] {
        let (token, _) = c.net.tokens(place.id()).next().expect("a worker");
        c.net
            .nested_scope(place.id(), token, |nets| {
                let todo = nets[0].1.place_ref::<u32>("Todo").expect("Todo");
                nets[0].1.put(todo, 9);
            })
            .expect("a nested place");
    }
    c.net.put(c.inbox, 9);
    assert_eq!(
        story(&mut c.net, 4, &c.names),
        ["early", "outer", "late", "-"]
    );
}

/// With the net's own transition switched off, its turns in the ring have
/// nothing to fire, and the nets inside take theirs band by band: the
/// outer-first net once the others are at rest.
#[test]
fn with_nothing_of_its_own_to_fire_the_net_s_choice_takes_the_bands_in_order() {
    let mut c = bands();
    let forward = c.net.transition_named("Forward").expect("Forward");
    c.net.switch_off(forward).expect("Forward exists");
    let mut order = Vec::new();
    while let Some(firing) = c.net.fire_choice_and_wait().expect("nothing fails") {
        let id = fired_in(&firing).expect("never the net itself");
        order.push(c.names.iter().find(|(named, _)| *named == id).unwrap().1);
    }
    assert_eq!(order, ["early", "early", "ring", "ring", "late"]);
    assert_eq!(c.net.count(c.inbox.id()), 3, "Forward never fired");
}

// ----- two levels -------------------------------------------------------------------

/// An outer net that can always fire, with a `Yard` under `outer` holding a
/// middle net, which has two jobs of its own and a `Held` place under
/// `middle` holding a worker with two.
fn two_levels(outer: Stepping, middle: Stepping) -> (Net, Vec<(NetId, &'static str)>) {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    let held = b.place_nested::<Net>("Held");
    let bottom = worker(2);
    let bottom_id = bottom.id();
    b.seed(todo, 0..2);
    b.seed(held, [bottom]);
    b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.stepping(held, middle);
    let middle = b.build().expect("the middle net");
    let middle_id = middle.id();

    let mut b = NetBuilder::new();
    let wheel = b.place::<u32>("Wheel");
    let yard = b.place_nested::<Net>("Yard");
    b.seed(wheel, [0]);
    b.seed(yard, [middle]);
    b.transition(
        "Spin",
        (TakeArc::new(wheel).named("wheel"),),
        (wheel.named("wheel"),),
        |n: Lent<u32>| (*n + 1,),
    );
    b.stepping(yard, outer);
    (
        b.build().expect("the outer net"),
        vec![(middle_id, "middle"), (bottom_id, "bottom")],
    )
}

#[test]
fn each_level_follows_the_rules_of_its_own_places() {
    // The outer net takes turns with the middle one, whose turn is its own
    // deep step: the bottom net first, inner first, until it rests.
    let (mut net, names) = two_levels(Stepping::TakeTurns, Stepping::InnerFirst);
    assert_eq!(
        story(&mut net, 10, &names),
        [
            "outer", "bottom", "outer", "bottom", "outer", "middle", "outer", "middle", "outer",
            "outer",
        ],
    );

    // The middle net goes first, inner first, and takes turns with the
    // bottom one; the outer net fires only once both are at rest.
    let (mut net, names) = two_levels(Stepping::InnerFirst, Stepping::TakeTurns);
    assert_eq!(
        story(&mut net, 6, &names),
        ["middle", "bottom", "middle", "bottom", "outer", "outer"],
    );

    // Outer first above and inner first below: the outer net can always
    // fire, so neither inner net ever has a turn.
    let (mut net, names) = two_levels(Stepping::OuterFirst, Stepping::InnerFirst);
    assert_eq!(story(&mut net, 4, &names), ["outer"; 4]);
}

// ----- the ring -----------------------------------------------------------------------

/// An outer net that can always fire, a take-turns `Ring` of two workers
/// with three jobs each, and an inner-first `Pen` it can move them to.
struct Carousel {
    net: Net,
    ring: PlaceRef<Net>,
    shelve: petritype::TransitionId,
    names: Vec<(NetId, &'static str)>,
}

fn carousel() -> Carousel {
    let mut b = NetBuilder::new();
    let wheel = b.place::<u32>("Wheel");
    let ring = b.place_nested::<Net>("Ring");
    let pen = b.place_nested::<Net>("Pen");
    let (a, c) = (worker(3), worker(3));
    let names = vec![(a.id(), "a"), (c.id(), "b")];
    b.seed(wheel, [0]);
    b.seed(ring, [a, c]);
    b.transition(
        "Spin",
        (TakeArc::new(wheel).named("wheel"),),
        (wheel.named("wheel"),),
        |n: Lent<u32>| (*n + 1,),
    );
    let shelve = b
        .transition(
            "Shelve",
            (TakeArc::new(ring).named("ring"),),
            (pen.named("pen").passing_on("ring"),),
            |net: Lent<Net>| (net.pass_on(),),
        )
        .id();
    b.stepping(ring, Stepping::TakeTurns);
    let mut net = b.build().expect("a carousel");
    // Shelving is the test's to do, by name.
    net.switch_off(shelve).expect("Shelve exists");
    Carousel {
        net,
        ring,
        shelve,
        names,
    }
}

#[test]
fn the_ring_starts_at_the_net_and_goes_on_after_whoever_fired() {
    let mut c = carousel();
    assert_eq!(
        story(&mut c.net, 6, &c.names),
        ["outer", "a", "b", "outer", "a", "b"],
        "the net itself first, then each member after the last to fire"
    );
}

#[test]
fn a_member_that_moved_to_a_place_with_another_rule_has_left_the_ring() {
    let mut c = carousel();
    assert_eq!(story(&mut c.net, 2, &c.names), ["outer", "a"]);
    // `a` fired last. Move it to the inner-first pen: the ring has nowhere
    // to go on from but the start, and `a` now goes before everyone.
    c.net.switch_on(c.shelve).expect("Shelve exists");
    c.net
        .fire_and_wait(c.shelve)
        .expect("a is at the front of the ring");
    c.net.switch_off(c.shelve).expect("Shelve exists");
    assert_eq!(
        story(&mut c.net, 5, &c.names),
        ["a", "a", "outer", "b", "outer"]
    );
    assert_eq!(nets_in(&c.net, c.ring.id()).len(), 1);
}

#[cfg(feature = "serde")]
mod saved {
    use petritype::serde_json;
    use petritype::{Lent, Net, NetBuilder, Params, Stepping, TakeArc, Templates};

    use super::support::Waiting;
    use super::{fired_in, todo};

    /// `Worker`, three jobs, and `Carousel`: `Spin` can always fire, beside
    /// a take-turns `Desk` holding a `Worker`.
    fn templates() -> Templates {
        fn worker(_: &Params) -> Result<Net, petritype::BuildError> {
            let mut b = NetBuilder::new();
            let todo = b.place::<u32>("Todo");
            let done = b.place::<u32>("Done");
            b.serializable(todo);
            b.serializable(done);
            b.seed(todo, 0..3);
            b.transition(
                "Work",
                (TakeArc::new(todo).named("todo"),),
                (done.named("done").passing_on("todo"),),
                |n: Lent<u32>| (n.pass_on(),),
            );
            b.build()
        }
        let mut templates = Templates::new();
        templates.register("Worker", worker);
        templates.register(
            "Carousel",
            |_: &Params| -> Result<Net, Box<dyn std::error::Error + Send + Sync>> {
                let mut inner = Templates::new();
                inner.register("Worker", worker);
                let mut b = NetBuilder::new();
                b.templates(&inner);
                let wheel = b.place::<u32>("Wheel");
                let desk = b.place_nested::<Net>("Desk");
                b.serializable(wheel);
                b.serializable(desk);
                b.seed(wheel, [0]);
                b.seed(desk, [inner.build("Worker", &Params::new())?]);
                b.transition(
                    "Spin",
                    (TakeArc::new(wheel).named("wheel"),),
                    (wheel.named("wheel"),),
                    |n: Lent<u32>| (*n + 1,),
                );
                b.stepping(desk, Stepping::TakeTurns);
                Ok(b.build()?)
            },
        );
        templates
    }

    #[test]
    fn the_ring_s_cursor_is_neither_saved_nor_duplicated() {
        let templates = templates();
        let mut net = templates.build("Carousel", &Params::new()).expect("built");
        let first = net.fire_choice_and_wait().expect("fires").expect("Spin");
        assert_eq!(fired_in(&first), None, "the net itself first");

        let duplicate = net.duplicate().expect("a duplicate");
        let saved = serde_json::to_value(&net).expect("a stamped net saves");
        let restored = templates.restore(saved).expect("and restores");
        for (mut copy, what) in [(duplicate, "duplicated"), (restored, "restored")] {
            let step = copy.fire_choice_and_wait().expect("fires").expect("Spin");
            assert_eq!(fired_in(&step), None, "{what}: the round starts afresh");
        }

        // The original keeps its cursor in memory: the worker's turn.
        let step = net.fire_choice_and_wait().expect("fires").expect("Work");
        assert!(fired_in(&step).is_some());
        let desk = net.place_named("Desk").expect("Desk");
        let (token, _) = net.tokens(desk).next().expect("the worker");
        assert_eq!(todo(net.nested(desk, token).expect("nested")[0].1), 2);
    }
}

#[test]
fn a_failed_turn_moves_the_cursor_and_a_set_rule_keeps_it() {
    // A take-turns worker whose one transition fails and puts its token
    // back, so it could fail for ever, beside an outer net with work.
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    inner.transition(
        "Fail",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done"),),
        |_: Lent<u32>| -> Result<(u32,), std::fmt::Error> { Err(std::fmt::Error) },
    );
    let inner = inner.build().expect("a failing worker");
    let mut o = office(Some(Stepping::TakeTurns), 3, 0);
    let (token, _) = o.net.tokens(o.desk.id()).next().expect("the idle worker");
    o.net.remove(o.desk.id(), token).expect("removable");
    o.net.put(o.desk, inner);

    let own = o.net.fire_choice_and_wait().unwrap().expect("Forward");
    assert!(own.path().is_empty(), "the net's own turn");
    // The worker's turn: a failure inside is the firing's outcome, and the
    // firing comes back ended.
    let inside = o.net.fire(None).unwrap().expect("the worker's turn");
    let failed = inside
        .outcome()
        .and_then(|outcome| outcome.failure())
        .expect("the worker's turn fails");
    assert_eq!(failed.path.len(), 1);
    assert_eq!(inside.path(), failed.path);
    // The failure was the worker's turn, so the next is the net's. A rule
    // set meanwhile, and set back, leaves the cursor where it was.
    for stepping in [Stepping::OuterFirst, Stepping::TakeTurns] {
        o.net
            .set_stepping(o.desk.id(), stepping)
            .expect("Desk holds nets");
    }
    let own = o.net.fire_choice_and_wait().unwrap().expect("Forward");
    assert!(own.path().is_empty(), "the net's own turn");
    assert!(
        o.net.fire_choice_and_wait().is_err(),
        "and the worker's again"
    );
}

// ----- outer first and a transition function in flight -------------------------

/// `Forward` waits at a gate, so it is in flight for as long as the test
/// needs; the thread limit leaves a thread for the worker beside it.
#[test]
fn outer_first_waits_for_a_firing_in_flight_and_the_other_rules_do_not() {
    let two = Launch {
        threads: NonZeroUsize::new(2),
        wait: false,
    };
    for (stepping, goes) in [
        (Stepping::InnerFirst, true),
        (Stepping::TakeTurns, true),
        (Stepping::OuterFirst, false),
        (Stepping::Passive, false),
    ] {
        let gate = Gate::new();
        let held = gate.clone();
        let mut o = gated_office(stepping, 1, 1, held);
        let forward = o.net.transition_named("Forward").expect("Forward");
        let firing = o
            .net
            .fire_with(forward, two)
            .expect("Forward is enabled")
            .expect("named");
        let step = o.net.fire_with(None, two).expect("nothing fails");
        assert_eq!(
            step.as_ref().is_some_and(|step| !step.path().is_empty()),
            goes,
            "{stepping:?}, with Forward airborne: {step:?}"
        );
        if let Some(step) = &step {
            assert!(
                step.outcome().is_some_and(|outcome| outcome.landed()),
                "a firing inside comes back ended: {step:?}"
            );
        }
        gate.open();
        assert!(o.net.wait(&[firing]).expect("it lands")[0].landed());
        if stepping == Stepping::OuterFirst {
            let step = o.net.fire_with(None, two).expect("nothing fails");
            assert!(
                step.is_some_and(|step| !step.path().is_empty()),
                "once it has landed, the outer-first worker's turn"
            );
        }
    }
}

// ----- the drivers --------------------------------------------------------------

/// What a concurrent run did, in log order: `F` for an outer firing that
/// landed, `W` for a firing inside that landed. The driver
/// launches the firings inside beside the outer net's, and they land as the
/// outer ones do.
fn concurrent_story(net: &mut Net) -> (String, drivers::RunSummary) {
    net.drain_events().for_each(drop);
    let summary = drivers::run(net, Mode::Concurrent, Limits::default()).expect("nothing fails");
    let story = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Landed { .. } => Some('F'),
            Event::Nested { event, .. } if matches!(*event, Event::Landed { .. }) => Some('W'),
            _ => None,
        })
        .collect();
    (story, summary)
}

#[test]
fn the_concurrent_driver_follows_each_rule() {
    // Take turns lets the worker and the outer net go together, so only
    // the other rules fix an order; for it, what landed is what counts. A
    // function on a thread holds no net back, so they are inline.
    for (stepping, expected, left) in [
        (Stepping::InnerFirst, Some("WWFFF"), 0),
        (Stepping::TakeTurns, None, 0),
        (Stepping::OuterFirst, Some("FFFWW"), 0),
        (Stepping::Passive, Some("FFF"), 2),
    ] {
        let mut o = inline_office(stepping, 3, 2);
        o.net.record_events(true);
        let (story, summary) = concurrent_story(&mut o.net);
        match expected {
            Some(expected) => assert_eq!(story, expected, "{stepping:?}"),
            None => {
                let mut sorted: Vec<char> = story.chars().collect();
                sorted.sort_unstable();
                assert_eq!(sorted, ['F', 'F', 'F', 'W', 'W'], "{stepping:?}: {story}");
            }
        }
        assert!(summary.quiesced, "{stepping:?}");
        assert_eq!(todo(nets_in(&o.net, o.desk.id())[0]), left, "{stepping:?}");
        assert_eq!(o.net.count(o.inbox.id()), 0);
    }
}

#[test]
fn the_fuse_blames_what_the_rule_would_try_next() {
    for (stepping, blamed) in [
        (Stepping::InnerFirst, "Work"),
        (Stepping::TakeTurns, "Work"),
        (Stepping::OuterFirst, "Forward"),
        (Stepping::Passive, "Forward"),
    ] {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            let mut o = inline_office(stepping, 3, 3);
            let limits = Limits {
                error_after_n_firings: Some(1),
                ..Limits::default()
            };
            match drivers::run(&mut o.net, mode, limits) {
                Err(DriverError::TooManyFirings { name, .. }) => {
                    assert_eq!(name, blamed, "{stepping:?}, {mode:?}");
                }
                other => panic!("{stepping:?}, {mode:?}: the fuse, not {other:?}"),
            }
        }
    }
}
