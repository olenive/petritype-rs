//! A transition may declare a net-time deadline: by when each of its
//! firings must have landed, on the net's clock, declared with the timing
//! functions and worked out once, at the launch. A firing whose transition
//! function has not returned when the clock reads its deadline has failed,
//! of kind `deadline_passed`, ended as one that ran out of its real-time
//! limit is; both limits apply, and the one the net first finds passed ends
//! it, the real-time limit where one look finds both. On a clock that
//! stands still a deadline is due and holds `advance`; on one that moves, a
//! run wakes for it. None of it sleeps: clocks stand still or follow a
//! `ManualTime`, and gates hold functions open.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal};
use petritype::{
    AskFiring, BuildError, Clock, DeadlineFailed, DeadlinePassed, DueKind, Event, ExternalState,
    FailureKind, FiringFailed, FiringId, FiringInfo, FunctionUse, Guard, Launch, Lent, Loan,
    ManualTime, Net, NetBuilder, NetError, Outcome, Parameter, Stepping, TakeArc, TimedOut, Timing,
    TimingRefusal, TransitionId, Waiting, control::Value,
};

use crate::support;
use support::executors::ByHand;
use support::gate::{Deadline, Gate, PATIENCE, Returns, within_patience};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

const HOUR: Duration = Duration::from_secs(3_600);

/// A launch that hands a transition function to a thread and does not wait
/// for it.
const ROOM: Launch = Launch {
    threads: std::num::NonZeroUsize::new(4),
    wait: false,
};

/// 2027-01-15T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A builder whose clock stands still at nine.
fn still() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    b.exposed();
    b
}

