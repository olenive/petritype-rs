//! The drivers: the loops that run a net rather than step it.
//!
//! A driver adds no semantics of its own (it is `fire` or `step`, and
//! `wait`, in a loop), so what these tests are about is
//! the loop's own decisions: when it stops (quiescence, a firing limit, a
//! fuse), what it does about a failed firing, and the promise that it never
//! goes home with a firing still in flight. Timing assertions are deliberately
//! loose: the concurrent mode is wall-clock ordered, so nothing here asserts
//! *which* body finished first, only that several of them overlapped.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal, RunSummary};
use petritype::{
    Counts, Does, Event, Firing, FiringId, InputToken, Lent, Net, NetBuilder, NetError, Offered,
    Outcome, PlaceId, PlaceRef, PlacedToken, ReadArc, SelectionFault, Selector, TakeArc,
    TransitionId,
};

mod support;
use support::gate::{Gate, Returns};
use support::{UNTIMED, Waiting, timeless};

/// A body's failure, erased into `petritype::FiringFailed` by the engine.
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
/// each body sleeping `body` before it answers: the shape that shows whether
/// a driver runs bodies side by side or one after another.
fn independent(width: u32, body: Duration) -> (Net, Vec<PlaceRef<u32>>, Vec<PlaceRef<u32>>) {
    let mut b = NetBuilder::new();
    let mut ins = Vec::new();
    let mut outs = Vec::new();
    for i in 0..width {
        let inbox = b.place::<u32>(format!("In{i}"));
        let out = b.place::<u32>(format!("Out{i}"));
        b.port(inbox);
        b.seed(inbox, [i]);
        b.transition(
            format!("Work{i}"),
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            move |n: Lent<u32>| {
                thread::sleep(body);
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

#[test]
fn fuse_trips_even_though_the_selector_would_decline() {
    let (mut net, _inbox, _out, double) = straight_with([1, 2, 3], Some(declining()));
    let limits = Limits {
        error_after_n_firings: Some(0),
        ..Limits::default()
    };

    let error = drivers::run(&mut net, Mode::Sequential, limits)
        .expect_err("an enabled net with a spent fuse counts as attempting");

    let DriverError::TooManyFirings { transition, .. } = error else {
        panic!("expected TooManyFirings");
    };
    assert_eq!(
        transition, double,
        "the fuse reports the first enabled transition, unasked of the selector"
    );
    assert_eq!(net.counts().landed, 0);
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
        (out.named("out"),),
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

#[test]
fn concurrent_runs_independent_bodies_side_by_side() {
    let body = Duration::from_millis(50);
    let (mut net, _ins, outs) = independent(4, body);

    // Four threads whatever the machine, so that four bodies can overlap.
    let four = Mode::ConcurrentWith {
        threads: NonZeroUsize::new(4).expect("not zero"),
    };
    let started = Instant::now();
    let summary = drivers::run(&mut net, four, Limits::default()).expect("nothing fails");
    let elapsed = started.elapsed();

    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 4);
    assert_eq!(summary.counts.failed, 0);
    assert!(net.in_flight().is_empty(), "nothing goes home in flight");
    for (i, out) in outs.iter().enumerate() {
        assert_eq!(values::<u32>(&net, out.id()), [100 + i as u32]);
    }
    assert!(
        elapsed < Duration::from_millis(150),
        "four 50 ms bodies ran side by side, not one after another: {elapsed:?}"
    );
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

/// A reading body runs on a worker beside the others (since round 7a of
/// stage 2; until then `launch` ran it on the driver's thread): `Bump`'s
/// body waits until a body of `Work` has started, which it could not do
/// had it run inside the launch sweep.
#[test]
fn concurrent_runs_reading_and_taking_bodies_side_by_side() {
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
                let heard = waited.lock().unwrap().recv_timeout(Duration::from_secs(5));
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
                tokens: vec![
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
                ],
            },
            &Event::Landed {
                firing: FiringId::new(1),
                transition: bump,
                produced: vec![PlacedToken {
                    arc: 0,
                    place: sums.id(),
                    id: sum,
                }],
            },
        ],
        "{events:?}"
    );
}

/// Several transitions launched in one sweep, exactly one of which fails
/// after a moment, the others sleeping a little longer so that the failure is
/// seen while they are still airborne.
fn one_failing_among_sleepers() -> (Net, Vec<PlaceRef<u32>>, TransitionId) {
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
        b.transition(
            format!("Work{i}"),
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            move |n: Lent<u32>| {
                thread::sleep(Duration::from_millis(40));
                (*n + 100,)
            },
        );
        outs.push(out);
    }
    let net = b.build().expect("one broken among three sleepers");
    (net, outs, broken)
}

#[test]
fn concurrent_stop_on_failure_drains_everything_first() {
    let (mut net, outs, broken) = one_failing_among_sleepers();
    // Four threads, whatever the machine, so that every body is in flight
    // when the one fails.
    let four = Mode::ConcurrentWith {
        threads: NonZeroUsize::new(4).expect("not zero"),
    };

    let error = drivers::run(&mut net, four, Limits::default()).expect_err("one body returned Err");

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
    let (mut net, ins, outs) = independent(4, Duration::from_millis(10));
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
    let (mut net, ins, _outs) = independent(3, Duration::from_millis(10));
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

/// Stops `bell` after `after`, recording the instant it did, so a test can
/// measure how long the driver took to notice.
fn stopper(
    bell: RunSignal,
    after: Duration,
) -> (thread::JoinHandle<()>, Arc<Mutex<Option<Instant>>>) {
    let set_at = Arc::new(Mutex::new(None));
    let recorder = Arc::clone(&set_at);
    let handle = thread::spawn(move || {
        thread::sleep(after);
        *recorder.lock().expect("no panic in this test") = Some(Instant::now());
        bell.stop();
    });
    (handle, set_at)
}

/// Until 2026-12-07 this ran on a tick of 10 ms; it states that as its pace,
/// a least time between the starts of two rounds, which a stop cuts short.
#[test]
fn run_indefinitely_sequential_fires_a_token_a_round_until_stopped() {
    let (mut net, inbox, out, _double) = straight([]);
    let bell = RunSignal::new();
    let pace = Duration::from_millis(10);
    let (handle, set_at) = stopper(bell.clone(), Duration::from_millis(100));
    let rounds = AtomicUsize::new(0);

    let started = Instant::now();
    let summary = drivers::run_indefinitely(&mut net, Mode::Sequential, Some(pace), &bell, |net| {
        rounds.fetch_add(1, Ordering::Relaxed);
        net.put(inbox, 1);
    })
    .expect("nothing fails");
    let returned = Instant::now();
    handle.join().expect("the stopper finished");

    let set_at = set_at.lock().expect("no panic").expect("stop was set");
    assert!(
        returned.duration_since(set_at) < Duration::from_millis(500),
        "the driver noticed the stop promptly, in the pace's wait"
    );
    assert!(summary.counts.landed > 0, "it fired while it waited");
    assert_eq!(summary.counts.failed, 0);
    let rounds = rounds.load(Ordering::Relaxed);
    assert!(rounds > 1, "each_round ran");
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

#[test]
fn run_indefinitely_concurrent_drains_before_it_returns() {
    let (mut net, ins, outs) = independent(3, Duration::from_millis(30));
    let bell = RunSignal::new();
    let (handle, _set_at) = stopper(bell.clone(), Duration::from_millis(80));
    let refilled = AtomicUsize::new(0);

    let summary = drivers::run_indefinitely(
        &mut net,
        Mode::Concurrent,
        Some(Duration::from_millis(10)),
        &bell,
        |net| {
            // Keep it busy: put a token back into the first place each
            // round, so there is something airborne when the stop arrives.
            if refilled.fetch_add(1, Ordering::Relaxed) < 6 {
                net.put(ins[0], 1);
                bell.wake();
            }
        },
    )
    .expect("nothing fails");
    handle.join().expect("the stopper finished");

    assert!(summary.counts.landed >= 3, "at least the seeded tokens");
    assert_eq!(summary.counts.failed, 0);
    assert!(
        net.in_flight().is_empty(),
        "every airborne firing was waited for and landed"
    );
    assert!(net.count(outs[0].id()) >= 1);
}

/// A run that changes nothing waits, blocked, for the bell (since
/// 2026-12-07; until then it looked again each tick): one round, and its
/// `each_round`, then nothing until the stop wakes it.
#[test]
fn run_indefinitely_waits_for_stop_on_an_idle_net() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (mut net, _inbox, _out, _double) = straight([]);
        let bell = RunSignal::new();
        let (handle, set_at) = stopper(bell.clone(), Duration::from_millis(60));
        let rounds = AtomicUsize::new(0);

        let started = Instant::now();
        let summary = drivers::run_indefinitely(&mut net, mode, None, &bell, |_net| {
            rounds.fetch_add(1, Ordering::Relaxed);
        })
        .expect("an idle net is not an error");
        let returned = Instant::now();
        handle.join().expect("the stopper finished");

        let set_at = set_at.lock().expect("no panic").expect("stop was set");
        assert!(
            returned.duration_since(started) >= Duration::from_millis(50),
            "{mode:?}: a round that changes nothing is not a finish line"
        );
        assert!(
            returned.duration_since(set_at) < Duration::from_millis(500),
            "{mode:?}: the stop woke the run"
        );
        assert_eq!(
            rounds.load(Ordering::Relaxed),
            2,
            "{mode:?}: before the first round and after it, then a wait with no look"
        );
        assert_eq!(summary.counts.landed, 0);
        assert_eq!(summary.counts.failed, 0);
        assert!(summary.quiesced, "nothing was enabled when it returned");
    }
}

/// A pace too long for the clock to end has no deadline: the run waits it
/// out until the stop, where adding a tick that long to the clock once
/// panicked. Here the body stops the bell.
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
            (out.named("out"),),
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

// ----- what is in flight when a run starts -----------------------------------

/// A net with a firing to have in flight when a run starts: `Double`
/// doubles each token of `Inbox` into `Out`, its body opening `gate`;
/// `Wait` passes each token of `Waiting` on to `Out`, its body held at
/// `gate`; and `Fail` refuses each token of `Bad`, a port.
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
            (out.named("out"),),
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

/// A firing in flight when `run` starts, its body held until the run's own
/// `Double` lets it go, is the run's to land: it lands within the run, and
/// counts there as landed and not as launched, while the net counts it
/// launched where it was.
#[test]
fn a_firing_in_flight_as_a_run_starts_lands_in_it_and_counts_as_landed() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let gate = Gate::new();
        let mut s = started(&[1, 2], &[5], &[], &gate);
        let before = s.net.fire(s.wait).expect("enabled").expect("named");

        let summary = drivers::run(&mut s.net, mode, Limits::default()).expect("nothing fails");
        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(
            summary.counts,
            Counts {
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
/// for `run_indefinitely`: `each_round` lets `Wait`'s body go, and stops
/// the run once it has ended.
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
                launched: 0,
                landed: 0,
                failed: 1
            },
            "{mode:?}: Fail, failed in the run and launched before it"
        );
        assert_eq!(s.net.count(s.bad.id()), 1, "{mode:?}: its token back");
    }
}

