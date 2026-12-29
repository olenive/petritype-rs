//! Every transition has a real-time limit: its own, its net's default, or
//! the library's five minutes; never zero, never unlimited. It counts real
//! time from a firing's launch until its transition function returns,
//! whatever happens in between, and a firing that runs out of it fails as
//! timed out, its tokens back with their ids, and a run stops. The net
//! notices a limit that has passed at its next call that launches, lands,
//! waits or cancels; a read or a write notices nothing. A result waiting to
//! be landed is not late.
//!
//! A function meant to run out of its limit waits at a gate the test opens at
//! the end, and a test that needs a function to have returned waits to hear
//! it, so that what the tests see never hangs on how long a function takes.
//! Real time passes only where a limit must be reached, while nothing
//! else can happen.

use std::thread;
use std::time::{Duration, Instant};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    BuildError, DEFAULT_REAL_TIME_LIMIT, Event, FailureKind, Firing, FiringFailed, Lent, Net,
    NetBuilder, NetError, Outcome, PlaceRef, PlacedToken, TakeArc, TimedOut, TokenId, TransitionId,
};

use crate::support;
use support::Waiting;
use support::gate::{Gate, Returns};

/// A limit a transition function is meant to keep to by far.
const AMPLE: Duration = Duration::from_secs(10);
/// A limit a transition function is meant to run out of long before it returns.
const SHORT: Duration = Duration::from_millis(30);
/// How long a late inline transition function takes, which the test cannot
/// hold at a gate since it runs on the test's own thread: twice [`SHORT`],
/// past it for sure, since the sleep starts after the launch.
const LONG: Duration = Duration::from_millis(60);

struct Work {
    net: Net,
    work: TransitionId,
    inbox: PlaceRef<u32>,
    out: PlaceRef<u32>,
}

/// `Inbox -Work-> Out` with one token, with a real-time limit of `limit`,
/// inline or not, `Work`'s transition function calling `takes` once it has
/// started.
fn work(takes: impl Fn() + Send + Sync + 'static, limit: Duration, inline: bool) -> Work {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(out);
    b.seed(inbox, [7]);
    let mut builder = b.transition(
        "Work",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        move |n: Lent<u32>| {
            takes();
            (n.pass_on(),)
        },
    );
    builder.real_time_limit(limit);
    if inline {
        builder.inline();
    }
    let work = builder.id();
    Work {
        net: b.build().expect("one transition"),
        work,
        inbox,
        out,
    }
}

/// [`work`] on a thread, its transition function held at the gate that
/// comes with it until the test opens it.
fn held(limit: Duration) -> (Work, Gate) {
    let gate = Gate::new();
    let held = gate.clone();
    (work(move || held.pass(), limit, false), gate)
}

/// [`work`], its transition function returning at once.
fn quick(limit: Duration, inline: bool) -> Work {
    work(|| {}, limit, inline)
}

/// The one token of `place`.
fn only(net: &Net, place: PlaceRef<u32>) -> TokenId {
    let ids: Vec<TokenId> = net.tokens(place.id()).map(|(id, _)| id).collect();
    assert_eq!(ids.len(), 1, "one token");
    ids[0]
}

/// The limit of a failure that is a time-out, or `None`.
fn limit_of(failed: &FiringFailed) -> Option<Duration> {
    failed.error.downcast_ref::<TimedOut>().map(|out| out.limit)
}

/// The failure of a firing that has failed.
fn failure(firing: &Firing) -> &FiringFailed {
    firing
        .outcome()
        .and_then(Outcome::failure)
        .expect("a firing that failed")
}

/// The kind and put-back tokens of the `Failed` the net logged last.
fn last_failed(net: &mut Net) -> (FailureKind, Vec<PlacedToken>) {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Failed { kind, put_back, .. } => Some((kind, put_back)),
            _ => None,
        })
        .next_back()
        .expect("a failure was logged")
}