/// `Job -Glaze-> Done`, one job, going by `clock`: `Glaze`'s transition
/// function hands its firing out on `told` and waits at `gate`; its
/// net-time deadline is `deadline` and its real-time limit `limit`.
fn shop(
    clock: Clock,
    deadline: impl Into<Timing>,
    limit: Duration,
    gate: &Gate,
    told: mpsc::Sender<FiringInfo>,
) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    b.clock(clock);
    b.exposed();
    let job = b.place::<u32>("Job");
    let done = b.place::<u32>("Done");
    b.seed(job, [1]);
    let gate = gate.clone();
    let told = Mutex::new(told);
    let glaze = b
        .transition(
            "Glaze",
            (TakeArc::new(job).named("job"), AskFiring),
            (done.named("done").passing_on("job"),),
            move |n: Lent<u32>, firing: FiringInfo| {
                let _ = told.lock().unwrap().send(firing);
                gate.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(limit)
        .net_time_deadline(deadline)
        .id();
    (b.build().unwrap(), glaze)
}

fn count(net: &Net, place: &str) -> usize {
    net.count(net.place_named(place).unwrap())
}

/// The failure a firing ended with.
fn failure(outcome: Option<&Outcome>) -> FiringFailed {
    match outcome {
        Some(Outcome::Failed(failed)) => failed.clone(),
        other => panic!("failed, not {other:?}"),
    }
}

// ----- declared ---------------------------------------------------------------------

/// A transition tells its net-time deadline, and a copy of the net keeps
/// it; one that declares none has none, and a net has no default for it:
/// its firings tell no deadline.
#[test]
fn a_transition_declares_a_net_time_deadline_or_none() {
    let mut b = still();
    let glaze = b
        .transition("Glaze", (), (), || ())
        .inline()
        .net_time_deadline(Timing::after(secs(300)))
        .id();
    let post = b.transition("Post", (), (), || ()).inline().id();
    let mut net = b.build().unwrap();
    let deadline_of = |net: &Net, transition: TransitionId| {
        net.transitions()
            .find(|(id, _)| *id == transition)
            .and_then(|(_, info)| info.net_time_deadline.cloned())
    };
    assert_eq!(deadline_of(&net, glaze), Some(Timing::after(secs(300))));
    assert_eq!(deadline_of(&net, post), None, "no default");
    let snapshot = net.snapshot().unwrap();
    for copy in [&snapshot, &snapshot.clone()] {
        let kept = copy
            .transitions()
            .find(|(id, _)| *id == glaze)
            .and_then(|(_, info)| info.net_time_deadline.cloned());
        assert_eq!(kept, Some(Timing::after(secs(300))), "kept by a copy");
    }
    let firing = net.fire(post).unwrap().unwrap();
    assert_eq!(firing.deadline_at(), None);
    let firing = net.fire(glaze).unwrap().unwrap();
    assert_eq!(firing.deadline_at(), Some(nine() + secs(300)));
}

/// A deadline is refused as the net is built as a timing is: a fixed
/// argument it cannot have and a parameter the net lacks are a
/// [`BuildError::DeadlineRefused`]; a designer's deadline function joins
/// the one-name-per-function check, and may not bear a standard timing's
/// name.
#[test]
fn a_deadline_is_refused_as_a_timing_is() {
    let refused = |deadline: Timing| {
        let mut b = still();
        b.transition("Glaze", (), (), || ())
            .net_time_deadline(deadline);
        b.build().err()
    };
    let zero = refused(Timing::every(Duration::ZERO).into());
    assert_eq!(
        zero,
        Some(BuildError::DeadlineRefused {
            transition: "Glaze".into(),
            refusal: Box::new(TimingRefusal::ZeroLength),
            also: Box::default()
        })
    );
    assert_eq!(
        zero.unwrap().to_string(),
        "the net_time_deadline of transition \"Glaze\": `every` has a length of 0, and its \
         length is more than 0"
    );
    assert_eq!(
        refused(Timing::after(Parameter::named("within"))),
        Some(BuildError::DeadlineRefused {
            transition: "Glaze".into(),
            refusal: Box::new(TimingRefusal::NoSuchParameter {
                name: "within".into()
            }),
            also: Box::default()
        })
    );
    assert_eq!(
        refused(Timing::function("after", (), |launch: SystemTime| Some(
            launch
        ))),
        Some(BuildError::StandardFunctionName {
            name: "after".into(),
            also: Box::default()
        })
    );
    let mut b = still();
    b.transition("Glaze", (), (), || ())
        .timing(Timing::function("soon", (), |start: SystemTime| {
            Some(start)
        }))
        .net_time_deadline(Timing::function("soon", (), |launch: SystemTime| {
            launch.checked_add(Duration::from_secs(1))
        }));
    assert_eq!(
        b.build().err(),
        Some(BuildError::DuplicateFunctionName {
            name: "soon".into(),
            given: Box::new(FunctionUse::DeadlineOf {
                transition: "Glaze".into()
            }),
            first: Box::new(FunctionUse::TimingOf {
                transition: "Glaze".into()
            }),
            why: "is another function".into(),
            also: Box::default()
        })
    );
}

/// A deadline is a whole millisecond, an answer between two taken up to the
/// later; an answer before the launch is the launch instant, which the
/// clock reads at the launch: that firing is late at once, and fails
/// without its transition function starting, while the one due a
/// millisecond on lands.
#[test]
fn a_deadline_is_a_whole_millisecond_never_before_the_launch() {
    let mut b = still();
    let early = b
        .transition("Early", (), (), || ())
        .inline()
        .net_time_deadline(Timing::function("early", (), |launch: SystemTime| {
            launch.checked_sub(secs(5))
        }))
        .id();
    let between = b
        .transition("Between", (), (), || ())
        .inline()
        .net_time_deadline(Timing::function("between", (), |launch: SystemTime| {
            launch.checked_add(Duration::from_nanos(1))
        }))
        .id();
    let mut net = b.build().unwrap();
    let early = net.fire(early).unwrap().unwrap();
    assert_eq!(early.deadline_at(), Some(nine()), "the launch instant");
    let failed = failure(early.outcome());
    assert_eq!(failed.kind, FailureKind::DeadlinePassed);
    assert_eq!(
        failed.error.to_string(),
        "firing 1 of transition \"Early\" had not landed by its net-time deadline, \
         2027-01-15T09:00:00.000Z: its deadline was its launch, so its transition function \
         never started"
    );
    let between = net.fire(between).unwrap().unwrap();
    assert_eq!(
        between.deadline_at(),
        Some(nine() + Duration::from_millis(1)),
        "taken up"
    );
    assert!(matches!(between.outcome(), Some(Outcome::Landed { .. })));
}

// ----- kept -------------------------------------------------------------------------

/// A firing's deadline is worked out once, at its launch, from the launch
/// instant and the parameters as they are then: a parameter changed later
/// does not move it. A reserved firing has none until it is launched, and
/// then counts from its launch. It is told wherever the launch instant is:
/// the `Launched`, the firings in flight, the firing handed back and the
/// firing a transition function asks for.
#[test]
fn a_deadline_is_worked_out_at_the_launch_and_told_with_it() {
    let gate = Gate::new();
    let (told, heard) = mpsc::channel();
    let held = gate.clone();
    let told = Mutex::new(told);
    let mut b = still();
    b.param("within", secs(60));
    let job = b.place::<u32>("Job");
    let tray = b.place::<u32>("Tray");
    b.seed(job, [1]);
    b.seed(tray, [1]);
    let glaze = b
        .transition(
            "Glaze",
            (TakeArc::new(job).named("job"), AskFiring),
            (),
            move |_: Lent<u32>, firing: FiringInfo| {
                let _ = told.lock().unwrap().send(firing);
                held.pass();
            },
        )
        .net_time_deadline(Timing::after(Parameter::named("within")))
        .id();
    let bake = b
        .transition(
            "Bake",
            (TakeArc::new(tray).named("tray"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .waits_for_launch()
        .net_time_deadline(Timing::after(Parameter::named("within")))
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let glazing = net.fire_with(glaze, ROOM).unwrap().unwrap();
    let info = heard.recv_timeout(PATIENCE).expect("the function starts");
    let deadline = Some(nine() + secs(60));
    assert_eq!(glazing.deadline_at(), deadline, "handed back");
    assert_eq!(info.deadline_at(), deadline, "asked for by the function");
    assert_eq!(net.firings_in_flight()[0].deadline_at, deadline);
    net.set_param("within", secs(120)).unwrap();
    assert_eq!(glazing.deadline_at(), deadline, "a later parameter");
    assert_eq!(info.deadline_at(), deadline);
    assert_eq!(net.firings_in_flight()[0].deadline_at, deadline);

    let baking = net.fire(bake).unwrap().unwrap();
    assert!(baking.is_reserved());
    assert_eq!(baking.deadline_at(), None, "reserved, it has none");
    net.advance_to(nine() + secs(10)).unwrap();
    net.set_param("within", secs(30)).unwrap();
    let launched = net.launch(baking.id(), Value::None).unwrap();
    assert_eq!(
        launched.deadline_at(),
        Some(nine() + secs(40)),
        "from its launch"
    );
    let launches: Vec<(Option<SystemTime>, bool)> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Launched {
                deadline_at,
                tokens,
                ..
            } => Some((deadline_at, tokens.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(
        launches,
        [(deadline, true), (Some(nine() + secs(40)), false)],
        "each Launched tells it"
    );
    gate.open();
    net.wait(&[glazing]).unwrap();
}

/// A deadline function that fails, answering no instant, one after the last
/// a clock keeps, or panicking, fails the firing at its launch, before its
/// transition function starts: its tokens are put back, and the failure is
/// told as a failing transition function's is, but of kind `net_function`,
/// carrying a [`DeadlineFailed`], within the call that launched it, inline
/// and on a thread.
#[test]
fn a_deadline_that_fails_fails_the_firing_at_its_launch() {
    let past = SystemTime::UNIX_EPOCH + Duration::from_millis(253_402_300_800_000);
    let cases = [
        (
            Timing::function("none", (), |_: SystemTime| None),
            "the net_time_deadline of firing 1 of transition \"Glaze\" answered no instant a \
             clock keeps",
        ),
        (
            Timing::function("past", (), move |_: SystemTime| Some(past)),
            "the net_time_deadline of firing 1 of transition \"Glaze\" answered no instant a \
             clock keeps",
        ),
        (
            Timing::function("panics", (), |_: SystemTime| -> Option<SystemTime> {
                panic!("no deadline today")
            }),
            "the net_time_deadline of firing 1 of transition \"Glaze\" panicked: no deadline today",
        ),
    ];
    for ((deadline, words), inline) in cases
        .iter()
        .flat_map(|case| [(case.clone(), true), (case.clone(), false)])
    {
        let called = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&called);
        let mut b = still();
        let job = b.place::<u32>("Job");
        b.seed(job, [7]);
        let mut glaze = b.transition(
            "Glaze",
            (TakeArc::new(job).named("job"),),
            (),
            move |_: Lent<u32>| {
                calls.fetch_add(1, Ordering::SeqCst);
            },
        );
        glaze.net_time_deadline(deadline);
        if inline {
            glaze.inline();
        }
        let glaze = glaze.id();
        let mut net = b.build().unwrap();
        net.record_events(true);
        let firing = net.fire_with(glaze, ROOM).unwrap().unwrap();
        let failed = failure(firing.outcome());
        assert_eq!(failed.kind, FailureKind::NetFunction, "{words}");
        let error = failed
            .error
            .downcast_ref::<DeadlineFailed>()
            .expect("a deadline that failed");
        assert_eq!(error.to_string(), words);
        assert_eq!(called.load(Ordering::SeqCst), 0, "its function never ran");
        assert_eq!(count(&net, "Job"), 1, "its token is back");
        assert_eq!(firing.deadline_at(), None);
        let kinds: Vec<&str> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Launched { deadline_at, .. } => {
                    assert_eq!(deadline_at, None);
                    Some("launched")
                }
                Event::Failed { kind, .. } => {
                    assert_eq!(kind, FailureKind::NetFunction);
                    Some("failed")
                }
                _ => None,
            })
            .collect();
        assert_eq!(kinds, ["launched", "failed"], "{words}");
    }
}

/// A run, in either mode, that launches a firing whose deadline fails ends
/// with that failure, of kind `net_function`, its transition function never
/// called.
#[test]
fn a_deadline_that_fails_in_a_run_ends_it_as_a_failure_of_a_net_function() {
    for mode in MODES {
        let called = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&called);
        let mut b = still();
        let job = b.place::<u32>("Job");
        b.seed(job, [7]);
        b.transition(
            "Glaze",
            (TakeArc::new(job).named("job"),),
            (),
            move |_: Lent<u32>| {
                calls.fetch_add(1, Ordering::SeqCst);
            },
        )
        .net_time_deadline(Timing::function("none", (), |_: SystemTime| None));
        let mut net = b.build().unwrap();
        let ran = drivers::run(&mut net, mode, Limits::default());
        let Err(DriverError::FiringFailed { error, .. }) = ran else {
            panic!("{mode:?}: the deadline's failure ends the run, not {ran:?}");
        };
        assert_eq!(error.kind, FailureKind::NetFunction, "{mode:?}");
        assert!(error.error.is::<DeadlineFailed>(), "{mode:?}: {error}");
        assert_eq!(called.load(Ordering::SeqCst), 0, "{mode:?}: never called");
        assert_eq!(count(&net, "Job"), 1, "{mode:?}: its token is back");
    }
}

// ----- passed -----------------------------------------------------------------------

/// On a clock that stands still, a firing held open past its deadline fails
/// once the holder has advanced to the deadline and the net is next looked
/// at: of kind `deadline_passed`, its tokens put back, its function
/// abandoned and still running, and the net launching nothing until it
/// returns. Its transition function learns it was abandoned once the clock
/// reads its deadline, before the net looks.
#[test]
fn a_firing_held_open_past_its_deadline_fails_once_the_net_looks() {
    let gate = Gate::new();
    let (told, heard) = mpsc::channel();
    let (mut net, glaze) = shop(
        Clock::simulated(nine()),
        Timing::after(secs(300)),
        HOUR,
        &gate,
        told,
    );
    let returns = Returns::of(&mut net);
    net.record_events(true);
    let firing = net.fire_with(glaze, ROOM).unwrap().unwrap();
    let info = heard.recv_timeout(PATIENCE).expect("the function starts");
    let deadline = nine() + secs(300);
    assert_eq!(net.advance().unwrap(), deadline, "advance goes to it");
    assert!(info.abandoned(), "the function learns it");
    assert!(firing.outcome().is_none(), "the net has not looked");
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    let failed = failure(firing.outcome());
    assert_eq!(failed.kind, FailureKind::DeadlinePassed);
    let passed = failed
        .error
        .downcast_ref::<DeadlinePassed>()
        .expect("a deadline passed");
    assert_eq!(
        (
            passed.firing,
            passed.transition,
            passed.name.as_str(),
            passed.deadline_at,
            passed.abandoned
        ),
        (firing.id(), glaze, "Glaze", deadline, true)
    );
    assert_eq!(
        failed.error.to_string(),
        "firing 1 of transition \"Glaze\" had not landed by its net-time deadline, \
         2027-01-15T09:05:00.000Z: its function, abandoned, has not returned, and no net \
         launches beside it until it returns"
    );
    assert_eq!(count(&net, "Job"), 1, "its token is back");
    let abandoned = net.abandoned();
    assert_eq!(abandoned.len(), 1);
    assert_eq!(abandoned[0].kind, FailureKind::DeadlinePassed);
    assert!(matches!(
        net.fire(None),
        Err(NetError::FunctionStillRunning(_))
    ));
    assert_eq!(net.next_due(), None, "it happened as its firing ended");
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty());
    let told: Vec<FailureKind> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Failed { kind, .. } => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(told, [FailureKind::DeadlinePassed]);
}

/// The same firing with its function let go before the advance lands: it
/// returned while the clock read an earlier instant. One let go once the
/// clock reads its deadline returned late: it fails, its result refused.
#[test]
fn a_firing_whose_function_returned_before_its_deadline_lands() {
    for late in [false, true] {
        let gate = Gate::new();
        let (told, _heard) = mpsc::channel();
        let (mut net, glaze) = shop(
            Clock::simulated(nine()),
            Timing::after(secs(300)),
            HOUR,
            &gate,
            told,
        );
        let returns = Returns::of(&mut net);
        let firing = net.fire_with(glaze, ROOM).unwrap().unwrap();
        gate.arrivals(1);
        if late {
            net.advance().unwrap();
        }
        gate.open();
        returns.next();
        if !late {
            assert_eq!(net.advance().unwrap(), nine() + secs(300));
        }
        net.catch_up().unwrap();
        match firing.outcome() {
            Some(Outcome::Landed { .. }) => assert!(!late, "it lands"),
            outcome => {
                let failed = failure(outcome);
                assert!(late, "{failed}");
                assert_eq!(failed.kind, FailureKind::DeadlinePassed);
                assert_eq!(
                    failed.error.to_string(),
                    "firing 1 of transition \"Glaze\" had not landed by its net-time deadline, \
                     2027-01-15T09:05:00.000Z: it ended late, and its result is refused"
                );
                assert!(net.abandoned().is_empty(), "it had returned");
            }
        }
        assert_eq!(count(&net, "Done"), usize::from(!late), "late {late}");
    }
}

/// A transition function that ends when the clock reads its deadline or
/// later fails the firing, `deadline_passed`, however it ends: returning,
/// returning an error or panicking, on a thread or inline. Its result is
/// refused, its tokens put back and nothing abandoned; the failure's source
/// is what the function failed with, and none for one that returned.
/// Inline, the function moves the clock's source to its deadline and then
/// ends; on a thread, the test moves it while the function waits at its
/// gate, lets the function go, and the net looks once it has returned.
#[test]
fn a_transition_function_that_ends_at_its_deadline_fails_however_it_ends() {
    #[derive(Clone, Copy, Debug)]
    enum Ends {
        Returns,
        Errs,
        Panics,
    }
    #[derive(Debug)]
    struct Refused;
    impl std::fmt::Display for Refused {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("refused")
        }
    }
    impl std::error::Error for Refused {}
    for inline in [false, true] {
        for ends in [Ends::Returns, Ends::Errs, Ends::Panics] {
            let hand = ManualTime::new(nine());
            let gate = if inline { Gate::opened() } else { Gate::new() };
            let mut b = NetBuilder::new();
            b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
            b.exposed();
            let job = b.place::<u32>("Job");
            let done = b.place::<u32>("Done");
            b.seed(job, [1]);
            let (function_gate, moves) = (gate.clone(), inline.then(|| hand.clone()));
            let mut glaze = b.transition(
                "Glaze",
                (TakeArc::new(job).named("job"),),
                (done.named("done").passing_on("job"),),
                move |n: Lent<u32>| -> Result<(petritype::PassOn<u32>,), Refused> {
                    function_gate.pass();
                    if let Some(hand) = &moves {
                        hand.move_on(secs(300));
                    }
                    match ends {
                        Ends::Returns => Ok((n.pass_on(),)),
                        Ends::Errs => Err(Refused),
                        Ends::Panics => panic!("late, and broken"),
                    }
                },
            );
            glaze
                .real_time_limit(HOUR)
                .net_time_deadline(Timing::after(secs(300)));
            if inline {
                glaze.inline();
            }
            let glaze = glaze.id();
            let mut net = b.build().unwrap();
            let returns = Returns::of(&mut net);
            let firing = net.fire_with(glaze, ROOM).unwrap().unwrap();
            if !inline {
                gate.arrivals(1);
                hand.move_on(secs(300));
                gate.open();
                returns.next();
                assert!(firing.outcome().is_none(), "the net has not looked");
                net.catch_up().unwrap();
            }
            let failed = failure(firing.outcome());
            let case = format!("inline {inline}, {ends:?}");
            assert_eq!(failed.kind, FailureKind::DeadlinePassed, "{case}");
            let passed = failed
                .error
                .downcast_ref::<DeadlinePassed>()
                .expect("a deadline passed");
            assert!(!passed.abandoned, "{case}");
            // What it failed with, if it failed, is the deadline's source.
            let own = match ends {
                Ends::Returns => None,
                Ends::Errs => Some("refused"),
                Ends::Panics => Some("panicked: late, and broken"),
            };
            assert_eq!(
                std::error::Error::source(passed)
                    .map(ToString::to_string)
                    .as_deref(),
                own,
                "{case}"
            );
            assert_eq!((count(&net, "Job"), count(&net, "Done")), (1, 0), "{case}");
            assert!(net.abandoned().is_empty(), "{case}");
        }
    }
}

