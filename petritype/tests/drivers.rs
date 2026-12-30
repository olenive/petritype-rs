//! The drivers: the loops that run a net rather than step it.
//!
//! A driver adds no semantics of its own (it is `fire` or `step`, and
//! `wait`, in a loop), so what these tests are about is
//! the loop's own decisions: when it stops (quiescence, a firing limit, a
//! fuse), what it does about a failed firing, and the promise that it never
//! goes home with a firing still in flight. The concurrent mode is wall-clock
//! ordered, so nothing here asserts *which* transition function finished
//! first; functions are held at gates instead, so that what overlapped, and
//! what was in flight when something happened, is shown by the order of
//! events, never by how long a function took.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use petritype::control::{Control, Pressed, Value};
use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal, RunSummary};
use petritype::{
    Clock, Command, Counts, Does, EndReason, Event, FailureKind, Firing, FiringId, InputToken,
    Launch, Lent, ManualTime, Net, NetBuilder, NetError, Offered, Outcome, PlaceId, PlaceRef,
    PlacedToken, ReadArc, SelectionFault, Selector, Stepping, TakeArc, Timing, TransitionId,
};

use crate::support;
use support::gate::{Gate, PATIENCE, Returns, within_patience};
use support::{UNTIMED, Waiting, timeless};

/// A transition function's failure, erased into `petritype::FiringFailed`
/// by the engine.
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// Reads a place back as plain values, oldest first.
fn values<T: Clone + Send + Sync + 'static>(net: &Net, place: PlaceId) -> Vec<T> {
    net.tokens(place)
        .map(|(_, value)| {
            value
                .downcast_ref::<T>()
                .expect("the place holds this type")
                .clone()
        })
        .collect()
}

/// The same, sorted, for a concurrent run where arrival order is wall-clock
/// order and so is not a property of the net.
fn sorted(net: &Net, place: PlaceId) -> Vec<u32> {
    let mut found = values::<u32>(net, place);
    found.sort_unstable();
    found
}

/// `Inbox -> Double -> Middle -> AddOne -> Out`: two firings per token, and
/// the second transition only becomes enabled once the first has fired.
fn chain(
    seed: impl IntoIterator<Item = u32>,
) -> (Net, PlaceRef<u32>, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let middle = b.place::<u32>("Middle");
    let out = b.place::<u32>("Out");
    b.seed(inbox, seed);
    b.transition(
        "Double",
        (TakeArc::new(inbox).named("inbox"),),
        (middle.named("middle"),),
        |n: Lent<u32>| (*n * 2,),
    );
    b.transition(
        "AddOne",
        (TakeArc::new(middle).named("middle"),),
        (out.named("out"),),
        |n: Lent<u32>| (*n + 1,),
    );
    let net = b.build().expect("a two-transition chain");
    (net, inbox, middle, out)
}

/// One transition, `n` tokens waiting: a net that needs exactly `n` firings.
fn straight(
    seed: impl IntoIterator<Item = u32>,
) -> (Net, PlaceRef<u32>, PlaceRef<u32>, TransitionId) {
    straight_with(seed, None)
}

/// [`straight`], its net built with `selector`, if any.
fn straight_with(
    seed: impl IntoIterator<Item = u32>,
    selector: Option<Selector>,
) -> (Net, PlaceRef<u32>, PlaceRef<u32>, TransitionId) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(inbox, seed);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    if let Some(selector) = selector {
        b.selector(selector);
    }
    let net = b.build().expect("a one-transition net");
    (net, inbox, out, double)
}

/// A selector that declines whatever it is offered, which is an error.
fn declining() -> Selector {
    Selector::function("decline", (), |_: &[Offered]| None)
}

/// `width` independent transitions, each with its own input and output place,
/// each transition function passing `gate` before it answers: the shape
/// that shows whether a driver runs functions side by side or one after
/// another.
fn independent(width: u32, gate: &Gate) -> (Net, Vec<PlaceRef<u32>>, Vec<PlaceRef<u32>>) {
    let mut b = NetBuilder::new();
    let mut ins = Vec::new();
    let mut outs = Vec::new();
    for i in 0..width {
        let inbox = b.place::<u32>(format!("In{i}"));
        let out = b.place::<u32>(format!("Out{i}"));
        b.port(inbox);
        b.seed(inbox, [i]);
        let gate = gate.clone();
        b.transition(
            format!("Work{i}"),
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            move |n: Lent<u32>| {
                gate.pass();
                (*n + 100,)
            },
        );
        ins.push(inbox);
        outs.push(out);
    }
    let net = b.build().expect("independent transitions");
    (net, ins, outs)
}

fn failed_events(net: &mut Net) -> Vec<Event> {
    net.drain_events()
        .filter(|event| matches!(event, Event::Failed { .. }))
        .collect()
}

fn assert_send_sync<T: Send + Sync + 'static>() {}
fn assert_copy<T: Copy>() {}
fn assert_clone_eq<T: Clone + Eq>() {}

// ----- sequential: quiescence and the firing limit -----------------------------------

#[test]
fn sequential_run_reaches_quiescence() {
    let (mut net, inbox, middle, out) = chain([1, 2, 3]);

    let summary =
        drivers::run(&mut net, Mode::Sequential, Limits::default()).expect("nothing fails");

    assert!(summary.quiesced, "the net ran out of work");
    assert_eq!(summary.counts.landed, 6, "two firings per token");
    assert_eq!(summary.counts.failed, 0);
    assert_eq!(values::<u32>(&net, out.id()), [3, 5, 7]);
    assert_eq!(net.count(inbox.id()), 0);
    assert_eq!(net.count(middle.id()), 0);
    assert!(net.enabled().is_empty());
    assert!(net.in_flight().is_empty());
    assert_eq!(net.counts().landed, 6, "the summary is a delta of this");
}

#[test]
fn sequential_stop_after_n_firings_pauses_and_resumes() {
    let (mut net, inbox, _middle, out) = chain([1, 2, 3]);
    let limited = Limits {
        stop_after_n_firings: Some(2),
        ..Limits::default()
    };

    let first = drivers::run(&mut net, Mode::Sequential, limited).expect("limited");

    assert!(!first.quiesced, "a limit ended the call, not the net");
    assert_eq!(first.counts.landed, 2);
    assert_eq!(first.counts.failed, 0);
    assert_eq!(net.count(inbox.id()), 1, "one token never left the inbox");
    assert!(!net.enabled().is_empty(), "work remains");

    let rest = drivers::run(&mut net, Mode::Sequential, Limits::default()).expect("the remainder");

    assert!(rest.quiesced);
    assert_eq!(rest.counts.landed, 4, "counts are per call, not per net");
    assert_eq!(values::<u32>(&net, out.id()), [3, 5, 7]);
    assert_eq!(net.counts().landed, 6);
}

// ----- the fuse ------------------------------------------------------------

#[test]
fn fuse_trips_before_consuming_anything() {
    let (mut net, inbox, out, double) = straight([1, 2, 3]);
    net.record_events(true);
    let limits = Limits {
        error_after_n_firings: Some(0),
        ..Limits::default()
    };

    let error = drivers::run(&mut net, Mode::Sequential, limits)
        .expect_err("a spent fuse and an enabled transition");

    match error {
        DriverError::TooManyFirings {
            limit,
            transition,
            summary,
            ..
        } => {
            assert_eq!(limit, 0);
            assert_eq!(transition, double);
            assert_eq!(summary.counts.landed, 0);
            assert_eq!(summary.counts.failed, 0);
            assert!(!summary.quiesced);
        }
        other => panic!("expected TooManyFirings, got {other:?}"),
    }

    assert_eq!(
        values::<u32>(&net, inbox.id()),
        [1, 2, 3],
        "nothing was consumed for the launch that did not happen"
    );
    assert_eq!(net.count(out.id()), 0);
    assert_eq!(net.counts().landed, 0);
    assert!(net.in_flight().is_empty());
    assert!(failed_events(&mut net).is_empty(), "no firing failed");
}

#[test]
fn fuse_at_exactly_the_firings_needed_does_not_trip() {
    let (mut net, _inbox, out, _double) = straight([1, 2, 3]);
    let limits = Limits {
        error_after_n_firings: Some(3),
        ..Limits::default()
    };

    let summary = drivers::run(&mut net, Mode::Sequential, limits)
        .expect("nothing attempted to fire past the limit");

    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 3);
    assert_eq!(values::<u32>(&net, out.id()), [2, 4, 6]);
}

/// The fuse counts a run's own launches, from none at each run
/// (`rules/firing.md` 4): what two runs launched before does not blow the
/// third's.
#[test]
fn fuse_counts_within_one_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (mut net, inbox, out, _double) = straight([1, 2, 3, 4, 5, 6]);
        let one_launch = Limits {
            stop_after_n_firings: Some(1),
            error_after_n_firings: Some(2),
            ..Limits::default()
        };
        for run in 1..=2 {
            let summary = drivers::run(&mut net, mode, one_launch).expect("one launch of two");
            assert_eq!(summary.counts.landed, 1, "{mode:?}, run {run}");
        }
        let error = drivers::run(
            &mut net,
            mode,
            Limits {
                stop_after_n_firings: None,
                ..one_launch
            },
        )
        .expect_err("its own third launch is one too many");
        let DriverError::TooManyFirings { summary, .. } = error else {
            panic!("expected TooManyFirings");
        };
        assert_eq!(
            summary.counts.launched, 2,
            "{mode:?}: the third launches two"
        );
        assert_eq!(net.count(inbox.id()), 2, "{mode:?}");
        assert_eq!(net.count(out.id()), 4, "{mode:?}");
    }
}

#[test]
fn fuse_trips_mid_run() {
    let (mut net, inbox, out, _double) = straight([1, 2, 3, 4, 5]);
    let limits = Limits {
        error_after_n_firings: Some(2),
        ..Limits::default()
    };

    let error = drivers::run(&mut net, Mode::Sequential, limits)
        .expect_err("the third firing was attempted");

    let DriverError::TooManyFirings { limit, summary, .. } = error else {
        panic!("expected TooManyFirings");
    };
    assert_eq!(limit, 2);
    assert_eq!(summary.counts.landed, 2);
    assert_eq!(values::<u32>(&net, out.id()), [2, 4]);
    assert_eq!(
        values::<u32>(&net, inbox.id()),
        [3, 4, 5],
        "the three that never fired are still waiting"
    );
}

/// A spent fuse blows only once the selector has chosen a firing to
/// launch: a selector that declines ends the run with the choice it could
/// not make, in either mode, and the fuse never blows. One firing at a
/// time, the fuse blew for the first enabled transition, unasked of the
/// selector.
#[test]
fn a_selector_that_declines_ends_the_run_before_a_spent_fuse_blows() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (mut net, inbox, _out, _double) = straight_with([1, 2, 3], Some(declining()));
        let limits = Limits {
            error_after_n_firings: Some(0),
            ..Limits::default()
        };

        let error = drivers::run(&mut net, mode, limits).expect_err("the selector declines");

        assert!(
            matches!(
                &error,
                DriverError::SelectionFailed { error, .. }
                    if matches!(error.why, SelectionFault::Declined { .. })
            ),
            "{mode:?}: {error:?}"
        );
        assert_eq!(net.counts().landed, 0, "{mode:?}");
        assert_eq!(net.count(inbox.id()), 3, "{mode:?}: nothing taken");
    }
}

// ----- sequential: what a failure means for the loop -----------------------