/// Lets real time pass until a firing launched before this call, of a
/// transition whose limit is `limit`, is past it. A limit is reached only
/// by real time, and the functions tested so are held at a gate or have
/// returned meanwhile, so nothing else can happen.
fn let_limit_pass(limit: Duration) {
    thread::sleep(limit * 2);
}

/// How many nets [`returned_in_time`] builds before it gives up.
const TRIES: usize = 10;

/// [`quick`] fired on a thread, once its transition function has been heard
/// to return before its limit was up. Whether a function on another thread
/// returns within its limit is up to how busy the machine is, so a firing
/// heard too late is let go and the net built again.
fn returned_in_time(limit: Duration) -> (Work, Firing) {
    for _ in 0..TRIES {
        let mut w = quick(limit, false);
        let returns = Returns::of(&mut w.net);
        let asked = Instant::now();
        let firing = w.net.fire(w.work).unwrap().expect("named");
        returns.next();
        // The firing launched after `asked`, so its limit is up no sooner
        // than `limit` after it: a return heard before then came in time.
        if asked.elapsed() < limit {
            return (w, firing);
        }
    }
    panic!("no function returned within {limit:?} in {TRIES} tries: the machine is too busy");
}

#[test]
fn every_transition_keeps_to_its_own_limit_its_nets_or_the_librarys() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let pass = |n: Lent<u32>| (n.pass_on(),);
    b.transition(
        "Own",
        (TakeArc::new(inbox).named("inbox"),),
        (inbox.named("back").passing_on("inbox"),),
        pass,
    )
    .real_time_limit(Duration::from_millis(5));
    b.transition(
        "Default",
        (TakeArc::new(inbox).named("inbox"),),
        (inbox.named("back").passing_on("inbox"),),
        pass,
    );
    let library = b.build().unwrap();
    let limits: Vec<Duration> = library
        .transitions()
        .map(|(_, t)| t.real_time_limit)
        .collect();
    assert_eq!(limits, [Duration::from_millis(5), DEFAULT_REAL_TIME_LIMIT]);
    assert_eq!(
        DEFAULT_REAL_TIME_LIMIT,
        Duration::from_secs(300),
        "five minutes"
    );

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.real_time_limit(Duration::from_micros(500));
    b.transition(
        "Own",
        (TakeArc::new(inbox).named("inbox"),),
        (inbox.named("back").passing_on("inbox"),),
        pass,
    )
    .real_time_limit(Duration::from_millis(5));
    b.transition(
        "Default",
        (TakeArc::new(inbox).named("inbox"),),
        (inbox.named("back").passing_on("inbox"),),
        pass,
    );
    let net = b.build().unwrap();
    let limits: Vec<Duration> = net
        .topology()
        .transitions
        .iter()
        .map(|t| t.real_time_limit)
        .collect();
    assert_eq!(
        limits,
        [Duration::from_millis(5), Duration::from_micros(500)]
    );
}

/// A limit of zero, or one the clock cannot count to, is refused as the
/// net is built, the refusal naming whose limit it is and saying why.
#[test]
fn a_limit_of_zero_or_one_the_clock_cannot_count_to_is_refused_at_build() {
    let pass = |n: Lent<u32>| (n.pass_on(),);
    let why = "a limit is more than zero and finite, so that every firing ends in a known time";
    for (limit, written) in [
        (Duration::ZERO, "0ns"),
        (Duration::MAX, "18446744073709551615.999999999s"),
    ] {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        b.transition(
            "Work",
            (TakeArc::new(inbox).named("inbox"),),
            (inbox.named("back").passing_on("inbox"),),
            pass,
        )
        .real_time_limit(limit);
        let refused = b.build().err();
        assert_eq!(
            refused,
            Some(BuildError::InvalidRealTimeLimit {
                transition: Some("Work".to_owned()),
                limit,
                also: Box::default()
            })
        );
        assert_eq!(
            refused.unwrap().to_string(),
            format!("transition \"Work\" has a real-time limit of {written}: {why}")
        );

        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        b.real_time_limit(limit);
        b.transition(
            "Work",
            (TakeArc::new(inbox).named("inbox"),),
            (inbox.named("back").passing_on("inbox"),),
            pass,
        );
        let refused = b.build().err();
        assert_eq!(
            refused,
            Some(BuildError::InvalidRealTimeLimit {
                transition: None,
                limit,
                also: Box::default()
            })
        );
        assert_eq!(
            refused.unwrap().to_string(),
            format!("the net's default has a real-time limit of {written}: {why}")
        );
    }
}