/// What a firing of `Glaze` whose deadline was its launch fails with,
/// however it launched.
const AT_THE_LAUNCH: &str = "firing 1 of transition \"Glaze\" had not landed by its net-time \
                             deadline, 2027-01-15T09:00:00.000Z: its deadline was its launch, so \
                             its transition function never started";

/// A deadline the clock reads already at the launch, an `after` of length
/// 0 or an answer before the launch, makes the firing late at once: its
/// transition function never starts, and within the call that launched it,
/// the firing is told `Launched` with its deadline, then `Failed`,
/// `deadline_passed`, its tokens put back and nothing abandoned, as a
/// firing whose deadline function failed is, with tries left too, no try
/// told. One sentence tells it, on its outcome, on its `Failed` and as the
/// failure a run ends with. Inline, on a thread and async, by every
/// launching call: a named and an unnamed `fire`, a `step`, the `launch` of
/// a reserved firing, and a run in either mode.
#[test]
fn a_deadline_the_clock_reads_at_the_launch_fails_the_firing_at_once() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum How {
        Named,
        Unnamed,
        Step,
        Reserved,
        Async,
        Tries,
        Run(Mode),
    }
    let hows = [
        How::Named,
        How::Unnamed,
        How::Step,
        How::Reserved,
        How::Async,
        How::Tries,
        How::Run(Mode::Sequential),
        How::Run(Mode::Concurrent),
    ];
    for how in hows {
        for inline in [false, true] {
            if inline && how == How::Async {
                continue;
            }
            for deadline in [
                Timing::after(Duration::ZERO),
                Timing::function("before", (), |launch: SystemTime| {
                    launch.checked_sub(secs(5))
                }),
            ] {
                let case = format!("{how:?}, inline {inline}");
                let called = Arc::new(AtomicUsize::new(0));
                let calls = Arc::clone(&called);
                let mut b = still();
                let job = b.place::<u32>("Job");
                b.seed(job, [7]);
                let inputs = (TakeArc::new(job).named("job"),);
                let mut glaze = if how == How::Async {
                    b.transition_async("Glaze", inputs, (), move |_: Loan<u32>| {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls.fetch_add(1, Ordering::SeqCst);
                        }
                    })
                } else {
                    b.transition("Glaze", inputs, (), move |_: Lent<u32>| {
                        calls.fetch_add(1, Ordering::SeqCst);
                    })
                };
                glaze.net_time_deadline(deadline);
                if inline {
                    glaze.inline();
                }
                if how == How::Reserved {
                    glaze.waits_for_launch();
                }
                if how == How::Tries {
                    glaze.tries(2);
                }
                let glaze = glaze.id();
                let mut net = b.build().unwrap();
                let by_hand = ByHand::new();
                if how == How::Async {
                    net.set_spawner(by_hand.spawner()).unwrap();
                }
                net.record_events(true);
                let failed = match how {
                    How::Named | How::Async | How::Tries => {
                        failure(net.fire_with(glaze, ROOM).unwrap().unwrap().outcome())
                    }
                    How::Unnamed => failure(net.fire_with(None, ROOM).unwrap().unwrap().outcome()),
                    How::Step => failure(net.step_with(ROOM).unwrap().remove(0).outcome()),
                    How::Reserved => {
                        net.step().unwrap();
                        let firing = net.launch_with(glaze, Value::None, ROOM).unwrap();
                        failure(firing.outcome())
                    }
                    How::Run(mode) => match drivers::run(&mut net, mode, Limits::default()) {
                        Err(DriverError::FiringFailed { error, .. }) => *error,
                        other => panic!("{case}: the run ends with the failure, not {other:?}"),
                    },
                };
                by_hand.run_until_stalled();
                assert_eq!(failed.kind, FailureKind::DeadlinePassed, "{case}");
                assert_eq!(failed.error.to_string(), AT_THE_LAUNCH, "{case}");
                assert_eq!(failed.error_text(), AT_THE_LAUNCH, "{case}");
                let passed = failed
                    .error
                    .downcast_ref::<DeadlinePassed>()
                    .expect("a DeadlinePassed");
                assert_eq!(
                    (passed.deadline_at, passed.begun, passed.abandoned),
                    (nine(), false, false),
                    "{case}"
                );
                assert_eq!(called.load(Ordering::SeqCst), 0, "{case}: never ran");
                assert_eq!(count(&net, "Job"), 1, "{case}: its token is back");
                assert!(net.abandoned().is_empty(), "{case}");
                let told: Vec<String> = net
                    .drain_events()
                    .filter_map(|event| match event {
                        Event::Launched { deadline_at, .. } => {
                            Some(format!("launched by {deadline_at:?}"))
                        }
                        Event::Failed {
                            kind,
                            error,
                            abandoned,
                            ..
                        } => Some(format!("failed {kind:?} ({error}) abandoned {abandoned}")),
                        Event::TryFailed { .. } => Some("try_failed".to_owned()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    told,
                    [
                        format!("launched by {:?}", Some(nine())),
                        format!(
                            "failed {:?} ({AT_THE_LAUNCH}) abandoned false",
                            FailureKind::DeadlinePassed
                        ),
                    ],
                    "{case}"
                );
            }
        }
    }
}