/// `Inbox -> Break` fails every time; `Spare -> Copy` is enabled beside it
/// and declared second, so the default selector reaches it only once `Break`
/// has had its turn.
fn one_broken_one_sound() -> (
    Net,
    PlaceRef<u32>,
    PlaceRef<u32>,
    PlaceRef<u32>,
    TransitionId,
) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let spare = b.place::<u32>("Spare");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    b.seed(spare, [7, 8]);
    let broken = b
        .transition(
            "Break",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |_n: Lent<u32>| -> Result<(u32,), Refused> { Err(Refused) },
        )
        .id();
    b.transition(
        "Copy",
        (TakeArc::new(spare).named("spare"),),
        (out.named("out").passing_on("spare"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let net = b.build().expect("one broken, one sound");
    (net, inbox, spare, out, broken)
}

#[test]
fn stop_on_failure_ends_a_sequential_run() {
    let (mut net, _inbox, spare, out, broken) = one_broken_one_sound();

    let error = drivers::run(&mut net, Mode::Sequential, Limits::default())
        .expect_err("the first firing failed");

    match error {
        DriverError::FiringFailed { summary, error } => {
            assert_eq!(error.transition, broken);
            assert_eq!(error.error.to_string(), "refused");
            assert_eq!(summary.counts.failed, 1);
            assert_eq!(summary.counts.landed, 0);
            assert!(!summary.quiesced);
        }
        other => panic!("expected FiringFailed, got {other:?}"),
    }

    assert_eq!(
        net.count(spare.id()),
        2,
        "the run stopped: the sound transition never got a turn"
    );
    assert_eq!(net.count(out.id()), 0);
    assert!(net.in_flight().is_empty());
}

#[test]
fn a_failure_stops_the_run_with_its_token_back() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    b.transition(
        "Break",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        |_n: Lent<u32>| -> Result<(u32,), Refused> { Err(Refused) },
    );
    let mut net = b.build().expect("a transition that always fails");
    let before: Vec<_> = net.tokens(inbox.id()).map(|(id, _)| id).collect();

    let error = drivers::run(&mut net, Mode::Sequential, Limits::default())
        .expect_err("the failure stops the run");
    let DriverError::FiringFailed { summary, .. } = error else {
        panic!("expected FiringFailed");
    };
    assert_eq!(
        summary.counts.failed, 1,
        "one attempt, then the run stopped"
    );
    assert_eq!(summary.counts.landed, 0);
    assert_eq!(
        net.tokens(inbox.id()).map(|(id, _)| id).collect::<Vec<_>>(),
        before,
        "the token is back where it started, with its id"
    );
}

// ----- concurrent ----------------------------------------------------------

/// The four functions wait at a gate that opens only once all four have
/// come to it: functions run one after another would never all come, and
/// the run would fail as the first gives up.
#[test]
fn concurrent_runs_independent_functions_side_by_side() {
    let gate = Gate::new();
    let (mut net, _ins, outs) = independent(4, &gate);
    let opener = {
        let gate = gate.clone();
        thread::spawn(move || {
            gate.arrivals(4);
            gate.open();
        })
    };

    // Four threads, so that four functions can overlap.
    let four = Mode::ConcurrentWith {
        threads: NonZeroUsize::new(4).expect("not zero"),
    };
    let summary = drivers::run(&mut net, four, Limits::default()).expect("nothing fails");
    opener
        .join()
        .expect("all four functions came to the gate at once");

    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 4);
    assert_eq!(summary.counts.failed, 0);
    assert!(net.in_flight().is_empty(), "nothing goes home in flight");
    for (i, out) in outs.iter().enumerate() {
        assert_eq!(values::<u32>(&net, out.id()), [100 + i as u32]);
    }
}

#[test]
fn concurrent_chain_reaches_quiescence() {
    let (mut net, inbox, middle, out) = chain([1, 2, 3]);

    let summary =
        drivers::run(&mut net, Mode::Concurrent, Limits::default()).expect("nothing fails");

    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 6);
    assert_eq!(net.count(inbox.id()), 0);
    assert_eq!(net.count(middle.id()), 0);
    assert_eq!(
        sorted(&net, out.id()),
        [3, 5, 7],
        "arrival order is wall-clock order; the multiset is the net's"
    );
    assert!(net.in_flight().is_empty());
}

/// A reading transition function runs on a worker beside the others:
/// `Bump`'s function waits until a function of `Work` has started, which it
/// could not do had it run inside the launch sweep.
#[test]
fn concurrent_runs_reading_and_taking_functions_side_by_side() {
    let (started, waited) = mpsc::channel::<()>();
    let waited = Mutex::new(waited);
    let met = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&met);
    let mut b = NetBuilder::new();
    let ticks = b.place::<u32>("Ticks");
    let live = b.place::<u32>("Live");
    let sums = b.place::<u32>("Sums");
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(ticks, [5]);
    b.seed(live, [10]);
    b.seed(jobs, [1, 2]);
    let bump = b
        .transition(
            "Bump",
            (
                TakeArc::new(ticks).named("ticks"),
                ReadArc::new(live).named("live"),
            ),
            (sums.named("sums"),),
            move |tick: Lent<u32>, live: &u32| {
                let heard = waited.lock().unwrap().recv_timeout(PATIENCE);
                saw.store(heard.is_ok(), Ordering::SeqCst);
                (*live + *tick,)
            },
        )
        .id();
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("jobs"),),
        (done.named("done"),),
        move |n: Lent<u32>| {
            let _ = started.send(());
            (*n * 10,)
        },
    );
    let mut net = b.build().expect("a reading and a taking transition");
    net.record_events(true);
    let tick = net.tokens(ticks.id()).next().expect("one tick").0;
    let reading = net.tokens(live.id()).next().expect("one live value").0;

    let threads = NonZeroUsize::new(2).expect("two");
    let summary = drivers::run(
        &mut net,
        Mode::ConcurrentWith { threads },
        Limits::default(),
    )
    .expect("nothing fails");

    assert!(summary.quiesced);
    assert!(met.load(Ordering::SeqCst), "Bump ran while Work did");
    assert_eq!(summary.counts.landed, 3);
    assert_eq!(values::<u32>(&net, live.id()), [10], "read, not taken");
    assert_eq!(values::<u32>(&net, sums.id()), [15]);
    assert_eq!(sorted(&net, done.id()), [10, 20]);
    assert!(net.in_flight().is_empty());
    assert!(!net.is_in_flight(bump));

    // The reading firing is launched, then landed, as the others are. It is
    // the first the sweep launched, being declared first.
    let sum = net.tokens(sums.id()).next().expect("one sum").0;
    let events: Vec<Event> = timeless(net.drain_events());
    let bumps: Vec<&Event> = events
        .iter()
        .filter(|event| match event {
            Event::Launched { transition, .. } | Event::Landed { transition, .. } => {
                *transition == bump
            }
            _ => false,
        })
        .collect();
    assert_eq!(
        bumps,
        [
            &Event::Launched {
                firing: FiringId::new(1),
                transition: bump,
                launched_at: UNTIMED,
                tokens: Some(vec![
                    InputToken {
                        arc: 0,
                        place: ticks.id(),
                        id: tick,
                        does: Does::Take,
                    },
                    InputToken {
                        arc: 1,
                        place: live.id(),
                        id: reading,
                        does: Does::Read,
                    },
                ]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            &Event::Landed {
                firing: FiringId::new(1),
                transition: bump,
                produced: vec![PlacedToken {
                    arc: 0,
                    place: sums.id(),
                    id: sum,
                }],
                note: None,
                amounts: vec![],
            },
        ],
        "{events:?}"
    );
}

/// Several transitions launched in one sweep, exactly one of which fails,
/// the others held at `gate`, so that the failure is seen while they are
/// still airborne.
fn one_failing_among_held(gate: &Gate) -> (Net, Vec<PlaceRef<u32>>, TransitionId) {
    let mut b = NetBuilder::new();
    let bad_in = b.place::<u32>("BadIn");
    let bad_out = b.place::<u32>("BadOut");
    b.seed(bad_in, [0]);
    let broken = b
        .transition(
            "Break",
            (TakeArc::new(bad_in).named("bad_in"),),
            (bad_out.named("bad_out"),),
            |_n: Lent<u32>| -> Result<(u32,), Refused> { Err(Refused) },
        )
        .id();
    let mut outs = Vec::new();
    for i in 0..3_u32 {
        let inbox = b.place::<u32>(format!("In{i}"));
        let out = b.place::<u32>(format!("Out{i}"));
        b.seed(inbox, [i]);
        let gate = gate.clone();
        b.transition(
            format!("Work{i}"),
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            move |n: Lent<u32>| {
                gate.pass();
                (*n + 100,)
            },
        );
        outs.push(out);
    }
    let net = b.build().expect("one broken among three held");
    (net, outs, broken)
}

/// The held functions' gate opens as the failure is told, which an observer
/// hears with the net as the failure left it.
#[test]
fn concurrent_stop_on_failure_drains_everything_first() {
    let gate = Gate::new();
    let (mut net, outs, broken) = one_failing_among_held(&gate);
    let airborne = Arc::new(Mutex::new(None));
    let saw = Arc::clone(&airborne);
    net.observe(move |event, _, net| {
        if matches!(event, Event::Failed { .. }) {
            *saw.lock().unwrap() = Some(net.in_flight().len());
            gate.open();
        }
    });
    // Four threads, so that every transition function is in flight
    // when the one fails.
    let four = Mode::ConcurrentWith {
        threads: NonZeroUsize::new(4).expect("not zero"),
    };

    let error =
        drivers::run(&mut net, four, Limits::default()).expect_err("one function returned Err");
    assert_eq!(
        *airborne.lock().unwrap(),
        Some(3),
        "the three others were in flight as the failure was told"
    );

    match error {
        DriverError::FiringFailed { summary, error } => {
            assert_eq!(error.transition, broken);
            assert_eq!(summary.counts.failed, 1);
            assert_eq!(summary.counts.landed, 3, "the siblings were waited for");
            assert!(!summary.quiesced);
        }
        other => panic!("expected FiringFailed, got {other:?}"),
    }

    assert!(
        net.in_flight().is_empty(),
        "every Completed was landed, none dropped"
    );
    for (i, out) in outs.iter().enumerate() {
        assert_eq!(
            values::<u32>(&net, out.id()),
            [100 + i as u32],
            "every firing that was already airborne landed"
        );
    }
}

#[test]
fn concurrent_stop_after_n_firings_caps_launches() {
    let (mut net, ins, outs) = independent(4, &Gate::opened());
    let limited = Limits {
        stop_after_n_firings: Some(2),
        ..Limits::default()
    };

    let summary = drivers::run(&mut net, Mode::Concurrent, limited).expect("limited");

    assert!(!summary.quiesced);
    assert_eq!(summary.counts.landed, 2, "the cap is on launches");
    assert_eq!(summary.counts.failed, 0);
    assert!(
        net.in_flight().is_empty(),
        "the two that were launched were waited for"
    );
    assert_eq!(net.count(outs[0].id()), 1);
    assert_eq!(net.count(outs[1].id()), 1);
    assert_eq!(net.count(outs[2].id()), 0);
    assert_eq!(net.count(ins[2].id()), 1, "never consumed");
    assert_eq!(net.count(ins[3].id()), 1);
}

#[test]
fn concurrent_fuse_trips_in_the_launch_sweep() {
    let (mut net, ins, _outs) = independent(3, &Gate::opened());
    let limits = Limits {
        error_after_n_firings: Some(1),
        ..Limits::default()
    };

    let error = drivers::run(&mut net, Mode::Concurrent, limits)
        .expect_err("the second launch of the sweep was refused");

    let DriverError::TooManyFirings {
        limit,
        transition,
        summary,
        ..
    } = error
    else {
        panic!("expected TooManyFirings");
    };
    assert_eq!(limit, 1);
    assert_eq!(
        transition,
        net.transition_named("Work1").expect("declared second"),
        "the one that was about to be launched"
    );
    assert_eq!(
        summary.counts.landed, 1,
        "the first launch was seen through"
    );
    assert!(
        net.in_flight().is_empty(),
        "the fuse drains before it reports"
    );
    assert_eq!(
        net.count(ins[1].id()),
        1,
        "nothing was consumed for the launch that did not happen"
    );
}

// ----- run_indefinitely ----------------------------------------------------

/// Stops `bell` once `each_round` has said so on `heard`, after waiting
/// `window` more: a test's stop comes at a point in its rounds rather than
/// after a time. What the stopper reads from `then` once the stop is set
/// comes back from the join.
fn stopper<T: Send + 'static>(
    bell: RunSignal,
    heard: mpsc::Receiver<()>,
    window: Duration,
    then: impl FnOnce() -> T + Send + 'static,
) -> thread::JoinHandle<T> {
    thread::spawn(move || {
        heard
            .recv_timeout(PATIENCE)
            .expect("each_round says when to stop");
        thread::sleep(window);
        bell.stop();
        then()
    })
}

