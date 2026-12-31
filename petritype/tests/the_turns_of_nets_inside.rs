//! The turns of a net and the nets inside it (`rules/nets-inside-nets.md` 23),
//! beside firings in flight and in both kinds of run. The tests that Python
//! shares are in `tests/nets_launch_in_turn.rs`, and `tests/taking_turns.rs` has
//! more of one level of turns.

use std::num::NonZeroUsize;

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{Event, Firing, Launch, Lent, Net, NetBuilder, NetError, NetId, PlaceRef, TakeArc};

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
/// and a `Desk`, whose nets are `autonomous` or not, holding one worker with
/// `jobs`.
struct Office {
    net: Net,
    desk: PlaceRef<Net>,
    inbox: PlaceRef<u32>,
    worker: NetId,
}

fn office(autonomous: bool, inbox: u32, jobs: u32) -> Office {
    office_that(autonomous, inbox, worker(jobs), None, false)
}

/// An [`office`] whose functions are inline, each landed by the end of the
/// round that launched it.
fn inline_office(autonomous: bool, inbox: u32, jobs: u32) -> Office {
    office_that(autonomous, inbox, worker_that(jobs, true), None, true)
}

/// An [`office`] whose `Forward` waits at `gate` before it hands its job on.
fn gated_office(autonomous: bool, inbox: u32, jobs: u32, gate: Gate) -> Office {
    office_that(autonomous, inbox, worker(jobs), Some(gate), false)
}

fn office_that(
    autonomous: bool,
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
    b.autonomous(desk, autonomous);
    Office {
        net: b.build().expect("an office"),
        desk,
        inbox: tray,
        worker: id,
    }
}

// ----- one firing a fire -------------------------------------------------------------