/// A step launches every firing that can start as it starts, and ends one of
/// its own only after its last launch: `Proof`, whose deadline is its launch,
/// has not failed when `Ring` launches, so its token is not back for the step
/// to launch it again. Each launches once, by a `step` and in each round of a
/// run, whatever thread they run on.
#[test]
fn a_step_fails_a_firing_out_of_time_only_after_its_last_launch() {
    for inline in [false, true] {
        for run in [None, Some(Mode::Sequential), Some(Mode::Concurrent)] {
            let case = format!("inline {inline}, run {run:?}");
            let mut b = still();
            let tray = b.place::<u32>("Tray");
            let bell = b.place::<u32>("Bell");
            b.seed(tray, [1]);
            b.seed(bell, [2]);
            let mut proof = b.transition(
                "Proof",
                (TakeArc::new(tray).named("bun"),),
                (),
                |_: Lent<u32>| {},
            );
            proof.net_time_deadline(Timing::after(Duration::ZERO));
            if inline {
                proof.inline();
            }
            b.transition(
                "Ring",
                (TakeArc::new(bell).named("ding"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline();
            let mut net = b.build().unwrap();
            net.record_events(true);
            match run {
                None => {
                    let firings = net.step_with(ROOM).unwrap();
                    assert_eq!(firings.len(), 2, "{case}");
                }
                Some(mode) => {
                    drivers::run(&mut net, mode, Limits::default())
                        .expect_err("a firing out of time ends the run");
                }
            }
            let mut launched = Vec::new();
            let mut ended = Vec::new();
            for event in net.drain_events() {
                match event {
                    Event::Launched { firing, .. } => {
                        assert!(ended.is_empty(), "{case}: {firing} launches after an end");
                        launched.push(firing);
                    }
                    Event::Landed { firing, .. } | Event::Failed { firing, .. } => {
                        ended.push(firing);
                    }
                    _ => {}
                }
            }
            assert_eq!(
                launched.len(),
                if run == Some(Mode::Sequential) { 1 } else { 2 },
                "{case}"
            );
            assert_eq!(launched, ended, "{case}: each ends once, in launch order");
            assert_eq!(count(&net, "Tray"), 1, "{case}: its token is back");
        }
    }
}

/// Both limits apply to a firing that has both, and the one the net first
/// finds passed ends it, the kind saying which: each way round, the net
/// looking between. Where one look finds both passed, the real-time limit
/// is told, whichever was reached first; a transition function that asked
/// meanwhile whether it was abandoned decides nothing. On a still clock a
/// deadline is reached at the advance to it.
#[test]
fn a_firing_with_both_limits_is_ended_by_the_first_found_passed() {
    // (what happens, in order, the kind expected)
    #[derive(Clone, Copy, Debug)]
    enum Step {
        RealTime(u64),
        Deadline,
        /// The net looks.
        Look,
        /// The transition function asks whether it was abandoned.
        Asks,
    }
    let cases: [(&[Step], FailureKind); 7] = [
        (&[Step::RealTime(10)], FailureKind::TimedOut),
        (&[Step::Deadline], FailureKind::DeadlinePassed),
        (
            &[Step::Deadline, Step::Look, Step::RealTime(10)],
            FailureKind::DeadlinePassed,
        ),
        (
            &[Step::RealTime(10), Step::Look, Step::Deadline],
            FailureKind::TimedOut,
        ),
        (&[Step::Deadline, Step::RealTime(10)], FailureKind::TimedOut),
        (
            &[Step::Deadline, Step::Asks, Step::RealTime(10)],
            FailureKind::TimedOut,
        ),
        (&[Step::RealTime(11), Step::Deadline], FailureKind::TimedOut),
    ];
    for (steps, kind) in cases {
        let hand = ManualTime::new(nine());
        let gate = Gate::new();
        let (told, heard) = mpsc::channel();
        let (mut net, glaze) = shop(
            Clock::simulated(nine()).source(hand.clone()),
            Timing::after(secs(60)),
            secs(10),
            &gate,
            told,
        );
        let firing = net.fire_with(glaze, ROOM).unwrap().unwrap();
        let info = heard.recv_timeout(PATIENCE).expect("the function starts");
        for step in steps {
            match step {
                Step::RealTime(seconds) => hand.move_on(secs(*seconds)),
                Step::Deadline => {
                    net.advance_to(nine() + secs(60)).unwrap();
                }
                Step::Look => {
                    net.catch_up().unwrap();
                }
                Step::Asks => assert!(info.abandoned(), "{steps:?}"),
            }
        }
        net.catch_up().unwrap();
        let failed = failure(firing.outcome());
        assert_eq!(failed.kind, kind, "{steps:?}");
        match kind {
            FailureKind::TimedOut => assert!(failed.error.downcast_ref::<TimedOut>().is_some()),
            _ => assert!(failed.error.downcast_ref::<DeadlinePassed>().is_some()),
        }
        gate.open();
    }
}

/// On a clock that moves, the same: a deadline the net finds passed before
/// the real-time limit ends the firing; where one look finds both, the
/// real-time limit is told, though the deadline was reached first, and a
/// change of the clock's rate between notes nothing.
#[test]
fn on_a_moving_clock_the_limit_found_passed_first_ends_the_firing() {
    // (real time moved, the rate changed after, the kind expected); the
    // deadline is reached five seconds on, the limit six.
    for (moved, change_rate, kind) in [
        (5, false, FailureKind::DeadlinePassed),
        (7, false, FailureKind::TimedOut),
        (7, true, FailureKind::TimedOut),
    ] {
        let hand = ManualTime::new(nine());
        let gate = Gate::new();
        let (told, _heard) = mpsc::channel();
        let (mut net, glaze) = shop(
            Clock::simulated(nine()).rate(1.0).source(hand.clone()),
            Timing::after(secs(5)),
            secs(6),
            &gate,
            told,
        );
        let firing = net.fire_with(glaze, ROOM).unwrap().unwrap();
        gate.arrivals(1);
        hand.move_on(secs(moved));
        if change_rate {
            net.set_clock_rate(2.0).unwrap();
        }
        net.catch_up().unwrap();
        let failed = failure(firing.outcome());
        assert_eq!(
            failed.kind, kind,
            "moved {moved}s, rate changed: {change_rate}"
        );
        gate.open();
    }
}

/// A run works its wake out from the earliest deadline, not only from what
/// it hears: here the program moves the clock's source to the deadline in
/// `each_round`, between a round that noticed nothing and the run's wait,
/// so that no move comes during the wait; working the wait out, the run
/// finds the deadline reached, and its next round fails the firing. The
/// program moves it once the transition function is held at its gate, so
/// that the function has started.
#[test]
fn a_run_works_its_wake_out_from_a_deadline() {
    let hand = ManualTime::new(nine());
    let gate = Gate::new();
    let (told, _heard) = mpsc::channel();
    let (mut net, _) = shop(
        Clock::simulated(nine()).rate(1.0).source(hand.clone()),
        Timing::after(secs(30)),
        HOUR,
        &gate,
        told,
    );
    let signal = RunSignal::new();
    let run_signal = signal.clone();
    let held = gate.clone();
    // Bounded beside the deadline: a stop ends no landing of a transition
    // function still out on a source moved by hand.
    let ran = within_patience("the run", move || {
        let _deadline = Deadline::on(&run_signal);
        let (mut moved, mut last) = (false, None);
        drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &run_signal, |net| {
            let counter = net.state_counter();
            if !moved && !net.in_flight().is_empty() && last == Some(counter) {
                moved = true;
                held.arrivals(1);
                hand.move_on(secs(30));
            }
            last = Some(counter);
        })
    });
    gate.open();
    assert!(
        !signal.is_stopped(),
        "it ended at the deadline, not at the test's patience"
    );
    assert!(
        matches!(&ran, Err(DriverError::FiringFailed { error, .. })
            if error.kind == FailureKind::DeadlinePassed),
        "{ran:?}"
    );
}

/// On a clock that moves, a run wakes for the earliest deadline as it wakes
/// for the earliest real-time limit, through the wait a `ManualTime` wakes,
/// and fails the firing: the error it stops with.
#[test]
fn on_a_moving_clock_a_run_wakes_for_a_deadline() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let gate = Gate::new();
        let (told, _heard) = mpsc::channel();
        let (mut net, _) = shop(
            Clock::simulated(nine()).rate(1.0).source(hand.clone()),
            Timing::after(secs(30)),
            HOUR,
            &gate,
            told,
        );
        let (ended, came) = mpsc::channel();
        let running = thread::spawn(move || {
            let _ = ended.send(drivers::run(&mut net, mode, Limits::default()));
        });
        gate.arrivals(1);
        hand.move_on(secs(30));
        let ran = came.recv_timeout(PATIENCE);
        if ran.is_err() {
            // Released at the limit, to fail rather than hang.
            hand.move_on(HOUR);
        }
        assert!(
            matches!(&ran, Ok(Err(DriverError::FiringFailed { error, .. }))
                if error.kind == FailureKind::DeadlinePassed),
            "{mode:?}: {ran:?}"
        );
        gate.open();
        running.join().unwrap();
    }
}