/// A pace of 10 ms: a least time between the starts of two rounds. The
/// stop comes once three rounds have been made, and the run makes no round
/// after the one it was in when the stop came.
#[test]
fn run_indefinitely_sequential_fires_a_token_a_round_until_stopped() {
    let (mut net, inbox, out, _double) = straight([]);
    let bell = RunSignal::new();
    let pace = Duration::from_millis(10);
    let rounds = Arc::new(AtomicUsize::new(0));
    let (tell, heard) = mpsc::channel();
    let counted = Arc::clone(&rounds);
    let handle = stopper(bell.clone(), heard, Duration::ZERO, move || {
        counted.load(Ordering::SeqCst)
    });

    let started = Instant::now();
    let summary = drivers::run_indefinitely(&mut net, Mode::Sequential, Some(pace), &bell, |net| {
        if rounds.fetch_add(1, Ordering::SeqCst) + 1 == 3 {
            tell.send(()).expect("the stopper listens");
        }
        net.put(inbox, 1);
    })
    .expect("nothing fails");
    let returned = Instant::now();
    let at_stop = handle.join().expect("the stopper finished");

    let rounds = rounds.load(Ordering::SeqCst);
    assert!(
        rounds <= at_stop + 1,
        "the run noticed the stop: {rounds} calls of each_round, {at_stop} by the stop"
    );
    assert!(summary.counts.landed >= 2, "it fired while it waited");
    assert_eq!(summary.counts.failed, 0);
    assert!(rounds >= 3, "each_round ran");
    // A round starts no sooner than `pace` after the one before.
    let most = returned.duration_since(started).as_millis() / pace.as_millis() + 2;
    assert!(
        rounds as u128 <= most,
        "{rounds} rounds, no more than {most}"
    );
    assert_eq!(
        net.count(out.id()) as u64,
        summary.counts.landed,
        "one firing per round, each doubling one token"
    );
    assert!(net.in_flight().is_empty());
}

/// The stop comes from `each_round` while the three functions are held at
/// their gate, which opens only once the stop is set: the run must wait
/// for them, and land them, before it returns.
#[test]
fn run_indefinitely_concurrent_drains_before_it_returns() {
    let gate = Gate::new();
    let (mut net, _ins, outs) = independent(3, &gate);
    let bell = RunSignal::new();
    let (tell, heard) = mpsc::channel();
    let opens = gate.clone();
    let opener = thread::spawn(move || {
        heard
            .recv_timeout(PATIENCE)
            .expect("each_round stops the run");
        opens.open();
    });
    let mut airborne = None;

    let three = Mode::ConcurrentWith {
        threads: NonZeroUsize::new(3).expect("not zero"),
    };
    let summary = drivers::run_indefinitely(&mut net, three, None, &bell, |net| {
        if airborne.is_none() && !net.in_flight().is_empty() {
            airborne = Some(net.in_flight().len());
            bell.stop();
            tell.send(()).expect("the opener listens");
        }
    })
    .expect("nothing fails");
    opener.join().expect("the gate opened");

    assert_eq!(airborne, Some(3), "all three in flight as the stop came");
    assert_eq!(summary.counts.landed, 3, "the seeded tokens");
    assert_eq!(summary.counts.failed, 0);
    assert!(
        net.in_flight().is_empty(),
        "every airborne firing was waited for and landed"
    );
    for (i, out) in outs.iter().enumerate() {
        assert_eq!(values::<u32>(&net, out.id()), [100 + i as u32]);
    }
}

/// A run that changes nothing waits, blocked, for the bell: one round,
/// and its `each_round`, then nothing until the stop wakes it. The stop
/// comes a while after that `each_round`; a run that wrongly ended, or
/// looked again, would have done so meanwhile.
#[test]
fn run_indefinitely_waits_for_stop_on_an_idle_net() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (mut net, _inbox, _out, _double) = straight([]);
        let bell = RunSignal::new();
        let (tell, heard) = mpsc::channel();
        let handle = stopper(bell.clone(), heard, Duration::from_millis(50), || ());

        // Should the stop be lost, the run would wait for good.
        let (summary, rounds, stopped) = within_patience("the run", move || {
            let mut rounds = 0;
            let summary = drivers::run_indefinitely(&mut net, mode, None, &bell, |_net| {
                rounds += 1;
                if rounds == 2 {
                    tell.send(()).expect("the stopper listens");
                }
            })
            .expect("an idle net is not an error");
            // Read as the run returns: set only if the stop came first.
            (summary, rounds, bell.is_stopped())
        });
        handle.join().expect("the stopper finished");

        assert!(
            stopped,
            "{mode:?}: a round that changes nothing is not a finish line"
        );
        assert_eq!(
            rounds, 2,
            "{mode:?}: before the first round and after it, then a wait with no look"
        );
        assert_eq!(summary.counts.landed, 0);
        assert_eq!(summary.counts.failed, 0);
        assert_eq!(summary.reasons, [EndReason::Stopped]);
        assert!(!summary.quiesced, "a stopped run asks nothing to say so");
    }
}

/// A stop ends an endless run about to wait for the return of a function
/// the engine abandoned, its transition switched off when its firing fails,
/// though the stop came in the round before that wait, and the round's
/// looks at the run's channel took what it told: here an observer stops
/// the run as the round's look at the net finds another such function
/// returned. Two firings run out of their limit at once and fail, their
/// functions abandoned; the first returns once both have failed, and the
/// second only once the run has ended.
#[test]
fn a_stop_in_the_round_before_a_wait_for_a_return_ends_the_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        stop_in_the_round_before_a_wait_for_a_return(mode);
    }
}

fn stop_in_the_round_before_a_wait_for_a_return(mode: Mode) {
    let hand = ManualTime::new(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000));
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let (first, second) = (Gate::new(), Gate::new());
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    b.seed(inbox, [1]);
    b.seed(outbox, [2]);
    let held = first.clone();
    let send = b
        .transition(
            "Send",
            (TakeArc::new(inbox).named("n"),),
            (),
            move |_: Lent<u32>| {
                held.pass();
            },
        )
        .real_time_limit(Duration::from_secs(5))
        .switched_off_when_failed(true)
        .id();
    let held = second.clone();
    let post = b
        .transition(
            "Post",
            (TakeArc::new(outbox).named("n"),),
            (),
            move |_: Lent<u32>| {
                held.pass();
            },
        )
        .real_time_limit(Duration::from_secs(5))
        .switched_off_when_failed(true)
        .id();
    let mut net = b.build().unwrap();
    let bell = RunSignal::new();
    let stops = bell.clone();
    let (tell, heard) = mpsc::channel();
    net.observe(move |event, _, _| match event {
        Event::Failed { .. } => {
            let _ = tell.send(());
        }
        Event::FunctionReturned { .. } => stops.stop(),
        _ => {}
    });
    let returns = Returns::of(&mut net);
    let sending = net.fire(send).unwrap().unwrap();
    let posting = net.fire(post).unwrap().unwrap();
    first.arrivals(1);
    second.arrivals(1);
    hand.move_on(Duration::from_secs(6));
    let opens = first.clone();
    let opener = thread::spawn(move || {
        for _ in 0..2 {
            heard.recv_timeout(PATIENCE).expect("both fail");
        }
        opens.open();
    });

    let (run, net) = within_patience("the run", move || {
        let run = drivers::run_indefinitely(&mut net, mode, None, &bell, |_| {});
        (run, net)
    });
    opener.join().unwrap();
    let abandoned = net.abandoned().len();
    second.open();
    returns.take(2);
    let summary = run.expect("a switched-off failure ends no run");
    assert_eq!(summary.counts.failed, 2, "{mode:?}");
    assert_eq!(
        abandoned, 1,
        "{mode:?}: the second function still ran as the run ended"
    );
    for firing in [&sending, &posting] {
        let Some(Outcome::Failed(failed)) = firing.outcome() else {
            panic!("{mode:?}: failed, not {:?}", firing.outcome());
        };
        assert_eq!(failed.kind, FailureKind::TimedOut, "{mode:?}");
    }
}

/// 2027-01-15T08:00:00Z, where the clocks the tests set start.
fn eight() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// The source of real time the tests move by hand, at [`eight`].
fn hand_moved() -> ManualTime {
    ManualTime::new(eight())
}

/// A net on the source `hand`: `Send`, of priority 1, its function held at
/// `gate`, with a real-time limit of 5 s and switched off when its firing
/// fails; and `Post`, enabled all along, which `Send` holds back while in
/// flight, putting a token in the place returned. `Send` has been fired and
/// its source moved past its limit: the run that follows finds it out of
/// time and its function abandoned.
fn sent_past_its_limit(hand: &ManualTime, gate: &Gate) -> (Net, TransitionId, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    let posted = b.place::<u32>("Posted");
    b.seed(inbox, [1]);
    b.seed(outbox, [2]);
    let held = gate.clone();
    let send = b
        .transition(
            "Send",
            (TakeArc::new(inbox).named("n"),),
            (),
            move |_: Lent<u32>| {
                held.pass();
            },
        )
        .real_time_limit(Duration::from_secs(5))
        .switched_off_when_failed(true)
        .priority(1.0)
        .id();
    let post = b
        .transition(
            "Post",
            (TakeArc::new(outbox).named("n"),),
            (posted.named("posted"),),
            |n: Lent<u32>| (*n,),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.fire(send).unwrap().unwrap();
    gate.arrivals(1);
    hand.move_on(Duration::from_secs(6));
    (net, post, posted)
}

/// Rule 19 in an endless run, in both modes: while a function the engine
/// abandoned runs, its transition switched off when its firing fails, the
/// run fires nothing, waits for the function's return and carries on, the
/// failure ending no run. `each_round` lets the function go once a round
/// has found it running, and stops the run once `Post` has landed.
#[test]
fn run_indefinitely_waits_for_an_abandoned_function_then_carries_on() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (hand, gate) = (hand_moved(), Gate::new());
        let (mut net, post, posted) = sent_past_its_limit(&hand, &gate);
        let bell = RunSignal::new();
        let stops = bell.clone();
        let opens = gate.clone();
        let (run, mut net) = within_patience("the run", move || {
            let run = drivers::run_indefinitely(&mut net, mode, None, &bell, move |net| {
                // Read after a round, which found it running.
                if !net.abandoned().is_empty() {
                    opens.open();
                }
                if net.count(posted.id()) == 1 {
                    stops.stop();
                }
            });
            (run, net)
        });
        gate.open();
        let summary = run.unwrap_or_else(|error| panic!("{mode:?}: {error}"));
        assert_eq!(summary.counts.failed, 1, "{mode:?}");
        assert_eq!(summary.counts.landed, 1, "{mode:?}");
        assert_eq!(net.count(posted.id()), 1, "{mode:?}");
        let events: Vec<Event> = net.drain_events().collect();
        let returned = events
            .iter()
            .position(|event| matches!(event, Event::FunctionReturned { .. }));
        let launched = events.iter().position(
            |event| matches!(event, Event::Launched { transition, .. } if *transition == post),
        );
        assert!(
            returned.is_some() && launched.is_some() && returned < launched,
            "{mode:?}: Post launched once Send's function had returned: {events:?}"
        );
    }
}

/// Rule 19 in an endless run, in both modes: where an abandoned function's
/// transition is not switched off when its firing fails, the run ends with
/// the function still running, naming each such function, in the order
/// they were abandoned, and no other: `Audit`'s and `Weigh`'s, not
/// `Charge`'s, abandoned first. All three fail before the run starts.
#[test]
fn run_indefinitely_names_only_the_abandoned_functions_it_does_not_wait_for() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (hand, gate) = (hand_moved(), Gate::new());
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let orders = b.place::<u32>("Orders");
        let audits = b.place::<u32>("Audits");
        let scales = b.place::<u32>("Scales");
        let mut transitions = Vec::new();
        for (name, place, declared) in [
            ("Charge", orders, true),
            ("Audit", audits, false),
            ("Weigh", scales, false),
        ] {
            b.seed(place, [1]);
            let held = gate.clone();
            let transition = b
                .transition(
                    name,
                    (TakeArc::new(place).named("token"),),
                    (),
                    move |_: Lent<u32>| {
                        held.pass();
                    },
                )
                .real_time_limit(Duration::from_secs(5))
                .switched_off_when_failed(declared)
                .id();
            transitions.push(transition);
        }
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        for transition in transitions {
            net.fire(transition).unwrap().unwrap();
        }
        gate.arrivals(3);
        hand.move_on(Duration::from_secs(6));
        // Failed before the run, which a failure then does not end.
        net.catch_up().unwrap();
        assert_eq!(net.abandoned().len(), 3, "{mode:?}");
        let bell = RunSignal::new();
        let (run, net) = within_patience("the run", move || {
            let run = drivers::run_indefinitely(&mut net, mode, None, &bell, |_| {});
            (run, net)
        });
        let abandoned = net.abandoned().len();
        gate.open();
        returns.take(3);
        let Err(DriverError::FunctionStillRunning { summary, error }) = run else {
            panic!("{mode:?}: ended with a function still running, not {run:?}");
        };
        let named: Vec<&str> = std::iter::once(&error)
            .chain(&error.also)
            .map(|each| each.name.as_str())
            .collect();
        assert_eq!(named, ["Audit", "Weigh"], "{mode:?}");
        assert_eq!(summary.counts.launched, 0, "{mode:?}");
        assert_eq!(abandoned, 3, "{mode:?}: each still ran as the run ended");
    }
}