/// `wait` waits for a transition function until its time is up and no
/// longer, the function held at its gate meanwhile: the firing fails as
/// timed out, its token back with its id, counted as failed.
#[test]
fn a_firing_past_its_limit_fails_timed_out_with_its_tokens_back() {
    let (mut w, gate) = held(SHORT);
    w.net.record_events(true);
    let token = only(&w.net, w.inbox);
    let firing = w.net.fire(w.work).unwrap().expect("named");
    let outcomes = w.net.wait(std::slice::from_ref(&firing)).unwrap();
    let failed = outcomes[0].failure().expect("out of time");
    assert_eq!(failed.transition, w.work);
    assert_eq!(failed.kind, FailureKind::TimedOut);
    assert_eq!(limit_of(failed), Some(SHORT));
    let (kind, put_back) = last_failed(&mut w.net);
    assert_eq!(kind, FailureKind::TimedOut);
    assert_eq!(
        put_back,
        [PlacedToken {
            arc: 0,
            place: w.inbox.id(),
            id: token
        }]
    );
    assert_eq!(only(&w.net, w.inbox), token, "back, with its id");
    assert_eq!(w.net.counts().failed, 1);
    assert_eq!(w.net.count(w.out.id()), 0);
    gate.open();

    // A `fire` that waits does the same.
    let (mut w, gate) = held(SHORT);
    let error = w.net.fire_and_wait(w.work).expect_err("out of time");
    assert!(matches!(&error, NetError::FiringFailed(failed) if limit_of(failed) == Some(SHORT)));
    gate.open();
}

/// An inline transition function runs within the launch and is waited for,
/// however long it takes, and checked when it returns: a late result is
/// refused, and nothing is left running. The late function takes real time
/// on the test's own thread, where nothing else runs while it does.
#[test]
fn an_inline_transition_function_is_checked_when_it_returns() {
    let mut w = work(|| thread::sleep(LONG), SHORT, true);
    w.net.record_events(true);
    let firing = w.net.fire(w.work).unwrap().expect("named");
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TimedOut, "ended within the fire");
    assert_eq!(limit_of(failed), Some(SHORT));
    assert_eq!(
        failed.error.to_string(),
        "firing 1 of transition \"Work\" ran out of its real_time_limit of 0.03 s: \
         it ended late, and its result is refused"
    );
    assert_eq!(last_failed(&mut w.net).0, FailureKind::TimedOut);
    assert!(w.net.abandoned().is_empty(), "it returned");
    assert_eq!(w.net.count(w.inbox.id()), 1);

    let mut w = quick(AMPLE, true);
    let firing = w.net.fire(w.work).unwrap().expect("named");
    assert!(firing.outcome().is_some_and(Outcome::landed), "in time");
    assert_eq!(w.net.count(w.out.id()), 1);
}

/// What a run that took over a firing out of time ends with: that firing's
/// time-out, counted as its failure and nothing else.
fn stopped_by_time_out(ran: &Result<drivers::RunSummary, DriverError>) {
    let Err(DriverError::FiringFailed { summary, error }) = ran else {
        panic!("the time-out stops the run: {ran:?}");
    };
    assert_eq!(
        (error.kind, limit_of(error)),
        (FailureKind::TimedOut, Some(SHORT))
    );
    assert_eq!(
        (
            summary.counts.launched,
            summary.counts.landed,
            summary.counts.failed
        ),
        (0, 0, 1)
    );
}