/// `wait` for a firing whose transition function is out wakes at its
/// deadline on a clock that moves, and fails it.
#[test]
fn a_wait_wakes_at_a_deadline_on_a_moving_clock() {
    let hand = ManualTime::new(nine());
    let gate = Gate::new();
    let (told, _heard) = mpsc::channel();
    let (mut net, glaze) = shop(
        Clock::simulated(nine()).rate(1.0).source(hand.clone()),
        Timing::after(secs(30)),
        HOUR,
        &gate,
        told,
    );
    let firing = net.fire_with(glaze, ROOM).unwrap().unwrap();
    gate.arrivals(1);
    let (ended, came) = mpsc::channel();
    let waiting = thread::spawn(move || {
        let waited = net.wait(&[firing]);
        let _ = ended.send(waited.map(|waited| waited[0].clone()));
    });
    hand.move_on(secs(30));
    let waited = came.recv_timeout(PATIENCE);
    if waited.is_err() {
        hand.move_on(HOUR);
    }
    let outcome = waited
        .expect("the wait woke at the deadline")
        .unwrap()
        .into_outcome();
    assert_eq!(failure(outcome.as_ref()).kind, FailureKind::DeadlinePassed);
    gate.open();
    waiting.join().unwrap();
}

/// On a clock that stands still, a deadline is due: `next_due` counts it,
/// `advance` goes to it, and `advance` is refused past it and, once the
/// clock reads it, while its firing has not ended, which the refusal says.
/// It has happened once its firing has ended.
#[test]
fn on_a_still_clock_a_deadline_is_due() {
    let gate = Gate::new();
    let (told, _heard) = mpsc::channel();
    let (mut net, glaze) = shop(
        Clock::simulated(nine()),
        Timing::after(secs(300)),
        HOUR,
        &gate,
        told,
    );
    let firing = net.fire_with(glaze, ROOM).unwrap().unwrap();
    gate.arrivals(1);
    let deadline = nine() + secs(300);
    assert_eq!(net.next_due(), Some(deadline));
    match net.advance_to(deadline + secs(1)) {
        Err(NetError::DueFirst(due)) => {
            assert_eq!(
                (due.net, due.transition, due.due),
                (net.id(), glaze, deadline)
            );
            assert_eq!(
                due.to_string(),
                "the clock stands still, and firing 1 of transition \"Glaze\" reaches its \
                 net_time_deadline at 2027-01-15T09:05:00.000Z, before the instant asked: \
                 advance to that first, and it ends when its net next lands or fails it"
            );
        }
        other => panic!("due first, not {other:?}"),
    }
    assert_eq!(net.advance().unwrap(), deadline);
    match net.advance_by(Duration::from_millis(1)) {
        Err(NetError::DueFirst(due)) => assert_eq!(
            due.to_string(),
            "the clock stands still, and firing 1 of transition \"Glaze\" reaches its \
             net_time_deadline at 2027-01-15T09:05:00.000Z, the clock's reading, and has not \
             ended: it ends when its net next lands or fails it"
        ),
        other => panic!("due first, not {other:?}"),
    }
    assert!(matches!(net.advance(), Err(NetError::DueFirst(_))));
    assert_eq!(net.catch_up().unwrap(), [firing]);
    assert_eq!(net.next_due(), None, "it has happened");
    assert!(matches!(net.advance(), Err(NetError::NothingDue)));
    assert_eq!(net.advance_by(secs(1)).unwrap(), deadline + secs(1));
    gate.open();
}