/// A stop ends an endless run, in both modes, that waits for the return of
/// a function the engine abandoned, its transition switched off when its
/// firing fails: the run ends with the function still running and nothing
/// fired. The stop comes from another thread a while after a round has
/// found the function running, by when the run waits.
#[test]
fn a_stop_ends_a_run_that_waits_for_an_abandoned_function() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (hand, gate) = (hand_moved(), Gate::new());
        let (mut net, _post, posted) = sent_past_its_limit(&hand, &gate);
        let returns = Returns::of(&mut net);
        let bell = RunSignal::new();
        let (tell, heard) = mpsc::channel();
        let handle = stopper(bell.clone(), heard, Duration::from_millis(50), || ());
        let (run, net) = within_patience("the run", move || {
            let mut told = false;
            let run = drivers::run_indefinitely(&mut net, mode, None, &bell, move |net| {
                if !told && !net.abandoned().is_empty() {
                    told = true;
                    tell.send(()).expect("the stopper listens");
                }
            });
            (run, net)
        });
        let abandoned = net.abandoned().len();
        gate.open();
        returns.next();
        let summary = run.unwrap_or_else(|error| panic!("{mode:?}: {error}"));
        handle.join().expect("the stopper finished");
        assert_eq!(
            abandoned, 1,
            "{mode:?}: the function still ran as the run ended"
        );
        assert_eq!(summary.counts.failed, 1, "{mode:?}");
        assert_eq!(summary.counts.launched, 0, "{mode:?}: nothing fired");
        assert_eq!(net.count(posted.id()), 0, "{mode:?}");
    }
}

/// A token whose `Drop` panics, but while a panic unwinds.
#[derive(Clone, Debug)]
struct Brittle;

impl Drop for Brittle {
    fn drop(&mut self) {
        if !thread::panicking() {
            panic!("a brittle token broke as it was let go of");
        }
    }
}

/// A driver's worker on which a late result breaks as it is let go of, a
/// token's `Drop` panicking there, still marks its function returned, tells
/// the panic with the return, and works on. `Charge`, of priority 1,
/// switched off when its firing fails, runs out of its limit and fails, its
/// function abandoned; that function then returns a `Brittle` receipt,
/// late. The run waits for the return, then launches `Refund`, which
/// `Charge` held back, on the same worker, and comes to rest.
#[test]
fn a_worker_whose_late_result_panics_as_it_is_let_go_of_works_on() {
    let (hand, gate) = (hand_moved(), Gate::new());
    let threads = Arc::new(Mutex::new(Vec::new()));
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let orders = b.place::<u32>("Orders");
    let refunds = b.place::<u32>("Refunds");
    let receipts = b.place::<Brittle>("Receipts");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    b.seed(refunds, [2]);
    let (held, ran) = (gate.clone(), Arc::clone(&threads));
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (receipts.named("receipt"),),
        move |_: Lent<u32>| {
            ran.lock().unwrap().push(thread::current().id());
            held.pass();
            (Brittle,)
        },
    )
    .real_time_limit(Duration::from_secs(5))
    .switched_off_when_failed(true)
    .priority(1.0);
    let ran = Arc::clone(&threads);
    b.transition(
        "Refund",
        (TakeArc::new(refunds).named("refund"),),
        (paid.named("paid"),),
        move |refund: Lent<u32>| {
            ran.lock().unwrap().push(thread::current().id());
            (*refund,)
        },
    );
    let mut net = b.build().unwrap();
    net.record_events(true);
    let (tell, heard) = mpsc::channel();
    net.observe(move |event, _, _| {
        if matches!(event, Event::Failed { .. }) {
            let _ = tell.send(());
        }
    });
    let opens = gate.clone();
    let helper = thread::spawn(move || {
        opens.arrivals(1);
        hand.move_on(Duration::from_secs(6));
        heard.recv_timeout(PATIENCE).expect("Charge fails");
        opens.open();
    });

    let (run, mut net) = within_patience("the run", move || {
        let run = drivers::run(&mut net, Mode::Concurrent, Limits::default());
        (run, net)
    });
    helper.join().unwrap();
    let summary = run.expect("a switched-off failure ends no run");
    assert!(summary.quiesced);
    assert_eq!(summary.counts.failed, 1);
    assert_eq!(summary.counts.landed, 1);
    assert_eq!(net.count(paid.id()), 1, "Refund landed");
    assert!(net.abandoned().is_empty(), "Charge's function returned");
    let told: Vec<Option<String>> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::FunctionReturned { error, .. } => Some(error),
            _ => None,
        })
        .collect();
    assert_eq!(
        told,
        [Some(
            "panicked: a brittle token broke as it was let go of".to_owned()
        )],
        "its return tells the panic"
    );
    let threads = threads.lock().unwrap();
    assert_eq!(threads.len(), 2);
    assert_eq!(
        threads[0], threads[1],
        "Refund ran on the worker Charge's late result broke on"
    );
}

/// A pace too long for the clock to end has no deadline: the run waits it
/// out until the stop, where adding a tick that long to the clock once
/// panicked. Here the transition function stops the bell.
#[test]
fn run_indefinitely_takes_a_pace_too_long_for_the_clock() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let bell = RunSignal::new();
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1]);
        let stops = bell.clone();
        b.transition(
            "Last",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>| {
                stops.stop();
                (n.pass_on(),)
            },
        );
        let mut net = b.build().expect("a one-transition net");

        let summary =
            drivers::run_indefinitely(&mut net, mode, Some(Duration::MAX), &bell, |_net| {})
                .expect("nothing fails");
        assert_eq!(summary.counts.landed, 1, "{mode:?}");
        assert_eq!(net.count(out.id()), 1, "{mode:?}");
    }
}

/// `each_round` holds `&mut Net`, and a net it puts in place of the one it
/// was handed may have fired less: the count saturates at zero, where the
/// subtraction overflowed.
#[test]
fn run_indefinitely_counts_from_zero_when_each_round_swaps_the_net() {
    let (mut net, _inbox, _out, _double) = straight([1, 2]);
    net.step_one().expect("Double fires");
    net.step_one().expect("Double fires");
    assert_eq!(net.counts().landed, 2, "before the run");
    let bell = RunSignal::new();
    let summary = drivers::run_indefinitely(&mut net, Mode::Sequential, None, &bell, |net| {
        *net = straight([]).0;
        bell.stop();
    })
    .expect("nothing fails");
    assert_eq!(summary.counts.landed, 0, "the new net fired nothing");
}

// ----- a sequential run, to its end and until stopped -------------------------

/// What a sequential run of a net left, to compare with another's: what
/// the net told of its firings' lives, in order, a net inside's under the
/// place it is in; its marking; and what the run counted.
#[derive(Debug, PartialEq)]
struct Left {
    lives: Vec<String>,
    marking: Vec<String>,
    counts: Counts,
}

impl Left {
    fn of(net: &mut Net, counts: Counts) -> Left {
        Left {
            lives: net.drain_events().filter_map(life).collect(),
            marking: marking(net),
            counts,
        }
    }
}

/// What `event` tells of a firing's life, in short words that two nets
/// built alike tell alike: no net's id and no launch's time. `None` for
/// what tells of none.
fn life(event: Event) -> Option<String> {
    Some(match event {
        Event::Reserved {
            firing, transition, ..
        } => format!("{transition:?} reserved {firing}"),
        Event::Launched {
            firing, transition, ..
        } => format!("{transition:?} launched {firing}"),
        Event::TryFailed {
            firing,
            transition,
            try_number,
            next_try_at,
            ..
        } => format!("{transition:?} try {try_number} of {firing} failed, next at {next_try_at:?}"),
        Event::TryLaunched {
            firing,
            transition,
            try_number,
            launched_at,
        } => format!("{transition:?} try {try_number} of {firing} launched at {launched_at:?}"),
        Event::Landed {
            firing, transition, ..
        } => format!("{transition:?} landed {firing}"),
        Event::Failed {
            firing,
            transition,
            kind,
            ..
        } => format!("{transition:?} failed {firing}, {kind:?}"),
        Event::Nested {
            place, net, event, ..
        } => {
            let at = [format!("in {place:?}"), net].join(" ");
            format!("{}: {}", at.trim_end(), life(*event)?)
        }
        _ => return None,
    })
}

/// How many tokens each place of `net` holds, each net a token carries
/// after its place.
fn marking(net: &Net) -> Vec<String> {
    let mut held = Vec::new();
    for (place, info) in net.places() {
        held.push(format!("{} {}", info.name, info.count));
        for (token, _) in net.tokens(place) {
            for (name, inner) in net.nested(place, token).unwrap_or_default() {
                let at = [info.name, name].join(" ");
                let inside = marking(inner).into_iter();
                held.extend(inside.map(|each| format!("{}: {each}", at.trim_end())));
            }
        }
    }
    held
}

/// `net` run sequentially to its end, and `again`, built alike, run
/// sequentially until `each_round` says the work is done: what each left.
/// Neither may stall.
fn to_its_end_and_until_stopped(
    mut net: Net,
    mut again: Net,
    mut each_round: impl FnMut(&mut Net) -> bool + Send + 'static,
) -> [Left; 2] {
    let (run, mut net) = within_patience("the run to its end", move || {
        let run = drivers::run(&mut net, Mode::Sequential, Limits::default());
        (run, net)
    });
    let ended = run.expect("the run to its end goes well");
    let (run, mut again) = within_patience("the run until stopped", move || {
        let bell = RunSignal::new();
        let run = drivers::run_indefinitely(&mut again, Mode::Sequential, None, &bell, |net| {
            if each_round(net) {
                bell.stop();
            }
        });
        (run, again)
    });
    let stopped = run.expect("the run until stopped goes well");
    [
        Left::of(&mut net, ended.counts),
        Left::of(&mut again, stopped.counts),
    ]
}

/// `name`, which takes a token from `from`, seeded with one, into `to`, its
/// function failing at its first call and passing `gate` at its second,
/// with 2 tries and `wait` between them, if given.
fn tried(
    b: &mut NetBuilder,
    [name, from, to]: [&str; 3],
    gate: &Gate,
    wait: Option<Timing>,
) -> (TransitionId, PlaceRef<u32>) {
    let from = b.place::<u32>(from);
    let to = b.place::<u32>(to);
    b.seed(from, [1]);
    let (calls, held) = (AtomicUsize::new(0), gate.clone());
    let mut tried = b.transition(
        name,
        (TakeArc::new(from).named("token"),),
        (to.named("token"),),
        move |token: Lent<u32>| -> Result<(u32,), Refused> {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(Refused);
            }
            held.pass();
            Ok((*token,))
        },
    );
    tried.tries(2);
    if let Some(wait) = wait {
        tried.wait_between_tries(wait);
    }
    (tried.id(), to)
}

/// `Charge`, of [`tried`], from `Orders` into `Paid`.
fn charge(b: &mut NetBuilder, wait: Option<Timing>) -> (TransitionId, PlaceRef<u32>) {
    tried(b, ["Charge", "Orders", "Paid"], &Gate::opened(), wait)
}

/// A firing between tries whose next try is due as a sequential run
/// starts, on a clock that stands still: `Charge` was fired before the
/// run, its first try failed, and the clock was advanced to its next. The
/// run that goes on until stopped launches the try and lands it, as the
/// run to its end does. It used to leave the try to its fire, which
/// launched it and did not wait for it, and nothing told the run of its
/// return: the run waited for good.
#[test]
fn a_run_until_stopped_launches_a_try_due_as_a_run_to_its_end_does() {
    let due = || {
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(eight()));
        let (charge, paid) = charge(&mut b, None);
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        net.fire(charge).unwrap().unwrap();
        returns.next();
        net.catch_up().unwrap();
        net.clear_wake_on_return();
        assert_eq!(net.firings_between_tries().len(), 1, "its first try failed");
        assert_eq!(net.advance().unwrap(), eight() + Duration::from_secs(1));
        net.record_events(true);
        (net, paid)
    };
    let ((net, paid), (again, _)) = (due(), due());
    let [ended, stopped] =
        to_its_end_and_until_stopped(net, again, move |net| net.count(paid.id()) == 1);
    assert_eq!(
        ended.lives,
        [
            format!(
                "TransitionId(0) try 2 of 1 launched at {:?}",
                eight() + Duration::from_secs(1)
            ),
            "TransitionId(0) landed 1".to_owned(),
        ]
    );
    assert_eq!(stopped, ended);
}