/// A firing whose time is up while its transition function runs on is
/// noticed at the net's next call that launches, lands, waits or cancels,
/// and fails there as timed out, its token back; a read notices nothing,
/// and a write nothing either (`a_write_notices_nothing.rs`). Its function
/// is abandoned, and the result it brings back late is refused. Of the
/// calls that launch, a fire and a step notice it before they refuse to
/// launch while that function runs; a run, whose firing it is from the
/// run's start, stops on its time-out as on any failure of its own. A
/// cancel notices it before it cancels, or refuses, anything.
#[test]
fn a_firing_out_of_time_is_noticed_at_the_next_call_that_lands() {
    type Call = fn(&mut Work, &Firing);
    let calls: [(&str, Call); 9] = [
        ("wait", |w, firing| {
            w.net.wait(std::slice::from_ref(firing)).unwrap();
        }),
        ("catch_up", |w, firing| {
            assert_eq!(w.net.catch_up().unwrap(), std::slice::from_ref(firing));
        }),
        ("fire", |w, _| {
            assert!(matches!(
                w.net.fire(w.work),
                Err(NetError::FunctionStillRunning(_))
            ));
        }),
        ("unnamed fire", |w, _| {
            assert!(matches!(
                w.net.fire(None),
                Err(NetError::FunctionStillRunning(_))
            ));
        }),
        ("step", |w, _| {
            assert!(matches!(
                w.net.step(),
                Err(NetError::FunctionStillRunning(_))
            ));
        }),
        ("sequential run", |w, _| {
            let ran = drivers::run(&mut w.net, Mode::Sequential, Limits::default());
            stopped_by_time_out(&ran);
        }),
        ("concurrent run", |w, _| {
            let ran = drivers::run(&mut w.net, Mode::Concurrent, Limits::default());
            stopped_by_time_out(&ran);
        }),
        ("cancel_in_flight", |w, firing| {
            assert_eq!(w.net.cancel_in_flight(), std::slice::from_ref(firing));
        }),
        ("refused cancel", |w, _| {
            assert!(matches!(
                w.net.cancel(w.work),
                Err(NetError::NotReserved(_))
            ));
        }),
    ];
    for (name, call) in calls {
        let (mut w, gate) = held(SHORT);
        w.net.record_events(true);
        let returns = Returns::of(&mut w.net);
        let firing = w.net.fire(w.work).unwrap().expect("named");
        let_limit_pass(SHORT);
        assert_eq!(
            w.net.in_flight(),
            [w.work],
            "{name}: a read notices nothing"
        );
        assert!(firing.outcome().is_none(), "{name}");

        call(&mut w, &firing);

        assert!(w.net.in_flight().is_empty(), "{name}");
        assert_eq!(failure(&firing).kind, FailureKind::TimedOut, "{name}");
        assert_eq!(limit_of(failure(&firing)), Some(SHORT), "{name}");
        assert_eq!(last_failed(&mut w.net).0, FailureKind::TimedOut, "{name}");
        assert_eq!(w.net.count(w.inbox.id()), 1, "{name}: its token back");
        assert_eq!(w.net.abandoned().len(), 1, "{name}: its function runs on");

        gate.open();
        returns.next();
        w.net.catch_up().unwrap();
        assert!(
            w.net.abandoned().is_empty(),
            "{name}: its function returned"
        );
        assert_eq!(
            w.net.count(w.out.id()),
            0,
            "{name}: the late result was refused"
        );
        assert_eq!(failure(&firing).kind, FailureKind::TimedOut, "{name}");
    }
}