#[test]
fn a_fire_launches_one_firing_wherever_it_is() {
    let mut o = office(true, 0, 5);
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

// ----- two levels -------------------------------------------------------------------

/// An outer net that can always fire, with a `Yard` holding a middle net, which
/// has two jobs of its own and a `Held` place holding a worker with two.
fn two_levels() -> (Net, Vec<(NetId, &'static str)>) {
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
    (
        b.build().expect("the outer net"),
        vec![(middle_id, "middle"), (bottom_id, "bottom")],
    )
}

#[test]
fn each_net_goes_by_its_own_round() {
    // The outer net takes turns with the middle one, whose turns go by its own
    // round to itself and to the bottom net.
    let (mut net, names) = two_levels();
    assert_eq!(
        story(&mut net, 10, &names),
        [
            "outer", "middle", "outer", "bottom", "outer", "middle", "outer", "bottom", "outer",
            "outer",
        ],
    );
}

// ----- where the round goes on ---------------------------------------------------------

/// An outer net that can always fire, a `Ring` of two workers with three jobs
/// each, and a `Pen`, whose nets are driven, that it can move them to.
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
    b.autonomous(pen, false);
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
fn a_net_that_moved_to_a_driven_place_has_left_the_round() {
    let mut c = carousel();
    assert_eq!(story(&mut c.net, 2, &c.names), ["outer", "a"]);
    // `a` fired last. Move it to the pen: the round has nowhere to go on from
    // but the start, and `a` has no more turns.
    c.net.switch_on(c.shelve).expect("Shelve exists");
    c.net
        .fire_and_wait(c.shelve)
        .expect("a is at the front of the ring");
    c.net.switch_off(c.shelve).expect("Shelve exists");
    assert_eq!(
        story(&mut c.net, 5, &c.names),
        ["outer", "b", "outer", "b", "outer"]
    );
    assert_eq!(nets_in(&c.net, c.ring.id()).len(), 1);
}

#[cfg(feature = "serde")]
mod saved {
    use petritype::serde_json;
    use petritype::{Lent, Net, NetBuilder, Params, TakeArc, Templates};

    use super::support::Waiting;
    use super::{fired_in, todo};

    /// Three jobs.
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

    /// `Spin` can always fire, beside a `Desk` holding a `Worker`.
    fn carousel(_: &Params) -> Result<Net, Box<dyn std::error::Error + Send + Sync>> {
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
        Ok(b.build()?)
    }

    /// `Worker` and `Carousel`.
    fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("Worker", worker);
        templates.register("Carousel", carousel);
        templates
    }

    /// Of a net that a template built, and of one that none did, which is
    /// duplicated from its definition and loaded into another of the same code.
    #[test]
    fn who_had_the_last_turn_is_neither_saved_nor_duplicated() {
        let templates = templates();
        for templated in [true, false] {
            let mut net = match templated {
                true => templates.build("Carousel", &Params::new()).expect("built"),
                false => carousel(&Params::new()).expect("built"),
            };
            let first = net.fire_choice_and_wait().expect("fires").expect("Spin");
            assert_eq!(fired_in(&first), None, "the net itself first");

            let duplicate = net.duplicate().expect("a duplicate");
            let saved = serde_json::to_value(&net).expect("it saves");
            let restored = if templated {
                templates.restore(saved).expect("and restores")
            } else {
                let mut other = carousel(&Params::new()).expect("built");
                other.fire_choice_and_wait().expect("fires").expect("Spin");
                other.load_saved(&saved).expect("and loads");
                other
            };
            for (mut copy, what) in [(duplicate, "duplicated"), (restored, "restored")] {
                let step = copy.fire_choice_and_wait().expect("fires").expect("Spin");
                assert_eq!(fired_in(&step), None, "{what}: the round starts afresh");
            }

            // The original keeps it in memory: the worker's turn.
            let step = net.fire_choice_and_wait().expect("fires").expect("Work");
            assert!(fired_in(&step).is_some());
            let desk = net.place_named("Desk").expect("Desk");
            let (token, _) = net.tokens(desk).next().expect("the worker");
            assert_eq!(todo(net.nested(desk, token).expect("nested")[0].1), 2);
        }
    }
}

/// A turn is taken once something is launched or reserved. The system gives the
/// worker's function no thread, so the fire is refused and nothing launches:
/// the next turn is the worker's still.
#[test]
fn a_fire_refused_a_thread_for_a_net_inside_takes_no_turn() {
    let mut o = office(true, 2, 2);
    o.net.had_its_turn();
    let (token, _) = o.net.tokens(o.desk.id()).next().expect("a worker");
    let desk = o.desk.id();
    let starts = |net: &mut Net, starter: fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>| {
        net.nested_scope(desk, token, |nets| nets[0].1.set_thread_starter(starter))
            .expect("a nested place");
    };
    starts(&mut o.net, |_| {
        Err(std::io::Error::other("no threads here"))
    });
    let refused = o.net.fire(None).unwrap_err();
    assert!(
        matches!(refused, NetError::ThreadUnavailable(_)),
        "{refused}"
    );
    starts(&mut o.net, |work| {
        std::thread::spawn(work);
        Ok(())
    });
    let names = [(o.worker, "worker")];
    assert_eq!(story(&mut o.net, 2, &names), ["worker", "outer"]);
}

// ----- a transition function in flight ------------------------------------------------

/// `Forward` waits at a gate, so it is in flight for as long as the test
/// needs; the thread limit leaves a thread for the worker beside it.
#[test]
fn a_net_inside_does_not_wait_for_a_firing_in_flight_in_the_net_around() {
    let two = Launch {
        threads: NonZeroUsize::new(2),
        wait: false,
    };
    for autonomous in [true, false] {
        let gate = Gate::new();
        let held = gate.clone();
        let mut o = gated_office(autonomous, 1, 1, held);
        let forward = o.net.transition_named("Forward").expect("Forward");
        let firing = o
            .net
            .fire_with(forward, two)
            .expect("Forward is enabled")
            .expect("named");
        let step = o.net.fire_with(None, two).expect("nothing fails");
        assert_eq!(
            step.as_ref().is_some_and(|step| !step.path().is_empty()),
            autonomous,
            "with Forward airborne: {step:?}"
        );
        if let Some(step) = step {
            let waited = o.net.wait(&[step]).expect("it lands");
            assert!(waited[0].landed(), "with Forward airborne still");
        }
        assert!(firing.outcome().is_none());
        gate.open();
        assert!(o.net.wait(&[firing]).expect("it lands")[0].landed());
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
fn a_concurrent_run_gives_every_autonomous_net_a_turn_each_round() {
    // A function on a thread lands when it returns, so they are inline.
    for (autonomous, expected, left) in [(true, "FWFWF", 0), (false, "FFF", 2)] {
        let mut o = inline_office(autonomous, 3, 2);
        o.net.record_events(true);
        let (story, summary) = concurrent_story(&mut o.net);
        assert_eq!(story, expected);
        assert!(summary.quiesced, "autonomous {autonomous}");
        assert_eq!(todo(nets_in(&o.net, o.desk.id())[0]), left);
        assert_eq!(o.net.count(o.inbox.id()), 0);
    }
}

#[test]
fn the_fuse_blames_the_firing_whose_turn_is_next() {
    for (autonomous, blamed) in [(true, "Work"), (false, "Forward")] {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            let mut o = inline_office(autonomous, 3, 3);
            let limits = Limits {
                error_after_n_firings: Some(1),
                ..Limits::default()
            };
            match drivers::run(&mut o.net, mode, limits) {
                Err(DriverError::TooManyFirings { name, .. }) => {
                    assert_eq!(name, blamed, "autonomous {autonomous}, {mode:?}");
                }
                other => panic!("autonomous {autonomous}, {mode:?}: the fuse, not {other:?}"),
            }
        }
    }
}