/// Where several things in one net are due at one instant, `advance` names
/// them in this order: the due instants of timed transitions, in the order
/// the transitions are declared; then the rechecks, in that order; then the
/// deadlines, by firing id. Each pair of kinds ties here, the one that
/// comes later declared first, and two deadlines tie, the later launched
/// declared first. Every one is due ten seconds on, on a still clock.
#[test]
fn what_is_due_at_one_instant_in_one_net_comes_in_order() {
    #[derive(Clone, Copy)]
    enum Kind {
        /// A recheck every ten seconds, its guard false.
        Look,
        /// Due ten seconds after it is enabled, from the build.
        Tick,
        /// A deadline ten seconds after its launch, its transition function
        /// held.
        Deadline,
    }
    /// What is declared, in order; which deadlines are launched, in
    /// order; the transition named and the words that say what is due.
    type Case = (
        &'static [(&'static str, Kind)],
        &'static [&'static str],
        &'static str,
        &'static str,
    );
    let at = nine() + secs(10);
    let cases: [Case; 4] = [
        (
            &[("Look", Kind::Look), ("Tick", Kind::Tick)],
            &[],
            "Tick",
            "transition \"Tick\" is due to fire at 2027-01-15T09:00:10.000Z",
        ),
        (
            &[("Glaze", Kind::Deadline), ("Look", Kind::Look)],
            &["Glaze"],
            "Look",
            "transition \"Look\" is due to be asked again at 2027-01-15T09:00:10.000Z",
        ),
        (
            &[("Glaze", Kind::Deadline), ("Tick", Kind::Tick)],
            &["Glaze"],
            "Tick",
            "transition \"Tick\" is due to fire at 2027-01-15T09:00:10.000Z",
        ),
        (
            &[("Fold", Kind::Deadline), ("Glaze", Kind::Deadline)],
            &["Glaze", "Fold"],
            "Glaze",
            "firing 1 of transition \"Glaze\" reaches its net_time_deadline at \
             2027-01-15T09:00:10.000Z",
        ),
    ];
    for (declared, launched, named, words) in cases {
        let gate = Gate::new();
        let mut b = still();
        for &(name, kind) in declared {
            let lamp = b.place::<u32>(format!("{name} lamp"));
            b.seed(lamp, [1]);
            let gate = gate.clone();
            let mut t = b.transition(
                name,
                (TakeArc::new(lamp).named("lamp"),),
                (),
                move |_: Lent<u32>| gate.pass(),
            );
            match kind {
                Kind::Look => t
                    .inline()
                    .guard(Guard::function("dark", ("lamp",), |_: &u32| false))
                    .reads_external_state(ExternalState::new().recheck_every(secs(10))),
                Kind::Tick => t.inline().timing(Timing::after(secs(10))),
                Kind::Deadline => t.net_time_deadline(Timing::after(secs(10))),
            };
        }
        let mut net = b.build().unwrap();
        for name in launched {
            let transition = net.transition_named(name).unwrap();
            net.fire_with(transition, ROOM).unwrap().unwrap();
        }
        gate.arrivals(launched.len());
        // Asks what reads external state, which fires nothing.
        assert!(net.fire(None).unwrap().is_none());
        assert_eq!(net.next_due(), Some(at));
        match net.advance_to(at + secs(1)) {
            Err(NetError::DueFirst(due)) => {
                assert_eq!(
                    (due.transition, due.due),
                    (net.transition_named(named).unwrap(), at),
                    "{words}"
                );
                assert!(due.to_string().contains(words), "{due}");
            }
            other => panic!("due first, not {other:?}"),
        }
        gate.open();
    }
}