/// A firing between tries in a net inside, whose wait between tries is
/// nothing: the run's fire goes into `Tills`, whose nets fire first, and
/// launches and lands `Charge`'s first try there, which fails. The run that
/// goes on until stopped launches the next try in that net and lands it,
/// as the run to its end does. It used to leave the try to its fire, which
/// launches no try inside: the try was never launched.
#[test]
fn a_run_until_stopped_launches_a_try_due_inside_as_a_run_to_its_end_does() {
    let tills = || {
        let mut inner = NetBuilder::new();
        charge(&mut inner, Some(Timing::after(Duration::ZERO)));
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(eight()));
        let tills = b.place_nested::<Net>("Tills");
        b.seed(tills, [inner.build().unwrap()]);
        let mut net = b.build().unwrap();
        net.record_events(true);
        (net, tills)
    };
    let paid_inside = |net: &Net, tills: PlaceRef<Net>| -> usize {
        net.tokens(tills.id())
            .flat_map(|(token, _)| net.nested(tills.id(), token).unwrap_or_default())
            .map(|(_, till)| till.count(till.place_named("Paid").unwrap()))
            .sum()
    };
    let ((net, tills), (again, _)) = (tills(), tills());
    let [ended, stopped] =
        to_its_end_and_until_stopped(net, again, move |net| paid_inside(net, tills) == 1);
    let at = eight();
    assert_eq!(
        ended.lives,
        [
            "in PlaceId(0): TransitionId(0) launched 1".to_owned(),
            format!("in PlaceId(0): TransitionId(0) try 1 of 1 failed, next at {at:?}"),
            format!("in PlaceId(0): TransitionId(0) try 2 of 1 launched at {at:?}"),
            "in PlaceId(0): TransitionId(0) landed 1".to_owned(),
        ]
    );
    assert_eq!(
        ended.marking,
        ["Tills 1", "Tills: Orders 0", "Tills: Paid 1"]
    );
    assert_eq!(stopped, ended);
}

/// A try launched by the fire of a sequential run and not waited for: on a
/// clock that moves, `Audit`'s first try failed before the run; the run
/// fires `Charge`, whose first try fails, and the clock is moved then to
/// the next try of both, so that the fire's wait for `Charge` launches
/// `Audit`'s try as well as `Charge`'s. `Audit`'s holds its function until
/// `Charge` has landed: in the run to its end as it lands, in the run that
/// goes on until stopped once a round after the fire has found nothing to
/// fire. That run lands `Audit`'s try as the run to its end does. It used
/// not to keep what its fire launched, and nothing told it of the try's
/// return: it waited for good.
#[test]
fn a_run_until_stopped_lands_a_try_its_fire_launched_as_a_run_to_its_end_does() {
    let audit_and_charge = |open_as_charge_lands: bool| {
        let (hand, gate) = (hand_moved(), Gate::new());
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let (audit, audited) = tried(&mut b, ["Audit", "Audits", "Audited"], &gate, None);
        let (charge, paid) = charge(&mut b, None);
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        net.fire(audit).unwrap().unwrap();
        returns.next();
        net.catch_up().unwrap();
        net.clear_wake_on_return();
        assert_eq!(
            net.firings_between_tries().len(),
            1,
            "Audit's first try failed"
        );
        let opens = gate.clone();
        net.observe(move |event, _, _| match event {
            Event::TryFailed { transition, .. } if *transition == charge => {
                hand.move_on(Duration::from_secs(1));
            }
            Event::Landed { transition, .. } if *transition == charge && open_as_charge_lands => {
                opens.open();
            }
            _ => {}
        });
        net.record_events(true);
        (net, gate, audited, paid)
    };
    let (net, ..) = audit_and_charge(true);
    let (again, gate, audited, paid) = audit_and_charge(false);
    let mut found = 0;
    let [ended, stopped] = to_its_end_and_until_stopped(net, again, move |net| {
        if net.count(paid.id()) == 1 {
            found += 1;
            if found == 2 {
                gate.open();
            }
        }
        net.count(paid.id()) == 1 && net.count(audited.id()) == 1
    });
    let next = eight() + Duration::from_secs(1);
    assert_eq!(
        ended.lives,
        [
            "TransitionId(1) launched 2".to_owned(),
            format!("TransitionId(1) try 1 of 2 failed, next at {next:?}"),
            format!("TransitionId(0) try 2 of 1 launched at {next:?}"),
            format!("TransitionId(1) try 2 of 2 launched at {next:?}"),
            "TransitionId(1) landed 2".to_owned(),
            "TransitionId(0) landed 1".to_owned(),
        ]
    );
    assert_eq!(stopped, ended);
}

/// `Charge`, of [`tried`], its second call held at `gate`, fired before the
/// run, its first try failed and the clock that stands still advanced to
/// its next; and `Pack`, inline, which packs the one box. With `Paid` and
/// `Packed`.
fn charge_due_and_pack(gate: &Gate) -> (Net, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(eight()));
    let (charge, paid) = tried(&mut b, ["Charge", "Orders", "Paid"], gate, None);
    let boxes = b.place::<u32>("Boxes");
    let packed = b.place::<u32>("Packed");
    b.seed(boxes, [3]);
    b.transition(
        "Pack",
        (TakeArc::new(boxes).named("box"),),
        (packed.named("packed").passing_on("box"),),
        |packing: Lent<u32>| (packing.pass_on(),),
    )
    .inline();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    net.fire(charge).unwrap().unwrap();
    returns.next();
    net.catch_up().unwrap();
    net.clear_wake_on_return();
    assert_eq!(net.firings_between_tries().len(), 1, "its first try failed");
    assert_eq!(net.advance().unwrap(), eight() + Duration::from_secs(1));
    net.record_events(true);
    (net, paid, packed)
}

/// A sequential run lands a try it launched before it chooses anything
/// new, each firing complete before the next begins, as the Python
/// library's does: `Charge`'s try is due as the run starts, and `Pack`
/// launches only once it has landed. The try's function is let through in
/// the run to its end once it has begun, and in the run until stopped by
/// `each_round` once the round after the one that launched the try is
/// over. Both runs used to fire `Pack` in that round, the try in flight.
#[test]
fn a_sequential_run_lands_a_try_it_launched_before_it_chooses_anew() {
    let (gate, again_gate) = (Gate::new(), Gate::new());
    let (net, ..) = charge_due_and_pack(&gate);
    let (again, paid, packed) = charge_due_and_pack(&again_gate);
    let opener = thread::spawn(move || {
        gate.arrivals(1);
        gate.open();
    });
    // Called as the run starts and after each round.
    let mut calls = 0;
    let [ended, stopped] = to_its_end_and_until_stopped(net, again, move |net| {
        calls += 1;
        if calls == 3 {
            again_gate.open();
        }
        net.count(paid.id()) == 1 && net.count(packed.id()) == 1
    });
    opener
        .join()
        .expect("the gate opens once the try has begun");
    let lives = [
        format!(
            "TransitionId(0) try 2 of 1 launched at {:?}",
            eight() + Duration::from_secs(1)
        ),
        "TransitionId(0) landed 1".to_owned(),
        "TransitionId(1) launched 2".to_owned(),
        "TransitionId(1) landed 2".to_owned(),
    ];
    assert_eq!(
        [&ended.lives[..], &stopped.lives[..]],
        [&lives[..], &lives[..]],
        "the run to its end, then the run until stopped"
    );
    assert_eq!(stopped, ended);
}

/// `Charge`, from `Orders` into `Paid`, its function on a thread passing
/// `gate`, and `Pack`, inline, which packs the one box; events recorded.
fn charge_and_pack(gate: &Gate) -> (Net, TransitionId, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    let boxes = b.place::<u32>("Boxes");
    let packed = b.place::<u32>("Packed");
    b.seed(orders, [1]);
    b.seed(boxes, [3]);
    let held = gate.clone();
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid").passing_on("order"),),
            move |order: Lent<u32>| {
                held.pass();
                (order.pass_on(),)
            },
        )
        .id();
    b.transition(
        "Pack",
        (TakeArc::new(boxes).named("box"),),
        (packed.named("packed").passing_on("box"),),
        |packing: Lent<u32>| (packing.pass_on(),),
    )
    .inline();
    let mut net = b.build().unwrap();
    net.record_events(true);
    (net, charge, paid, packed)
}

/// A sequential run chooses nothing while a firing of its net is in
/// flight, whoever launched it, as the Python library's run does: `Charge`,
/// fired by the program before the run, holds `Pack` back until it has
/// landed. Its function is let through in the run to its end once it has
/// begun, and in the run until stopped by `each_round` once the run's first
/// round is over. Both runs used to fire `Pack` beside it.
#[test]
fn a_sequential_run_lands_a_firing_it_took_over_before_it_chooses_anew() {
    let (gate, again_gate) = (Gate::new(), Gate::new());
    let (mut net, charge, ..) = charge_and_pack(&gate);
    let (mut again, charge_again, paid, packed) = charge_and_pack(&again_gate);
    net.fire(charge).unwrap().expect("named");
    again.fire(charge_again).unwrap().expect("named");
    let opener = thread::spawn(move || {
        gate.arrivals(1);
        gate.open();
    });
    // Called as the run starts and after each round.
    let mut calls = 0;
    let [ended, stopped] = to_its_end_and_until_stopped(net, again, move |net| {
        calls += 1;
        if calls == 2 {
            again_gate.open();
        }
        net.count(paid.id()) == 1 && net.count(packed.id()) == 1
    });
    opener
        .join()
        .expect("the gate opens once the function has begun");
    let lives = [
        "TransitionId(0) launched 1",
        "TransitionId(0) landed 1",
        "TransitionId(1) launched 2",
        "TransitionId(1) landed 2",
    ];
    assert_eq!(
        [&ended.lives[..], &stopped.lives[..]],
        [&lives[..], &lives[..]],
        "the run to its end, then the run until stopped"
    );
    assert_eq!(stopped, ended);
}

/// A sequential run until stopped chooses nothing while a firing its
/// `each_round` launched is in flight: `Pack` launches only once `Charge`,
/// which `each_round` fired as the run started and lets through once the
/// run's first round is over, has landed. The run used to fire `Pack` in
/// that round.
#[test]
fn a_sequential_run_lands_a_firing_its_each_round_launched_before_it_chooses_anew() {
    let gate = Gate::new();
    let (mut net, charge, paid, packed) = charge_and_pack(&gate);
    let mut calls = 0;
    let (run, mut net) = within_patience("the run until stopped", move || {
        let bell = RunSignal::new();
        let run = drivers::run_indefinitely(&mut net, Mode::Sequential, None, &bell, |net| {
            calls += 1;
            match calls {
                1 => {
                    net.fire(charge).unwrap().expect("named");
                }
                2 => gate.open(),
                _ => {}
            }
            if net.count(paid.id()) == 1 && net.count(packed.id()) == 1 {
                bell.stop();
            }
        });
        (run, net)
    });
    let stopped = run.expect("the run until stopped goes well");
    assert_eq!(
        Left::of(&mut net, stopped.counts).lives,
        [
            "TransitionId(0) launched 1",
            "TransitionId(0) landed 1",
            "TransitionId(1) launched 2",
            "TransitionId(1) landed 2",
        ]
    );
}

/// A firing left reserved by a sequential run's fire: `Approve` waits for
/// its launch, and the run reserves it and goes on to fire `Pack`. The run
/// that goes on until stopped leaves it reserved as the run to its end
/// does.
#[test]
fn a_run_until_stopped_leaves_a_firing_reserved_as_a_run_to_its_end_does() {
    let approve_and_pack = || {
        let mut b = NetBuilder::new();
        let orders = b.place::<u32>("Orders");
        let approved = b.place::<u32>("Approved");
        let boxes = b.place::<u32>("Boxes");
        let packed = b.place::<u32>("Packed");
        b.seed(orders, [1, 2]);
        b.seed(boxes, [3]);
        b.transition(
            "Approve",
            (TakeArc::new(orders).named("order"),),
            (approved.named("approved").passing_on("order"),),
            |order: Lent<u32>| (order.pass_on(),),
        )
        .waits_for_launch();
        b.transition(
            "Pack",
            (TakeArc::new(boxes).named("box"),),
            (packed.named("packed").passing_on("box"),),
            |packing: Lent<u32>| (packing.pass_on(),),
        );
        let mut net = b.build().unwrap();
        net.record_events(true);
        (net, packed)
    };
    let ((net, packed), (again, _)) = (approve_and_pack(), approve_and_pack());
    let [ended, stopped] =
        to_its_end_and_until_stopped(net, again, move |net| net.count(packed.id()) == 1);
    assert_eq!(
        ended.lives,
        [
            "TransitionId(0) reserved 1",
            "TransitionId(1) launched 2",
            "TransitionId(1) landed 2"
        ]
    );
    assert_eq!(
        ended.marking,
        ["Orders 1", "Approved 0", "Boxes 0", "Packed 1"]
    );
    assert_eq!(stopped, ended);
}