/// A transition function that returned in time has a result that waits to
/// be landed, and is not late however long it waits: a call that changes
/// the net and does not land leaves it in flight, and the call that lands
/// it lands it.
#[test]
fn a_result_waiting_to_be_landed_is_not_late() {
    let limit = Duration::from_millis(80);
    let (mut w, firing) = returned_in_time(limit);
    let_limit_pass(limit);
    w.net.put(w.out, 1);
    assert_eq!(w.net.in_flight(), [w.work], "still in flight, not late");
    assert_eq!(w.net.catch_up().unwrap(), std::slice::from_ref(&firing));
    assert!(firing.outcome().is_some_and(Outcome::landed), "in time");
    assert_eq!(w.net.count(w.out.id()), 2);

    let (mut w, firing) = returned_in_time(limit);
    let_limit_pass(limit);
    let outcomes = w.net.wait(&[firing]).unwrap();
    assert!(outcomes[0].landed(), "in time");
}

/// `Slow` runs out of its limit, held at its gate, and `Quick` does not: a
/// run stops on the time-out, waits for `Quick` to land, and ends while
/// `Slow`'s function still runs. Quick is held at a gate of its own, which
/// opens as Slow's failure is told, so that it is in flight when the run
/// stops. The gates come with the net, Slow's first.
fn slow_and_quick() -> (Net, TransitionId, PlaceRef<u32>, [Gate; 2]) {
    let (slow_gate, quick_gate) = (Gate::new(), Gate::new());
    let (slow_held, quick_held) = (slow_gate.clone(), quick_gate.clone());
    let mut b = NetBuilder::new();
    let slow_in = b.place::<u32>("SlowIn");
    let quick_in = b.place::<u32>("QuickIn");
    let out = b.place::<u32>("Out");
    b.seed(slow_in, [1]);
    b.seed(quick_in, [2]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("in"),),
            (out.named("out").passing_on("in"),),
            move |n: Lent<u32>| {
                slow_held.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(SHORT)
        .id();
    b.transition(
        "Quick",
        (TakeArc::new(quick_in).named("in"),),
        (out.named("out").passing_on("in"),),
        move |n: Lent<u32>| {
            quick_held.pass();
            (n.pass_on(),)
        },
    );
    let mut net = b.build().unwrap();
    let opens = quick_gate.clone();
    net.observe(move |event, _, _| {
        if matches!(event, Event::Failed { transition, .. } if *transition == slow) {
            opens.open();
        }
    });
    (net, slow, out, [slow_gate, quick_gate])
}

#[test]
fn a_concurrent_run_stops_on_a_time_out_and_ends_while_the_function_runs_on() {
    let (mut net, slow, out, [slow_gate, _]) = slow_and_quick();
    // Two threads, so that Quick runs beside Slow.
    let two = Mode::ConcurrentWith {
        threads: std::num::NonZeroUsize::new(2).expect("not zero"),
    };
    let error = drivers::run(&mut net, two, Limits::default()).expect_err("Slow");
    let DriverError::FiringFailed { summary, error } = error else {
        panic!("{error}");
    };
    assert_eq!((error.transition, limit_of(&error)), (slow, Some(SHORT)));
    assert_eq!(summary.counts.launched, 2);
    assert_eq!((summary.counts.landed, summary.counts.failed), (1, 1));
    assert_eq!(
        net.count(out.id()),
        1,
        "Quick, in flight when the run stopped, landed"
    );
    assert!(net.in_flight().is_empty());
    assert_eq!(
        net.abandoned().len(),
        1,
        "Slow's function runs on: the run did not wait for it"
    );
    slow_gate.open();
}

/// A sequential run fires one firing at a time, so Quick, should it come
/// first, need not wait for anything.
#[test]
fn a_sequential_run_stops_on_a_time_out_and_ends_while_the_function_runs_on() {
    let (mut net, slow, _, [slow_gate, quick_gate]) = slow_and_quick();
    quick_gate.open();
    let error = drivers::run(&mut net, Mode::Sequential, Limits::default()).expect_err("Slow");
    let DriverError::FiringFailed { error, .. } = error else {
        panic!("{error}");
    };
    assert_eq!(error.transition, slow);
    assert_eq!(
        net.abandoned().len(),
        1,
        "Slow's function runs on: the run did not wait for it"
    );
    slow_gate.open();
}