/// `b` with `Charge`, whose next try is due ten seconds after its first
/// failed, and `Glaze`, whose deadline is ten seconds after its launch:
/// inline, two tries each, the first failing.
fn a_try_and_a_deadline(b: &mut NetBuilder) {
    for (name, wait) in [("Charge", 10), ("Glaze", 60)] {
        let from = b.place::<u32>(format!("{name} in"));
        b.seed(from, [1]);
        let tried = AtomicBool::new(false);
        let mut t = b.transition(
            name,
            (TakeArc::new(from).named("n"),),
            (),
            move |_: Lent<u32>| match tried.swap(true, Ordering::SeqCst) {
                true => Ok(()),
                false => Err(std::io::Error::other("not yet")),
            },
        );
        t.inline()
            .tries(2)
            .wait_between_tries(Timing::after(secs(wait)));
        if name == "Glaze" {
            t.net_time_deadline(Timing::after(secs(10)));
        }
    }
}

/// `Charge` and `Glaze` of `net` fired, `first` first.
fn both_fired(net: &mut Net, first: &str) {
    let second = if first == "Glaze" { "Charge" } else { "Glaze" };
    for name in [first, second] {
        let transition = net.transition_named(name).unwrap();
        let firing = net.fire(transition).unwrap().expect("named");
        assert!(firing.is_between_tries());
    }
}

/// Where one firing's deadline and another's next try are due at one
/// instant, the deadline comes first, whichever firing was launched first:
/// a refused `advance` names it; a net that a firing holds, in which neither
/// can happen, is said to wait for it; and the next call that lands fails
/// that firing before it launches the try (`rules/firing.md` 2).
#[test]
fn a_deadline_comes_before_another_firing_s_try_due_at_the_same_instant() {
    let at = nine() + secs(10);
    for first in ["Charge", "Glaze"] {
        let mut b = still();
        a_try_and_a_deadline(&mut b);
        let mut net = b.build().unwrap();
        net.record_events(true);
        both_fired(&mut net, first);
        let glaze = net.transition_named("Glaze").unwrap();
        let of_glaze = FiringId::new(if first == "Glaze" { 1 } else { 2 });
        assert_eq!(net.next_due(), Some(at), "{first}");
        for reached in [false, true] {
            if reached {
                assert_eq!(net.advance().unwrap(), at, "{first}");
            }
            match net.advance_to(at + secs(1)) {
                Err(NetError::DueFirst(due)) => {
                    assert_eq!((due.transition, due.due), (glaze, at), "{first}");
                    let words = format!(
                        "firing {of_glaze} of transition \"Glaze\" reaches its net_time_deadline at"
                    );
                    assert!(due.to_string().contains(&words), "{first}: {due}");
                }
                other => panic!("{first}: due first, not {other:?}"),
            }
        }
        net.drain_events().for_each(drop);
        net.catch_up().unwrap();
        let told: Vec<&str> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed { transition, .. } if transition == glaze => Some("Glaze failed"),
                Event::TryLaunched { .. } => Some("Charge tried"),
                Event::Landed { .. } => Some("Charge landed"),
                _ => None,
            })
            .collect();
        assert_eq!(
            told,
            ["Glaze failed", "Charge tried", "Charge landed"],
            "{first}"
        );

        // The same net, its token taken by a reservation as they come due.
        let mut inner = NetBuilder::new();
        a_try_and_a_deadline(&mut inner);
        let mut b = still();
        let [shop, moved] = ["Shop", "Moved"].map(|name| {
            let place = b.place_nested::<Net>(name);
            b.stepping(place, Stepping::Passive);
            place
        });
        b.seed(shop, [inner.build().unwrap()]);
        let carry = b
            .transition(
                "Carry",
                (TakeArc::new(shop).named("shop"),),
                (moved.named("moved").passing_on("shop"),),
                |shop: Lent<Net>| (shop.pass_on(),),
            )
            .waits_for_launch()
            .id();
        let mut net = b.build().unwrap();
        let token = net.tokens(shop.id()).next().unwrap().0;
        net.nested_scope(shop.id(), token, |nets| both_fired(nets[0].1, first))
            .unwrap();
        net.fire(carry).unwrap().expect("reserved");
        assert_eq!(net.advance().unwrap(), at, "{first}");
        let waits = match net.waiting() {
            Some(Waiting::Launch(launch)) => launch.clock.expect("and for the clock"),
            other => panic!("{first}: waits for the clock, not {other:?}"),
        };
        assert_eq!(
            (waits.at, waits.what),
            (at, DueKind::Deadline(of_glaze)),
            "{first}"
        );
    }
}

/// A net with a firing in flight is not at rest: a run given `until` on a
/// clock that stands still waits for the firing and does not advance to
/// its deadline, which only the holder's advance reaches; the firing lands,
/// and then the run advances to `until`.
#[test]
fn a_run_does_not_advance_to_the_deadline_of_a_firing_in_flight() {
    for mode in MODES {
        let gate = Gate::new();
        let (told, _heard) = mpsc::channel();
        let (mut net, _) = shop(
            Clock::simulated(nine()),
            Timing::after(secs(10)),
            HOUR,
            &gate,
            told,
        );
        let running = thread::spawn(move || {
            let until = Limits {
                until: Some(nine() + secs(60)),
                ..Limits::default()
            };
            let summary = drivers::run(&mut net, mode, until);
            (summary, net.now())
        });
        gate.arrivals(1);
        gate.open();
        let (summary, now) = within_patience("the run", move || running.join()).unwrap();
        let summary = summary.unwrap();
        assert_eq!(
            (summary.counts.landed, summary.counts.failed),
            (1, 0),
            "{mode:?}"
        );
        assert_eq!(now, nine() + secs(60), "{mode:?}");
    }
}

/// `Inbox [1] -Approve->`, going by a clock that stands still a day after
/// nine: `Approve` waits for its launch, and its one firing is reserved.
fn reserving() -> Net {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine() + secs(86_400)));
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1]);
    b.transition(
        "Approve",
        (TakeArc::new(inbox).named("inbox"),),
        (),
        |_: Lent<u32>| {},
    )
    .waits_for_launch();
    let mut net = b.build().unwrap();
    assert!(net.step().unwrap()[0].is_reserved());
    net
}