// ----- what is in flight when a run starts -----------------------------------

/// A concurrent run of two threads: one for a transition function
/// held in flight, one for the function that lets it go.
fn two_threads() -> Mode {
    Mode::ConcurrentWith {
        threads: NonZeroUsize::new(2).expect("two"),
    }
}

/// A net with a firing to have in flight when a run starts: `Double`
/// doubles each token of `Inbox` into `Out`, its transition function
/// opening `gate`; `Wait` passes each token of `Waiting` on to `Out`, its
/// function held at `gate`; and `Fail` refuses each token of `Bad`, a port.
struct Started {
    net: Net,
    inbox: PlaceRef<u32>,
    out: PlaceRef<u32>,
    bad: PlaceRef<u32>,
    wait: TransitionId,
    fail: TransitionId,
}

fn started(inbox: &[u32], waiting: &[u32], bad: &[u32], gate: &Gate) -> Started {
    let mut b = NetBuilder::new();
    let inbox_place = b.place::<u32>("Inbox");
    let waiting_place = b.place::<u32>("Waiting");
    let bad_place = b.place::<u32>("Bad");
    let out = b.place::<u32>("Out");
    b.port(bad_place);
    b.seed(inbox_place, inbox.iter().copied());
    b.seed(waiting_place, waiting.iter().copied());
    b.seed(bad_place, bad.iter().copied());
    let opens = gate.clone();
    b.transition(
        "Double",
        (TakeArc::new(inbox_place).named("inbox"),),
        (out.named("out"),),
        move |n: Lent<u32>| {
            opens.open();
            (*n * 2,)
        },
    );
    let held = gate.clone();
    let wait = b
        .transition(
            "Wait",
            (TakeArc::new(waiting_place).named("waiting"),),
            (out.named("out").passing_on("waiting"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .id();
    let fail = b
        .transition(
            "Fail",
            (TakeArc::new(bad_place).named("bad"),),
            (out.named("out"),),
            |_: Lent<u32>| -> Result<(u32,), Refused> { Err(Refused) },
        )
        .id();
    Started {
        net: b.build().expect("three transitions"),
        inbox: inbox_place,
        out,
        bad: bad_place,
        wait,
        fail,
    }
}

/// A firing in flight when `run` starts, its transition function held until
/// the run's own `Double` lets it go, is the run's to land: it lands within
/// the run, and counts there as landed and not as launched, while the net
/// counts it launched where it was. A sequential run chooses nothing while
/// it is in flight, so there the test lets it go once it has begun.
#[test]
fn a_firing_in_flight_as_a_run_starts_lands_in_it_and_counts_as_landed() {
    for mode in [Mode::Sequential, two_threads()] {
        let gate = Gate::new();
        let mut s = started(&[1, 2], &[5], &[], &gate);
        let before = s.net.fire(s.wait).expect("enabled").expect("named");
        let opener = (mode == Mode::Sequential).then(|| {
            let gate = gate.clone();
            thread::spawn(move || {
                gate.arrivals(1);
                gate.open();
            })
        });

        let summary = drivers::run(&mut s.net, mode, Limits::default()).expect("nothing fails");
        if let Some(opener) = opener {
            opener.join().expect("the gate opens once Wait has begun");
        }
        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(
            summary.counts,
            Counts {
                reserved: 2,
                launched: 2,
                landed: 3,
                failed: 0
            },
            "{mode:?}: the two Doubles it launched, and Wait, which it landed"
        );
        assert!(
            before.outcome().is_some_and(Outcome::landed),
            "{mode:?}: landed within the run"
        );
        assert_eq!(
            s.net.counts(),
            Counts {
                reserved: 3,
                launched: 3,
                landed: 3,
                failed: 0
            },
            "{mode:?}: the net counts Wait as launched before the run"
        );
        assert_eq!(sorted(&s.net, s.out.id()), [2, 4, 5], "{mode:?}");
    }
}

/// A firing in flight when `run` starts that fails stops the run as a
/// failure of its own does: its result, waiting with the net as the run
/// starts, fails in the run's first landing, and the run returns the
/// failure, counted as failed and not as launched.
#[test]
fn a_firing_in_flight_as_a_run_starts_that_fails_stops_the_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let gate = Gate::new();
        let mut s = started(&[1, 2, 3], &[], &[7], &gate);
        let returns = Returns::of(&mut s.net);
        let failing = s.net.fire(s.fail).expect("enabled").expect("named");
        returns.next();

        let ran = drivers::run(&mut s.net, mode, Limits::default());
        let Err(DriverError::FiringFailed { summary, error }) = ran else {
            panic!("{mode:?}: Fail's failure stops the run, not {ran:?}");
        };
        assert_eq!(
            (error.transition, error.firing),
            (s.fail, failing.id()),
            "{mode:?}: the failure of the firing in flight as the run started"
        );
        assert_eq!(summary.counts.failed, 1, "{mode:?}: Fail's");
        assert_eq!(
            summary.counts.launched, summary.counts.landed,
            "{mode:?}: what the run launched landed, and Fail is not among it"
        );
        assert!(
            failing.outcome().and_then(Outcome::failure).is_some(),
            "{mode:?}"
        );
        assert!(
            s.net.count(s.inbox.id()) > 0,
            "{mode:?}: the run stopped before it had doubled every token"
        );
        assert!(s.net.in_flight().is_empty(), "{mode:?}");
    }
}

/// [`a_firing_in_flight_as_a_run_starts_lands_in_it_and_counts_as_landed`]
/// for `run_indefinitely`: `each_round` lets `Wait`'s transition function
/// go, and stops the run once it has ended.
#[test]
fn run_indefinitely_lands_and_counts_a_firing_in_flight_as_it_starts() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let gate = Gate::new();
        let mut s = started(&[], &[5], &[], &gate);
        let before = s.net.fire(s.wait).expect("enabled").expect("named");
        let watched = before.clone();
        let signal = RunSignal::new();

        let summary = drivers::run_indefinitely(&mut s.net, mode, None, &signal, |_| {
            gate.open();
            if watched.outcome().is_some() {
                signal.stop();
            }
        })
        .expect("nothing fails");
        assert_eq!(
            summary.counts,
            Counts {
                reserved: 0,
                launched: 0,
                landed: 1,
                failed: 0
            },
            "{mode:?}: Wait, landed by the run and launched before it"
        );
        assert!(before.outcome().is_some_and(Outcome::landed), "{mode:?}");
        assert_eq!(s.net.count(s.out.id()), 1, "{mode:?}");
    }
}

/// [`a_firing_in_flight_as_a_run_starts_that_fails_stops_the_run`] for
/// `run_indefinitely`. `each_round` stops the run once `Fail` has ended,
/// which a run that let the failure pass would return from with no error.
#[test]
fn run_indefinitely_stops_on_the_failure_of_a_firing_in_flight_as_it_starts() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let gate = Gate::new();
        let mut s = started(&[], &[], &[7], &gate);
        let returns = Returns::of(&mut s.net);
        let failing = s.net.fire(s.fail).expect("enabled").expect("named");
        returns.next();
        let watched = failing.clone();
        let signal = RunSignal::new();

        let ran = drivers::run_indefinitely(&mut s.net, mode, None, &signal, |_| {
            if watched.outcome().is_some() {
                signal.stop();
            }
        });
        let Err(DriverError::FiringFailed { summary, error }) = ran else {
            panic!("{mode:?}: Fail's failure stops the run, not {ran:?}");
        };
        assert_eq!(
            (error.transition, error.firing),
            (s.fail, failing.id()),
            "{mode:?}: the failure of the firing in flight as the run started"
        );
        assert_eq!(
            summary.counts,
            Counts {
                reserved: 0,
                launched: 0,
                landed: 0,
                failed: 1
            },
            "{mode:?}: Fail, failed in the run and launched before it"
        );
        assert_eq!(s.net.count(s.bad.id()), 1, "{mode:?}: its token back");
    }
}

// ----- what `each_round` launches ------------------------------------------

/// A bell tower: `Ring` takes a pull of `Rope`, a port, into a peal in
/// `Peals`, its transition function held at `gate`, and fails when the bell
/// is `cracked`; `Toll` takes each hour of `Hours` into a peal, its
/// function opening `gate`.
struct Tower {
    net: Net,
    rope: PlaceRef<u32>,
    peals: PlaceRef<u32>,
    ring: TransitionId,
}

fn tower(hours: &[u32], cracked: bool, gate: &Gate) -> Tower {
    tower_with(hours, cracked, gate, false)
}

/// [`tower`], `Ring`'s transition function `inline` or on a thread.
fn tower_with(hours: &[u32], cracked: bool, gate: &Gate, inline: bool) -> Tower {
    let mut b = NetBuilder::new();
    let rope = b.place::<u32>("Rope");
    let hours_place = b.place::<u32>("Hours");
    let peals = b.place::<u32>("Peals");
    b.port(rope);
    b.seed(hours_place, hours.iter().copied());
    let held = gate.clone();
    let mut ring = b.transition(
        "Ring",
        (TakeArc::new(rope).named("pull"),),
        (peals.named("peal"),),
        move |pull: Lent<u32>| -> Result<(u32,), Refused> {
            held.pass();
            if cracked { Err(Refused) } else { Ok((*pull,)) }
        },
    );
    if inline {
        ring.inline();
    }
    let ring = ring.id();
    let opens = gate.clone();
    b.transition(
        "Toll",
        (TakeArc::new(hours_place).named("hour"),),
        (peals.named("peal"),),
        move |hour: Lent<u32>| {
            opens.open();
            (*hour,)
        },
    );
    Tower {
        net: b.build().expect("two transitions"),
        rope,
        peals,
        ring,
    }
}

/// The bell tower under a run that goes on until stopped: `each_round`
/// rings the bell, which is cracked. A firing `each_round` launches and
/// leaves in flight is the run's to land, and its failure stops the run as
/// a failure of the run's own does: the run returns `FiringFailed` with it,
/// and the program still has the firing's own outcome. `Ring` is switched
/// off once `each_round` has fired it, so the run never fires it itself,
/// the pull its failure puts back included; `each_round` stops the run once
/// the firing has ended, which a run that let the failure pass would
/// return from with no error.
#[test]
fn a_firing_each_round_launches_that_fails_stops_the_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let t = tower(&[], true, &Gate::opened());
        let (mut net, rope, ring) = (t.net, t.rope, t.ring);
        let signal = RunSignal::new();
        let mut rung: Option<Firing> = None;

        let ran = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| match &rung {
            None => {
                net.put(rope, 7);
                rung = net.fire(ring).expect("Rope has a pull");
                net.switch_off(ring).expect("a transition of this net");
            }
            Some(firing) if firing.outcome().is_some() => signal.stop(),
            Some(_) => {}
        });
        let Err(DriverError::FiringFailed { summary, error }) = ran else {
            panic!("{mode:?}: Ring's failure stops the run, not {ran:?}");
        };
        let rung = rung.expect("each_round rang the bell");
        assert_eq!(
            (error.transition, error.firing),
            (ring, rung.id()),
            "{mode:?}: the failure of the firing each_round launched"
        );
        assert_eq!(
            summary.counts,
            Counts {
                reserved: 1,
                launched: 1,
                landed: 0,
                failed: 1
            },
            "{mode:?}: made by each_round, its failure landed by the run"
        );
        assert!(
            rung.outcome().and_then(Outcome::failure).is_some(),
            "{mode:?}: the program has the firing's own outcome"
        );
        assert_eq!(net.count(rope.id()), 1, "{mode:?}: its pull back");
        assert!(net.in_flight().is_empty(), "{mode:?}");
    }
}

/// A firing `each_round` launches that lands stops nothing: the run lands
/// it and goes on, here to ring the bell itself once `each_round` has
/// switched `Ring` back on with a second pull, and ends when `each_round`
/// stops it.
#[test]
fn a_firing_each_round_launches_that_lands_does_not_stop_the_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let t = tower(&[], false, &Gate::opened());
        let (mut net, rope, peals, ring) = (t.net, t.rope, t.peals, t.ring);
        let signal = RunSignal::new();
        let mut rung: Option<Firing> = None;
        let mut again = false;

        let summary = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
            let Some(firing) = &rung else {
                net.put(rope, 1);
                rung = net.fire(ring).expect("Rope has a pull");
                net.switch_off(ring).expect("a transition of this net");
                return;
            };
            if firing.outcome().is_none() {
                return;
            }
            if !again {
                again = true;
                net.put(rope, 2);
                net.switch_on(ring).expect("a transition of this net");
            } else if net.count(peals.id()) == 2 {
                signal.stop();
            }
        })
        .expect("a firing that lands stops nothing");
        assert!(
            rung.expect("each_round rang the bell")
                .outcome()
                .is_some_and(Outcome::landed),
            "{mode:?}: landed by the run"
        );
        assert_eq!(
            summary.counts,
            Counts {
                reserved: 2,
                launched: 2,
                landed: 2,
                failed: 0
            },
            "{mode:?}: each_round's Ring, and the run's own after it"
        );
        assert_eq!(values::<u32>(&net, peals.id()), [1, 2], "{mode:?}");
    }
}