/// A firing `each_round` launches is the run's to land, and no more: it is
/// not counted, and its failure does not stop the run, which `each_round`
/// stops once the firing has ended. `Bad` is empty as the run starts, and
/// `Fail` is switched off once `each_round` has fired it, so the run never
/// fires `Fail` itself, the token its failure puts back included.
#[test]
fn a_firing_each_round_launches_is_not_counted_and_its_failure_does_not_stop_the_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let gate = Gate::new();
        let s = started(&[], &[], &[], &gate);
        let (mut net, bad, fail) = (s.net, s.bad, s.fail);
        let signal = RunSignal::new();
        let mut fired: Option<Firing> = None;

        let summary =
            drivers::run_indefinitely(&mut net, mode, None, &signal, |net| match &fired {
                None => {
                    net.put(bad, 7);
                    fired = net.fire(fail).expect("Bad has a token");
                    net.switch_off(fail).expect("a transition of this net");
                }
                Some(firing) if firing.outcome().is_some() => signal.stop(),
                Some(_) => {}
            })
            .expect("a failure of a firing each_round launched does not stop the run");
        assert_eq!(summary.counts, Counts::default(), "{mode:?}: not counted");
        let fired = fired.expect("each_round fired Fail");
        assert!(
            fired.outcome().and_then(Outcome::failure).is_some(),
            "{mode:?}: it failed, landed by the run"
        );
        assert_eq!(net.count(bad.id()), 1, "{mode:?}: its token back");
    }
}

// ----- the selector, and the shapes the API promises -----------------------

#[test]
fn a_net_without_a_selector_takes_the_default() {
    // Until 2026-12-07 a selector was set and cleared on the built net, and
    // one that declined fired nothing. A net has the one selector it was
    // built with, and a decline is an error.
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
    assert_eq!(net.count(inbox.id()), 1, "no body ran");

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
        },
    );
    assert_eq!(
        RunSummary::default(),
        RunSummary {
            quiesced: false,
            counts: Counts {
                launched: 0,
                landed: 0,
                failed: 0,
            },
            waiting: None,
        },
    );
}

#[test]
fn driver_types_travel() {
    assert_send_sync::<DriverError>();
    assert_send_sync::<RunSummary>();
    // Clone, not Copy, since round 7a: `waiting` holds its words.
    assert_clone_eq::<RunSummary>();
    assert_copy::<Limits>();
    assert_copy::<Mode>();
}