/// A net with a firing in flight or reserved, in it or in a net inside it,
/// does not come under another clock, as `set_clock` does not give it one:
/// as a subnet at the build or seeded, the build is refused,
/// `BuildError::InFlight`; put into a place, `NetError::InFlight`; handed
/// out by a transition function, the firing fails, its result refused; and
/// written by a function into a net its token carries, the write is
/// refused, the function told, and the firing fails as the function's,
/// whatever the function made of it. Nothing changes. Once the firing has
/// landed, the same net enters, and goes by the tree's clock.
#[test]
fn a_net_with_a_firing_in_flight_does_not_come_under_another_clock() {
    let elsewhere = nine() + secs(86_400);
    let gate = Gate::new();
    let (told, _heard) = mpsc::channel();
    let (mut dock, glaze) = shop(
        Clock::simulated(elsewhere),
        Timing::after(secs(300)),
        HOUR,
        &gate,
        told,
    );
    let firing = dock.fire_with(glaze, ROOM).unwrap().unwrap();
    gate.arrivals(1);
    assert!(matches!(
        dock.set_clock(Clock::simulated(nine())),
        Err(NetError::InFlight { .. })
    ));

    // A subnet in flight, and a seed reserved.
    let mut b = still();
    b.subnet_place("Dock", dock);
    match b.build() {
        Err(BuildError::InFlight {
            place,
            name,
            reserved: false,
            ..
        }) => assert_eq!((place.as_str(), name.as_str()), ("Dock", "Glaze")),
        other => panic!("refused, not {other:?}"),
    }
    let mut b = still();
    let ships = b.place_nested::<Net>("Ships");
    b.seed(ships, [reserving()]);
    match b.build() {
        Err(error @ BuildError::InFlight { reserved: true, .. }) => {
            let words = error.to_string();
            assert!(
                words.contains("\"Ships\"") && words.contains("\"Approve\""),
                "{words}"
            );
        }
        other => panic!("refused, not {other:?}"),
    }

    // Put into a place: refused, and nothing changes.
    let mut b = still();
    let berths = b.place_nested::<Net>("Ships");
    let mut tree = b.build().unwrap();
    tree.drain_events().for_each(drop);
    assert!(matches!(
        tree.try_put(berths, reserving()),
        Err(NetError::InFlight { reserved: true, .. })
    ));
    assert_eq!(tree.count(berths.id()), 0);
    assert_eq!(tree.drain_events().count(), 0, "nothing told");

    // Handed out by a transition function: its firing fails, the result
    // refused.
    let mut b = still();
    let order = b.place::<u32>("Order");
    let ships = b.place_nested::<Net>("Ships");
    b.seed(order, [1]);
    let make = b
        .transition(
            "Make",
            (TakeArc::new(order).named("order"),),
            (ships.named("ship"),),
            |_: Lent<u32>| (reserving(),),
        )
        .inline()
        .id();
    let mut maker = b.build().unwrap();
    let made = maker.fire(make).unwrap().expect("named");
    let failed = failure(made.outcome());
    assert_eq!(failed.kind, FailureKind::Unplaced, "{failed:?}");
    assert_eq!((count(&maker, "Order"), count(&maker, "Ships")), (1, 0));

    // Written by a transition function into the port of a net its token
    // carries: refused as the function writes it, and the firing fails as
    // the function's, though the function drops the refusal and returns.
    let mut harbour = NetBuilder::new();
    let berth = harbour.place_nested::<Net>("Berth");
    harbour.port(berth);
    let mut b = still();
    let harbours = b.place_nested::<Net>("Harbours");
    b.seed(harbours, [harbour.build().unwrap()]);
    let told = Arc::new(Mutex::new(None));
    let telling = Arc::clone(&told);
    let moor = b
        .transition(
            "Moor",
            (TakeArc::new(harbours).reaching(["Berth"]).named("harbour"),),
            (harbours.named("harbours").passing_on("harbour"),),
            move |harbour: Lent<Net>| {
                let berth = harbour.place_ref::<Net>("Berth").unwrap();
                let refused = harbour.net().put(berth, reserving());
                *telling.lock().unwrap() = Some(matches!(
                    refused,
                    Err(NetError::InFlight { reserved: true, .. })
                ));
                (harbour.pass_on(),)
            },
        )
        .inline()
        .id();
    let mut moorer = b.build().unwrap();
    let moored = moorer.fire(moor).unwrap().expect("named");
    assert_eq!(*told.lock().unwrap(), Some(true), "the function is told");
    let failed = failure(moored.outcome());
    assert_eq!(failed.kind, FailureKind::TransitionFunction, "{failed:?}");
    assert!(
        matches!(
            failed.error.downcast_ref::<NetError>(),
            Some(NetError::InFlight { reserved: true, .. })
        ),
        "{failed:?}"
    );
    let (_, moored) = moorer.tokens(harbours.id()).next().expect("put back");
    let moored = moored.downcast_ref::<Net>().unwrap();
    assert_eq!(count(moored, "Berth"), 0, "nothing written");

    // Landed, a net enters.
    gate.open();
    drop(firing);
    let (told, _heard) = mpsc::channel();
    let (mut dock, glaze) = shop(
        Clock::simulated(elsewhere),
        Timing::after(secs(300)),
        HOUR,
        &gate,
        told,
    );
    let firing = dock.fire_with(glaze, ROOM).unwrap().unwrap();
    assert!(dock.wait(&[firing]).unwrap()[0].landed());
    tree.try_put(berths, dock).expect("at rest, it enters");
    assert_eq!(tree.count(berths.id()), 1);
}

/// A net that comes in as a replacement, by the program or by a command, or
/// in a set of a place's tokens, is asked what a put's is: with a firing
/// reserved or in flight, going by another clock, it is refused in the
/// same words, and nothing changes.
#[test]
fn a_net_with_a_firing_reserved_comes_in_by_no_replacement() {
    use petritype::{Command, CommandError};

    let mut b = still();
    let berths = b.place_nested::<Net>("Ships");
    b.seed(berths, [NetBuilder::new().build().unwrap()]);
    let mut tree = b.build().unwrap();
    let (token, _) = tree.tokens(berths.id()).next().unwrap();
    let held = |tree: &Net| tree.nested(berths.id(), token).unwrap()[0].1.id();
    let before = held(&tree);
    tree.drain_events().for_each(drop);
    let put = tree.try_put(berths, reserving()).unwrap_err();
    assert!(matches!(put, NetError::InFlight { reserved: true, .. }));

    let replaced = tree.replace(berths, token, reserving()).unwrap_err();
    let commanded = match tree.apply(Command::replace(berths, token, reserving())) {
        Err(CommandError::Net(refused)) => refused,
        other => panic!("refused, not {other:?}"),
    };
    let set = tree.try_set_tokens(berths, [reserving()]).unwrap_err();
    for (route, refused) in [("replace", replaced), ("command", commanded), ("set", set)] {
        assert!(
            matches!(refused, NetError::InFlight { reserved: true, .. }),
            "{route}: {refused}"
        );
        assert_eq!(
            refused.to_string(),
            put.to_string(),
            "{route}: the same words"
        );
    }
    assert_eq!(
        tree.tokens(berths.id())
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        [token],
        "nothing changed"
    );
    assert_eq!(held(&tree), before, "the net it held");
    assert_eq!(tree.drain_events().count(), 0, "nothing told");
}