/// The summary of a run stopped by the failure of a firing `each_round`
/// launched counts everything that happened until the stop, whoever made
/// it: the run's own `Toll`, launched and landed, and `each_round`'s
/// `Ring`, reserved, launched and failed. `Ring`'s transition function is
/// held until `Toll`'s lets it go, so in either mode `Toll` has launched
/// before `Ring` fails. A sequential run chooses nothing while `Ring` is in
/// flight, so there `each_round` rings once `Toll` has landed.
#[test]
fn a_stop_on_a_firing_each_round_launched_counts_all_until_then() {
    for mode in [Mode::Sequential, two_threads()] {
        let gate = Gate::new();
        let t = tower(&[12], true, &gate);
        let (mut net, rope, peals, ring) = (t.net, t.rope, t.peals, t.ring);
        let signal = RunSignal::new();
        let mut rung: Option<Firing> = None;

        let ran = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| match &rung {
            None if mode == Mode::Sequential && net.count(peals.id()) == 0 => {}
            None => {
                net.put(rope, 7);
                let two = Launch {
                    threads: NonZeroUsize::new(2),
                    wait: false,
                };
                rung = net.fire_with(ring, two).expect("Rope has a pull");
                net.switch_off(ring).expect("a transition of this net");
            }
            Some(firing) if firing.outcome().is_some() => signal.stop(),
            Some(_) => {}
        });
        let Err(DriverError::FiringFailed { summary, error }) = ran else {
            panic!("{mode:?}: Ring's failure stops the run, not {ran:?}");
        };
        assert_eq!(error.transition, ring, "{mode:?}");
        assert_eq!(
            summary.counts,
            Counts {
                reserved: 2,
                launched: 2,
                landed: 1,
                failed: 1
            },
            "{mode:?}: Toll launched and landed by the run, Ring by each_round and failed"
        );
        assert_eq!(
            values::<u32>(&net, peals.id()),
            [12],
            "{mode:?}: Toll's peal"
        );
        assert_eq!(net.count(rope.id()), 1, "{mode:?}: Ring's pull back");
    }
}

/// How `firing` failed, if it did.
fn failure_kind(firing: &Firing) -> Option<FailureKind> {
    firing
        .outcome()
        .and_then(Outcome::failure)
        .map(|failed| failed.kind)
}

/// How `each_round` ends a firing it launches within the same call.
#[derive(Debug, Clone, Copy)]
enum EndedBy {
    /// Launched waited for.
    Waited,
    /// Launched, then waited for.
    Wait,
    /// Launched, then caught up once its transition function has returned.
    CatchUp,
    /// Launched inline, so landed inside the fire.
    Inline,
}

/// A failure ends the run whoever lands the firing: here `each_round`
/// rings the cracked bell and ends the firing within the same call, by a
/// launch waited for, a wait, a catch-up or an inline transition function.
/// The run ends with that failure before it launches anything, so the hour
/// is never tolled; the program still has the firing's own outcome.
#[test]
fn a_firing_each_round_ends_itself_that_fails_ends_the_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for by in [
            EndedBy::Waited,
            EndedBy::Wait,
            EndedBy::CatchUp,
            EndedBy::Inline,
        ] {
            let inline = matches!(by, EndedBy::Inline);
            let t = tower_with(&[12], true, &Gate::opened(), inline);
            let (mut net, rope, peals, ring) = (t.net, t.rope, t.peals, t.ring);
            let returns = Returns::of(&mut net);
            let signal = RunSignal::new();
            let mut rung: Option<Firing> = None;

            let ran = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
                // Called again only by a run that let the failure pass.
                if rung.is_some() {
                    signal.stop();
                    return;
                }
                net.put(rope, 7);
                let firing = match by {
                    EndedBy::Waited => net.fire_with(ring, Launch::WAIT),
                    _ => net.fire(ring),
                }
                .expect("Rope has a pull")
                .expect("named");
                match by {
                    EndedBy::Wait => {
                        net.wait(std::slice::from_ref(&firing))
                            .expect("a firing of this net");
                    }
                    EndedBy::CatchUp => {
                        returns.next();
                        assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
                    }
                    EndedBy::Waited | EndedBy::Inline => {}
                }
                assert!(
                    firing.outcome().and_then(Outcome::failure).is_some(),
                    "{mode:?}, {by:?}: ended within the call"
                );
                rung = Some(firing);
            });
            let Err(DriverError::FiringFailed { summary, error }) = ran else {
                panic!("{mode:?}, {by:?}: Ring's failure ends the run, not {ran:?}");
            };
            let rung = rung.expect("each_round rang the bell");
            assert_eq!(
                (error.transition, error.firing, error.kind),
                (ring, rung.id(), FailureKind::TransitionFunction),
                "{mode:?}, {by:?}"
            );
            assert_eq!(
                summary.counts,
                Counts {
                    reserved: 1,
                    launched: 1,
                    landed: 0,
                    failed: 1
                },
                "{mode:?}, {by:?}: Ring, made and ended by each_round, and nothing after it"
            );
            assert!(
                values::<u32>(&net, peals.id()).is_empty(),
                "{mode:?}, {by:?}: the hour never tolled"
            );
            assert_eq!(
                net.count(rope.id()),
                1,
                "{mode:?}, {by:?}: Ring's pull back"
            );
        }
    }
}

/// A net of one place, `Inbox`, holding `seed`, and `Work`, which moves a
/// number from it to `Out`, its transition function held at `gate`.
fn workshop(seed: &[u32], gate: &Gate) -> (Net, PlaceRef<u32>, PlaceRef<u32>) {
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, seed.iter().copied());
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("n"),),
        (out.named("out"),),
        move |n: Lent<u32>| {
            held.pass();
            (*n,)
        },
    );
    (b.build().unwrap(), inbox, out)
}

/// A cancel ends no run, of a firing the run launched too: here the run
/// launches `Work`, its transition function held, and `each_round` cancels
/// it, its token back in `Inbox`. The run counts the firing failed once and
/// goes on. With the function cancelled returned before the next round, the
/// run launches `Work` again on that token, and `each_round` stops the run
/// once it has landed. With the function still running, the next launch is
/// refused as every launch is while a function the engine abandoned runs
/// (rule firing 17): the run ends with `FunctionStillRunning`, not with the
/// cancel.
#[test]
fn a_cancel_of_a_firing_of_the_run_s_ends_no_run() {
    for returns_first in [true, false] {
        let gate = Gate::new();
        let (mut net, inbox, out) = workshop(&[1], &gate);
        let returns = Returns::of(&mut net);
        let signal = RunSignal::new();
        let mut cancelled = Vec::new();
        let ended = drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &signal, |net| {
            if net.count(out.id()) == 1 {
                signal.stop();
            }
            if !cancelled.is_empty() || net.firings_in_flight().is_empty() {
                return;
            }
            gate.arrivals(1);
            cancelled.extend(net.cancel_in_flight());
            if returns_first {
                gate.open();
                returns.next();
            }
        });
        gate.open();
        let [cancelled] = cancelled.as_slice() else {
            panic!("each_round cancelled the run's firing alone: {cancelled:?}");
        };
        assert_eq!(failure_kind(cancelled), Some(FailureKind::Cancelled));
        if returns_first {
            let summary = ended.expect("a cancel ends no run");
            assert_eq!(
                summary.counts,
                Counts {
                    reserved: 2,
                    launched: 2,
                    landed: 1,
                    failed: 1
                },
                "Work launched twice by the run, cancelled once and landed once"
            );
            assert_eq!(values::<u32>(&net, out.id()), [1]);
        } else {
            let Err(DriverError::FunctionStillRunning { summary, error }) = ended else {
                panic!("the next launch is refused while the function runs: {ended:?}");
            };
            assert_eq!(error.firing, cancelled.id());
            assert_eq!(
                summary.counts,
                Counts {
                    reserved: 1,
                    launched: 1,
                    landed: 0,
                    failed: 1
                },
                "the run's launch, and its failure once"
            );
            assert_eq!(net.count(inbox.id()), 1, "its token back");
        }
    }
}

/// A cancel ends no run, of a firing in flight as the run starts too: here
/// the program launches `Work` before the run, its transition function
/// held, and the run's first `each_round` cancels it and waits for its
/// function to return. The run counts the firing failed, launches `Work`
/// again on the token that came back, and `each_round` stops it once that
/// has landed.
#[test]
fn a_cancel_of_a_firing_in_flight_as_the_run_starts_ends_no_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let gate = Gate::new();
        let (mut net, _inbox, out) = workshop(&[1], &gate);
        let returns = Returns::of(&mut net);
        let work = net.transition_named("Work").unwrap();
        let before = net.fire(work).unwrap().expect("named");
        gate.arrivals(1);
        let signal = RunSignal::new();
        let summary = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
            if net.count(out.id()) == 1 {
                signal.stop();
            } else if before.outcome().is_none() {
                assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&before));
                gate.open();
                returns.next();
            }
        })
        .expect("a cancel ends no run");
        assert_eq!(
            failure_kind(&before),
            Some(FailureKind::Cancelled),
            "{mode:?}"
        );
        assert_eq!(
            summary.counts,
            Counts {
                reserved: 1,
                launched: 1,
                landed: 1,
                failed: 1
            },
            "{mode:?}: the firing in flight as it started failed, the run's own landed"
        );
        assert_eq!(values::<u32>(&net, out.id()), [1], "{mode:?}");
    }
}

/// How `each_round` cancels a reservation.
#[derive(Debug, Clone, Copy)]
enum CancelledBy {
    Call,
    Command,
    Control,
}

/// A cancel ends no run, of a reservation either: the run reserves
/// `Approve`, which waits for its launch, and `each_round` cancels the
/// reservation by a call, a command or a control's press, switches
/// `Approve` off and stops the run. The run ends with no error, the
/// reservation counted failed.
#[test]
fn a_cancel_of_a_reservation_of_the_run_s_ends_no_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for by in [
            CancelledBy::Call,
            CancelledBy::Command,
            CancelledBy::Control,
        ] {
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            b.seed(inbox, [1]);
            let approve = b
                .transition(
                    "Approve",
                    (TakeArc::new(inbox).named("n"),),
                    (),
                    |_: Lent<u32>| (),
                )
                .waits_for_launch()
                .id();
            b.control(Control::cancel("drop", "Drop", approve));
            let mut net = b.build().unwrap();
            let signal = RunSignal::new();
            let mut dropped: Option<Firing> = None;
            let summary = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
                if dropped.is_some() || net.firings_reserved().is_empty() {
                    return;
                }
                let firing = match by {
                    CancelledBy::Call => net.cancel(approve).unwrap(),
                    CancelledBy::Command => net
                        .apply(Command::cancel(approve))
                        .unwrap()
                        .expect("the firing cancelled"),
                    CancelledBy::Control => match net.press("drop", Value::None).unwrap() {
                        Pressed::Cancelled(firing) => firing,
                        other => panic!("a cancel control cancels: {other:?}"),
                    },
                };
                net.switch_off(approve).unwrap();
                dropped = Some(firing);
                signal.stop();
            })
            .expect("a cancel ends no run");
            let dropped = dropped.expect("each_round cancelled the reservation");
            assert_eq!(
                failure_kind(&dropped),
                Some(FailureKind::Cancelled),
                "{mode:?}, {by:?}"
            );
            assert_eq!(
                summary.counts,
                Counts {
                    reserved: 1,
                    launched: 0,
                    landed: 0,
                    failed: 1
                },
                "{mode:?}, {by:?}: reserved by the run, cancelled by each_round"
            );
            assert_eq!(net.count(inbox.id()), 1, "{mode:?}, {by:?}: its token back");
        }
    }
}

/// A ship: a net whose `Cargo`, a port, holds `cargo`, and whose `Unload`
/// takes from it; `Unload` fails, and waits for its launch when `reserved`.
fn ship(cargo: &[u32], reserved: bool) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let hold = b.place::<u32>("Cargo");
    b.port(hold);
    b.seed(hold, cargo.iter().copied());
    let mut unload = b.transition(
        "Unload",
        (TakeArc::new(hold).named("crate"),),
        (),
        |_: Lent<u32>| -> Result<(), Refused> { Err(Refused) },
    );
    unload.inline();
    if reserved {
        unload.waits_for_launch();
    }
    let unload = unload.id();
    (b.build().unwrap(), unload)
}

/// A net whose passive place `name` holds `inner`.
fn holding(name: &str, inner: Net) -> (Net, PlaceRef<Net>) {
    let mut b = NetBuilder::new();
    let place = b.place_nested::<Net>(name);
    b.stepping(place, Stepping::Passive);
    b.seed(place, [inner]);
    (b.build().unwrap(), place)
}

/// A breaker's yard: `Scrap` takes a ship from the passive `Yard`, holding
/// `vessel`, cancelling what is reserved in it, into `Scrap heap`.
fn breakers(vessel: Net) -> (Net, PlaceRef<Net>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    let scrap_heap = b.place::<u32>("Scrap heap");
    b.stepping(yard, Stepping::Passive);
    b.seed(yard, [vessel]);
    b.transition(
        "Scrap",
        (TakeArc::new(yard).cancels_reserved().named("ship"),),
        (scrap_heap.named("steel"),),
        |_: Lent<Net>| (1u32,),
    );
    (b.build().unwrap(), yard, scrap_heap)
}

/// A cancel an arc declares ends no run, and the run counts it failed:
/// `Scrap` takes a ship from the passive `Yard`, cancelling what is
/// reserved in it (rule nets-inside-nets 20). The program reserves `Unload`
/// in the ship before the run; the run fires `Scrap`, whose landing cancels
/// the reservation, and comes to rest with no error. So it goes with the
/// breaker's yard the run's own net, and one level inside it, in `Docks`,
/// where the run steps it first.
#[test]
fn an_arc_that_cancels_what_is_reserved_ends_no_run_and_is_counted() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for inside in [false, true] {
            let (vessel, unload) = ship(&[1], true);
            let (yard_net, yard, scrap_heap) = breakers(vessel);
            let fire_unload = |yard_net: &mut Net| {
                let (ship, _) = yard_net.tokens(yard.id()).next().unwrap();
                yard_net
                    .nested_scope(yard.id(), ship, |nets| nets[0].1.fire(unload))
                    .unwrap()
                    .unwrap()
                    .expect("named")
            };
            let (mut net, reserved, docks) = if inside {
                let mut b = NetBuilder::new();
                let docks = b.place_nested::<Net>("Docks");
                b.seed(docks, [yard_net]);
                let mut net = b.build().unwrap();
                let (token, _) = net.tokens(docks.id()).next().unwrap();
                let reserved = net
                    .nested_scope(docks.id(), token, |nets| fire_unload(nets[0].1))
                    .unwrap();
                (net, reserved, Some((docks, token)))
            } else {
                let mut yard_net = yard_net;
                let reserved = fire_unload(&mut yard_net);
                (yard_net, reserved, None)
            };
            assert!(reserved.is_reserved());
            let summary =
                drivers::run(&mut net, mode, Limits::default()).expect("a cancel ends no run");
            assert_eq!(
                failure_kind(&reserved),
                Some(FailureKind::Cancelled),
                "{mode:?}, inside {inside}"
            );
            assert!(summary.quiesced, "{mode:?}, inside {inside}");
            assert_eq!(
                summary.counts,
                Counts {
                    reserved: 1,
                    launched: 1,
                    landed: 1,
                    failed: 1
                },
                "{mode:?}, inside {inside}: Scrap, and the reservation it cancelled"
            );
            let scrapped = match docks {
                Some((docks, token)) => net.nested(docks.id(), token).unwrap()[0]
                    .1
                    .count(scrap_heap.id()),
                None => net.count(scrap_heap.id()),
            };
            assert_eq!(scrapped, 1, "{mode:?}, inside {inside}");
        }
    }
}

/// A failure in a net inside a net inside the run's ends the run, whoever
/// launched the firing: here `each_round` reaches a ship two levels down,
/// in passive places the run never steps, and fires `Unload`, which fails,
/// waited for or left in flight for the run to land. The run's error is
/// that failure, with the way down to its net.
#[test]
fn a_failure_two_levels_down_ends_the_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for waited in [true, false] {
            let (vessel, unload) = ship(&[1], false);
            let vessel_id = vessel.id();
            let (fleet, berths) = holding("Berths", vessel);
            let fleet_id = fleet.id();
            let (mut net, harbour) = holding("Harbour", fleet);
            let signal = RunSignal::new();
            let mut fired: Option<Firing> = None;
            let ran = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
                if fired.is_some() {
                    signal.stop();
                    return;
                }
                let (token, _) = net.tokens(harbour.id()).next().unwrap();
                let firing = net
                    .nested_scope(harbour.id(), token, |nets| {
                        let fleet = &mut *nets[0].1;
                        let (berth, _) = fleet.tokens(berths.id()).next().unwrap();
                        fleet.nested_scope(berths.id(), berth, |nets| {
                            let launch = if waited {
                                Launch::WAIT
                            } else {
                                Launch::default()
                            };
                            nets[0].1.fire_with(unload, launch)
                        })
                    })
                    .unwrap()
                    .unwrap()
                    .unwrap()
                    .expect("named");
                fired = Some(firing);
            });
            let Err(DriverError::FiringFailed { error, .. }) = ran else {
                panic!("{mode:?}, waited {waited}: Unload's failure ends the run, not {ran:?}");
            };
            let fired = fired.expect("each_round fired Unload");
            assert_eq!(
                (error.transition, error.firing),
                (unload, fired.id()),
                "{mode:?}, waited {waited}"
            );
            assert_eq!(
                error.nested_ids,
                [fleet_id, vessel_id],
                "{mode:?}, waited {waited}: the way down"
            );
            assert_eq!(error.path.len(), 2, "{mode:?}, waited {waited}");
        }
    }
}

/// A failure told before the run started does not end it: the program
/// rings the cracked bell, waited for, and switches `Ring` off; the run
/// that follows tolls the hour and comes to rest with no error.
#[test]
fn a_failure_before_the_run_started_does_not_end_it() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let t = tower(&[12], true, &Gate::opened());
        let (mut net, rope, peals, ring) = (t.net, t.rope, t.peals, t.ring);
        net.put(rope, 7);
        let rung = net.fire_with(ring, Launch::WAIT).unwrap().expect("named");
        assert!(failure_kind(&rung).is_some());
        net.switch_off(ring).unwrap();
        let summary = drivers::run(&mut net, mode, Limits::default())
            .expect("a failure before the run is not the run's");
        assert_eq!(
            summary.counts,
            Counts {
                reserved: 1,
                launched: 1,
                landed: 1,
                failed: 0
            },
            "{mode:?}: Toll alone"
        );
        assert_eq!(values::<u32>(&net, peals.id()), [12], "{mode:?}");
    }
}

/// The run's error is the first failure told, whoever's firing it is: here
/// the run launches `Work`, its transition function held and failing, and
/// `each_round` rings the cracked bell, inline, and catches `Work` up once
/// its function has returned, or the other way round. The run ends with
/// whichever failed first, and counts both.
#[test]
fn the_first_failure_told_is_the_run_s_error() {
    for ring_first in [true, false] {
        let gate = Gate::new();
        let held = gate.clone();
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let rope = b.place::<u32>("Rope");
        b.port(rope);
        b.seed(inbox, [1]);
        let work = b
            .transition(
                "Work",
                (TakeArc::new(inbox).named("n"),),
                (),
                move |_: Lent<u32>| -> Result<(), Refused> {
                    held.pass();
                    Err(Refused)
                },
            )
            .id();
        let mut ring = b.transition(
            "Ring",
            (TakeArc::new(rope).named("pull"),),
            (),
            |_: Lent<u32>| -> Result<(), Refused> { Err(Refused) },
        );
        ring.inline();
        let ring = ring.id();
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let signal = RunSignal::new();
        let mut done = false;
        let ran = drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &signal, |net| {
            if done {
                signal.stop();
                return;
            }
            if net.firings_in_flight().is_empty() {
                return;
            }
            let rings = |net: &mut Net| {
                net.put(rope, 1);
                let rung = net.fire(ring).unwrap().expect("named");
                assert!(failure_kind(&rung).is_some());
            };
            if ring_first {
                rings(net);
            }
            gate.open();
            returns.next();
            assert_eq!(net.catch_up().unwrap().len(), 1, "Work, failed");
            if !ring_first {
                rings(net);
            }
            done = true;
        });
        let Err(DriverError::FiringFailed { summary, error }) = ran else {
            panic!("ring first {ring_first}: a failure ends the run, not {ran:?}");
        };
        let first = if ring_first { ring } else { work };
        assert_eq!(error.transition, first, "ring first {ring_first}");
        assert_eq!(
            summary.counts,
            Counts {
                reserved: 2,
                launched: 2,
                landed: 0,
                failed: 2
            },
            "ring first {ring_first}: Work, the run's, and Ring, each_round's"
        );
    }
}

// ----- the selector, and the shapes the API promises -----------------------

#[test]
fn a_net_without_a_selector_takes_the_default() {
    // A net has the one selector it was built with, and a decline is an
    // error.
    let (mut net, inbox, _out, double) = straight_with([1], Some(declining()));
    let Err(NetError::SelectionFailed(failed)) = net.step_one() else {
        panic!("a declining selector is an error");
    };
    assert_eq!(
        failed.why,
        SelectionFault::Declined {
            offered: vec![(double, "Double".to_owned())],
        }
    );
    assert_eq!(net.enabled(), [double], "enabled, but not chosen");
    assert_eq!(net.count(inbox.id()), 1, "no function ran");

    let (mut net, _inbox, out, double) = straight([1]);
    assert_eq!(net.step_one().expect("it fires"), Some(double));
    assert_eq!(values::<u32>(&net, out.id()), [2]);
}

#[test]
fn a_declining_selector_stops_a_whole_run_where_the_default_finishes_it() {
    let (mut net, inbox, _out, double) = straight_with([1, 2, 3], Some(declining()));

    let error = drivers::run(&mut net, Mode::Sequential, Limits::default())
        .expect_err("a declining selector is an error to this driver");
    let DriverError::SelectionFailed { summary, error } = error else {
        panic!("a choice, not {error:?}");
    };
    assert_eq!(
        error.why,
        SelectionFault::Declined {
            offered: vec![(double, "Double".to_owned())],
        }
    );
    assert!(!summary.quiesced);
    assert_eq!(summary.counts.landed, 0);
    assert_eq!(values::<u32>(&net, inbox.id()), [1, 2, 3]);

    let (mut net, _inbox, out, _double) = straight([1, 2, 3]);
    let summary =
        drivers::run(&mut net, Mode::Sequential, Limits::default()).expect("nothing fails");
    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 3);
    assert_eq!(values::<u32>(&net, out.id()), [2, 4, 6]);
}

#[test]
fn a_zero_stop_limit_launches_nothing_in_either_mode() {
    let limits = Limits {
        stop_after_n_firings: Some(0),
        ..Limits::default()
    };
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (mut net, inbox, out, _double) = straight([1, 2, 3]);

        let summary = drivers::run(&mut net, mode, limits).expect("no firing");

        assert!(
            !summary.quiesced,
            "{mode:?}: a capped call says nothing about the net's own finish line"
        );
        assert_eq!(summary.counts.landed, 0);
        assert_eq!(net.count(inbox.id()), 3, "{mode:?}: nothing was consumed");
        assert_eq!(net.count(out.id()), 0);
        assert!(net.in_flight().is_empty());
    }
}

#[test]
fn defaults_are_what_the_docs_say() {
    assert_eq!(Mode::default(), Mode::Sequential);
    assert_eq!(
        Limits::default(),
        Limits {
            stop_after_n_firings: None,
            error_after_n_firings: None,
            until: None,
        },
    );
    assert_eq!(
        RunSummary::default(),
        RunSummary {
            quiesced: false,
            counts: Counts {
                reserved: 0,
                launched: 0,
                landed: 0,
                failed: 0,
            },
            waiting: None,
            ended_because: None,
            reasons: Vec::new(),
            waits_for: Vec::new(),
        },
    );
}

#[test]
fn driver_types_travel() {
    assert_send_sync::<DriverError>();
    assert_send_sync::<RunSummary>();
    // Clone, not Copy: `waiting` holds its words.
    assert_clone_eq::<RunSummary>();
    assert_copy::<Limits>();
    assert_copy::<Mode>();
}
