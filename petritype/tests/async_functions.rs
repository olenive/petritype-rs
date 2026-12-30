//! Async functions: a transition's function whose call gives a future, which
//! a task of the program's executor runs to its end
//! (`NetBuilder::transition_async`).
//!
//! The executors are the two of `support::executors`: a pool with threads
//! of its own, and one the test polls by hand on its own thread. A function
//! is held by a `Signal` its future waits on, or by a `Gate` it blocks at
//! inside a step; real time is a `ManualTime` the test moves. Nothing
//! sleeps.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, ThreadId};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal};
use petritype::{
    AskFiring, BuildError, Clock, DeadlinePassed, Event, FailureKind, Firing, FiringFailed,
    FiringInfo, Launch, Lent, Loan, ManualTime, Net, NetBuilder, NetError, NoSpawner, Outcome,
    PassOnAll, PlaceRef, Placement, PlacementFunction, Priority, Reach, ReadArc, ReadLoan,
    SpawnRefused, Spawner, SurveyArc, TakeArc, TimedOut, Timing, TransitionId, WaitWouldBlock,
    Waited, control::Value,
};

use crate::support;
use support::executors::{ByHand, Dropped, Pool, Signal};
use support::gate::{Gate, Returns, patiently, within_patience};

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A net with `Inbox` holding `tokens` and `Fetch`, async, which waits for
/// `signal` and then puts out its token plus one, its real-time limit five
/// seconds of `hand`'s time.
struct Shop {
    net: Net,
    inbox: PlaceRef<u32>,
    out: PlaceRef<u32>,
    fetch: TransitionId,
    hand: ManualTime,
}

fn shop(tokens: &[u32], signal: &Signal) -> Shop {
    shop_with(tokens, signal, |_| {})
}

fn shop_with(
    tokens: &[u32],
    signal: &Signal,
    declare: impl FnOnce(&mut petritype::TransitionBuilder<'_>),
) -> Shop {
    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(inbox, tokens.iter().copied());
    let signal = signal.clone();
    let mut fetch = b.transition_async(
        "Fetch",
        (TakeArc::new(inbox).named("n"),),
        (out.named("out"),),
        move |n: Loan<u32>| {
            let signal = signal.clone();
            async move {
                signal.wait().await;
                (*n + 1,)
            }
        },
    );
    fetch.real_time_limit(secs(5));
    declare(&mut fetch);
    let fetch = fetch.id();
    Shop {
        net: b.build().expect("a well-formed net"),
        inbox,
        out,
        fetch,
        hand,
    }
}

fn failure(firing: &Firing) -> FiringFailed {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed.clone(),
        other => panic!("failed, not {other:?}"),
    }
}

fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(_, value)| *value.downcast_ref::<u32>().expect("a u32"))
        .collect()
}

// ----- where it runs ------------------------------------------------------------------

/// Each launch runs its function once, as a task on the executor given:
/// on the pool's threads, never on one of the library's or the caller's;
/// polled by hand, on the caller's.
#[test]
fn an_async_function_runs_as_a_task_on_the_executor_given() {
    let ran_on: Arc<Mutex<Vec<ThreadId>>> = Arc::default();
    let build = || {
        let ran = Arc::clone(&ran_on);
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1, 2, 3]);
        b.transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (out.named("out"),),
            move |n: Loan<u32>| {
                let ran = Arc::clone(&ran);
                async move {
                    ran.lock().unwrap().push(thread::current().id());
                    (*n * 10,)
                }
            },
        )
        .auto_concurrency(3);
        (b.build().unwrap(), out)
    };
    let here = thread::current().id();

    let pool = Pool::new(2);
    let (mut net, out) = build();
    net.set_spawner(pool.spawner()).unwrap();
    let firings = net.step().unwrap();
    assert_eq!(firings.len(), 3);
    patiently("the wait", &mut net, move |net| net.wait(&firings)).unwrap();
    // Landed as they came home, in wall-clock order.
    let mut landed = values(&net, out);
    landed.sort_unstable();
    assert_eq!(landed, [10, 20, 30]);
    let ran = std::mem::take(&mut *ran_on.lock().unwrap());
    assert_eq!(ran.len(), 3, "once per launch");
    let polled = pool.polled_on();
    assert!(
        ran.iter().all(|id| *id != here && polled.contains(id)),
        "on the pool's threads"
    );

    let by_hand = ByHand::new();
    let (mut net, out) = build();
    net.set_spawner(by_hand.spawner()).unwrap();
    let firings = net.step().unwrap();
    assert!(
        ran_on.lock().unwrap().is_empty(),
        "begun at the task's first step"
    );
    by_hand.run_until_stalled();
    assert_eq!(net.catch_up().unwrap(), firings);
    assert_eq!(values(&net, out), [10, 20, 30]);
    assert_eq!(*ran_on.lock().unwrap(), [here, here, here]);
}

/// An async function takes no thread: a step with a thread limit of one
/// launches every firing its auto-concurrency lets in, none waits for a
/// thread, and no thread is in use. A function on a thread beside it is
/// held to the one thread.
#[test]
fn async_firings_count_against_auto_concurrency_alone() {
    let signal = Signal::new();
    let mut k = shop_with(&[1, 2, 3, 4], &signal, |fetch| {
        fetch.auto_concurrency(3);
    });
    let by_hand = ByHand::new();
    k.net.set_spawner(by_hand.spawner()).unwrap();
    let one = Launch {
        threads: Some(NonZeroUsize::MIN),
        wait: false,
    };
    let firings = k.net.step_with(one).unwrap();
    assert_eq!(
        firings.len(),
        3,
        "auto-concurrency, not the thread, holds them"
    );
    assert!(k.net.threads_in_use().is_empty());
    assert!(!k.net.is_waiting_for_thread(k.fetch));
    by_hand.run_until_stalled();
    assert_eq!(signal.arrived(), 3);
    signal.give();
    by_hand.run_until_stalled();
    assert_eq!(k.net.catch_up().unwrap(), firings);
    assert_eq!(values(&k.net, k.out), [2, 3, 4]);
}

// ----- refused when the net is built --------------------------------------------------

#[test]
fn an_async_function_inline_shared_or_reaching_is_refused_when_built() {
    let refusal = |declare: &dyn Fn(&mut petritype::TransitionBuilder<'_>)| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let mut fetch = b.transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (),
            |_: Loan<u32>| async {},
        );
        declare(&mut fetch);
        b.build().expect_err("refused")
    };
    let inline = refusal(&|fetch| {
        fetch.inline();
    });
    assert!(
        matches!(&inline, BuildError::AsyncRefused { transition, arc: None, .. } if transition == "Fetch"),
        "{inline:?}"
    );
    assert_eq!(
        inline.to_string(),
        "transition \"Fetch\" is async, and an async function is never inline: its task runs on \
         the executor its net is handed"
    );
    let shared = refusal(&|fetch| {
        fetch.per_thread(4);
    });
    assert!(matches!(shared, BuildError::AsyncRefused { arc: None, .. }));
    assert!(
        shared.to_string().contains("leave per_thread at 1"),
        "{shared}"
    );

    for cancels in [false, true] {
        let mut inner = NetBuilder::new();
        inner.place::<u32>("Slots");
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [inner.build().unwrap()]);
        let arc = if cancels {
            TakeArc::new(yard).cancels_reserved()
        } else {
            TakeArc::new(yard).reaching([Reach::new("Slots")])
        };
        b.transition_async("Visit", (arc.named("yard"),), (), |_: Loan<Net>| async {});
        let refused = b.build().expect_err("refused");
        assert!(
            matches!(&refused, BuildError::AsyncRefused { arc: Some(arc), .. } if arc == "yard"),
            "{refused:?}"
        );
        assert!(
            refused
                .to_string()
                .contains("does not yet reach into the nets"),
            "{refused}"
        );
    }
}

// ----- launched through the spawner, or refused ---------------------------------------

/// With no spawner, a launch of an async function is refused before it takes
/// anything: a named fire, an unnamed fire, a step and a run each meet
/// `NoSpawner`, the token stays, no firing is counted and no id spent.
#[test]
fn a_launch_with_no_spawner_is_refused_and_takes_nothing() {
    let signal = Signal::new();
    let mut k = shop(&[7], &signal);
    let (counts, next) = (k.net.counts(), k.net.next_firing_id());
    let unchanged = |net: &Net| {
        assert_eq!(values(net, k.inbox), [7], "the token stayed");
        assert_eq!((net.counts(), net.next_firing_id()), (counts, next));
        assert!(net.in_flight().is_empty());
    };

    let named = k.net.fire(k.fetch).expect_err("no spawner");
    let NetError::NoSpawner(refused) = &named else {
        panic!("{named:?}")
    };
    assert_eq!(
        (refused.transition, refused.name.as_str()),
        (k.fetch, "Fetch")
    );
    assert_eq!(refused.refused, None);
    assert_eq!(
        named.to_string(),
        "transition \"Fetch\" cannot launch: its function is async, and its tree has no \
         spawner to hand its task to: give the outermost net one with Net::set_spawner"
    );
    unchanged(&k.net);
    assert!(matches!(k.net.fire(None), Err(NetError::NoSpawner(_))));
    unchanged(&k.net);
    assert!(matches!(k.net.step(), Err(NetError::NoSpawner(_))));
    unchanged(&k.net);
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let run = drivers::run(&mut k.net, mode, Limits::default());
        assert!(
            matches!(run, Err(DriverError::NoSpawner { ref error, .. }) if error.transition == k.fetch),
            "{mode:?}: {run:?}"
        );
        unchanged(&k.net);
    }

    // Given one, the same launch goes ahead; cleared, it is refused again.
    let by_hand = ByHand::new();
    k.net.set_spawner(by_hand.spawner()).unwrap();
    k.net.clear_spawner().unwrap();
    assert!(matches!(k.net.fire(k.fetch), Err(NetError::NoSpawner(_))));
    k.net.set_spawner(by_hand.spawner()).unwrap();
    assert!(k.net.fire(k.fetch).unwrap().is_some());
}

/// A spawner that refuses the task refuses the launch, nothing taken, saying
/// why.
#[test]
fn a_spawner_that_refuses_the_task_refuses_the_launch() {
    let signal = Signal::new();
    let mut k = shop(&[7], &signal);
    k.net
        .set_spawner(Spawner::on_own_threads(|_| {
            Err(SpawnRefused {
                reason: "the runtime is shutting down".to_owned(),
            })
        }))
        .unwrap();
    let refused = k.net.fire(k.fetch).expect_err("refused");
    assert!(
        matches!(&refused, NetError::NoSpawner(NoSpawner { refused: Some(why), .. })
            if why.reason == "the runtime is shutting down"),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "transition \"Fetch\" cannot launch: its function is async, and its spawner refused its \
         task: the runtime is shutting down"
    );
    assert_eq!(values(&k.net, k.inbox), [7]);
    assert_eq!(k.net.counts().launched, 0);
}

/// A reservation of an async transition needs no spawner; its launch does.
#[test]
fn a_reservation_needs_no_spawner_until_its_launch() {
    let signal = Signal::new();
    let mut k = shop_with(&[7], &signal, |fetch| {
        fetch.waits_for_launch();
    });
    let reserved = k.net.fire(k.fetch).unwrap().expect("reserved");
    assert!(reserved.is_reserved());
    assert!(matches!(
        k.net.launch(reserved.id(), Value::None),
        Err(NetError::NoSpawner(_))
    ));
    assert!(reserved.is_reserved(), "the reservation stands");
    let by_hand = ByHand::new();
    k.net.set_spawner(by_hand.spawner()).unwrap();
    let launched = k.net.launch(reserved.id(), Value::None).unwrap();
    assert_eq!(launched, reserved);
    signal.give();
    by_hand.run_until_stalled();
    assert_eq!(k.net.catch_up().unwrap(), [reserved]);
    assert_eq!(values(&k.net, k.out), [8]);
}

// ----- the first step, and stopping ---------------------------------------------------

/// A firing that ends before its task's first step never runs its function:
/// cancelled, or out of time before the executor polls it.
#[test]
fn a_firing_that_ends_before_its_first_step_never_runs_its_function() {
    let called = Arc::new(AtomicUsize::new(0));
    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1, 2]);
    let calls = Arc::clone(&called);
    let fetch = b
        .transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (),
            move |_: Loan<u32>| {
                calls.fetch_add(1, Ordering::SeqCst);
                async {}
            },
        )
        .real_time_limit(secs(5))
        .id();
    let mut net = b.build().unwrap();
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();

    let cancelled = net.fire(fetch).unwrap().unwrap();
    assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&cancelled));
    assert_eq!(failure(&cancelled).kind, FailureKind::Cancelled);

    let late = net.fire(fetch).unwrap().unwrap();
    hand.move_on(secs(6));
    by_hand.run_until_stalled();
    assert_eq!(by_hand.tasks(), 0, "each task ended at its first step");
    assert_eq!(called.load(Ordering::SeqCst), 0, "no function was called");
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&late));
    let failed = failure(&late);
    assert_eq!(failed.kind, FailureKind::TimedOut);
    let timed_out = failed.error.downcast_ref::<TimedOut>().unwrap();
    assert!(!timed_out.begun && !timed_out.abandoned);
    assert!(net.abandoned().is_empty());
    assert_eq!(values(&net, inbox), [1, 2], "both tokens back");
}

/// Past its real-time limit an async function runs on until a call notices;
/// that call fails the firing as timed out and stops the function, which
/// is waiting: its future is dropped at once, its `Drop` runs, none of its
/// code after the wait runs, and nothing is abandoned.
#[test]
fn past_its_limit_a_waiting_function_is_stopped_at_the_next_call() {
    let signal = Signal::new();
    let dropped = Arc::new(AtomicBool::new(false));
    let after = Arc::new(AtomicBool::new(false));
    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [7]);
    let (waits, drops, carries_on) = (signal.clone(), Arc::clone(&dropped), Arc::clone(&after));
    let fetch = b
        .transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (),
            move |n: Loan<u32>| {
                let (signal, dropped, after) = (waits.clone(), drops.clone(), carries_on.clone());
                async move {
                    let _guard = Dropped(dropped);
                    signal.wait().await;
                    after.store(true, Ordering::SeqCst);
                    drop(n);
                }
            },
        )
        .real_time_limit(secs(5))
        .id();
    let mut net = b.build().unwrap();
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();

    let firing = net.fire(fetch).unwrap().unwrap();
    by_hand.run_until_stalled();
    assert_eq!(signal.arrived(), 1, "it waits");
    hand.move_on(secs(6));
    assert!(
        firing.outcome().is_none(),
        "no timer of the library's notices"
    );
    assert!(!dropped.load(Ordering::SeqCst));

    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TimedOut);
    let timed_out = failed.error.downcast_ref::<TimedOut>().unwrap();
    assert!(timed_out.begun && !timed_out.abandoned);
    assert_eq!(
        timed_out.to_string(),
        "firing 1 of transition \"Fetch\" ran out of its real_time_limit of 5 s: its async \
         function was stopped, and nothing runs on"
    );
    assert!(
        dropped.load(Ordering::SeqCst),
        "its future was dropped at once"
    );
    assert!(net.abandoned().is_empty(), "nothing runs on");
    assert_eq!(values(&net, inbox), [7], "its token is back, and free");
    assert!(net.transition_status(fetch).unwrap().enabled);

    signal.give();
    by_hand.run_until_stalled();
    assert_eq!(by_hand.tasks(), 0, "the task ended");
    assert!(
        !after.load(Ordering::SeqCst),
        "none of its code ran after the stop"
    );
}

/// A function stopped while inside a step, which blocks its executor's
/// thread, is abandoned until that step returns: a fire beside it is
/// refused, its token stays in use, and `FunctionReturned` is told once the
/// step returns and the task lets go, `wake_on_return` called for it.
#[test]
fn a_function_stopped_inside_a_step_is_abandoned_until_the_step_returns() {
    let gate = Gate::new();
    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let jobs = b.place::<u32>("Jobs");
    let config = b.place::<u32>("Config");
    let out = b.place::<u32>("Out");
    b.seed(jobs, [1, 2]);
    b.seed(config, [10]);
    let held = gate.clone();
    let slow = b
        .transition_async(
            "Slow",
            (
                TakeArc::new(jobs).named("job"),
                ReadArc::new(config).named("config"),
            ),
            (out.named("out"),),
            move |job: Loan<u32>, config: ReadLoan<u32>| {
                let gate = held.clone();
                async move {
                    gate.pass();
                    (*job + *config,)
                }
            },
        )
        .real_time_limit(secs(5))
        .id();
    let take_config = b
        .transition(
            "TakeConfig",
            (TakeArc::new(config).named("config"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();

    let firing = net.fire(slow).unwrap().unwrap();
    gate.arrivals(1);
    hand.move_on(secs(6));
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    let failed = failure(&firing);
    let timed_out = failed.error.downcast_ref::<TimedOut>().unwrap();
    assert!(timed_out.abandoned, "inside its step: abandoned");
    assert_eq!(net.abandoned().len(), 1);
    assert!(matches!(
        net.fire(take_config),
        Err(NetError::FunctionStillRunning(_))
    ));
    assert_eq!(values(&net, jobs), [1, 2], "its token is back");

    net.record_events(true);
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::FunctionReturned { firing: id, .. } if *id == firing.id())),
        "{events:?}"
    );
    assert!(net.abandoned().is_empty());
    assert!(
        net.fire(take_config).unwrap().is_some(),
        "the token read is free"
    );
}

/// Past its deadline on the net's clock: `advance` alone fails nothing; the
/// next call fails the firing as past its deadline and stops the function.
#[test]
fn past_its_deadline_the_next_call_stops_the_function() {
    let signal = Signal::new();
    let dropped = Arc::new(AtomicBool::new(false));
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [7]);
    let (waits, drops) = (signal.clone(), Arc::clone(&dropped));
    let fetch = b
        .transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (),
            move |n: Loan<u32>| {
                let (signal, dropped) = (waits.clone(), drops.clone());
                async move {
                    let _guard = Dropped(dropped);
                    signal.wait().await;
                    drop(n);
                }
            },
        )
        .net_time_deadline(Timing::after(secs(60)))
        .id();
    let mut net = b.build().unwrap();
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();

    let firing = net.fire(fetch).unwrap().unwrap();
    by_hand.run_until_stalled();
    assert_eq!(
        net.advance().unwrap(),
        start() + secs(60),
        "to its deadline"
    );
    assert!(firing.outcome().is_none(), "advance fails nothing");
    assert!(!dropped.load(Ordering::SeqCst));
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::DeadlinePassed);
    let passed = failed.error.downcast_ref::<DeadlinePassed>().unwrap();
    assert!(passed.begun && !passed.abandoned);
    assert!(
        passed
            .to_string()
            .ends_with("its async function was stopped, and nothing runs on")
    );
    assert!(dropped.load(Ordering::SeqCst));
    assert!(net.abandoned().is_empty());
}

/// `cancel_in_flight` stops every async function: each firing fails as
/// cancelled, its tokens back, each future dropped.
#[test]
fn cancel_in_flight_stops_every_async_function() {
    let signal = Signal::new();
    let mut k = shop_with(&[1, 2, 3], &signal, |fetch| {
        fetch.auto_concurrency(3);
    });
    let pool = Pool::new(2);
    k.net.set_spawner(pool.spawner()).unwrap();
    let firings = k.net.step().unwrap();
    signal.arrivals(3);
    // Between steps: a function cancelled inside one is abandoned until the
    // step returns.
    pool.steps_end();
    let ended = k.net.cancel_in_flight();
    assert_eq!(ended, firings);
    assert!(
        firings
            .iter()
            .all(|firing| failure(firing).kind == FailureKind::Cancelled)
    );
    assert_eq!(values(&k.net, k.inbox), [1, 2, 3]);
    assert!(k.net.abandoned().is_empty());
    signal.give();
}

/// The executor lets go of a task, as a runtime that shuts down does: the
/// next call fails the firing as cancelled, its token back, with no further
/// try whatever tries remain, and a run ends with it, since no cancel was
/// asked for, in the executor's words, which the run's sweep of the firing
/// tells as a landing does.
#[test]
fn a_task_its_executor_lets_go_of_fails_its_firing_as_cancelled() {
    let signal = Signal::new();
    let mut k = shop_with(&[7], &signal, |fetch| {
        fetch
            .tries(3)
            .wait_between_tries(Timing::after(Duration::ZERO));
    });
    let by_hand = ByHand::new();
    k.net.set_spawner(by_hand.spawner()).unwrap();
    let firing = k.net.fire(k.fetch).unwrap().unwrap();
    by_hand.run_until_stalled();
    by_hand.let_go_of_all();
    assert_eq!(k.net.catch_up().unwrap(), std::slice::from_ref(&firing));
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::Cancelled);
    assert_eq!(failed.error.to_string(), LET_GO);
    assert!(k.net.firings_between_tries().is_empty(), "no further try");
    assert_eq!(values(&k.net, k.inbox), [7]);

    // A run ends with it, whichever way it runs. Nothing but that ends it:
    // it runs on a thread of its own, so that a run that stalls, in either
    // mode, fails the test rather than hang it.
    let Shop { mut net, inbox, .. } = k;
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let pool = Arc::new(Pool::new(1));
        net.set_spawner(pool.spawner()).unwrap();
        let arrived = signal.arrived();
        let (waits, shuts_down) = (signal.clone(), Arc::clone(&pool));
        let shutting = thread::spawn(move || {
            waits.arrivals(arrived + 1);
            shuts_down.let_go_of_all();
        });
        let (run, ran) = within_patience(&format!("the {mode:?} run"), move || {
            let run = drivers::run_indefinitely(&mut net, mode, None, &RunSignal::new(), |_| {});
            (run, net)
        });
        net = ran;
        shutting.join().unwrap();
        // Told in the executor's own words, as a call that lands tells it,
        // not as a firing dropped.
        assert!(
            matches!(&run, Err(DriverError::FiringFailed { error, .. })
                if error.kind == FailureKind::Cancelled && error.error_text() == LET_GO),
            "{mode:?}: {run:?}"
        );
        assert_eq!(values(&net, inbox), [7]);
    }
}

/// What a firing whose async function's executor let go of its task fails
/// with, however it is ended.
const LET_GO: &str =
    "the executor of its async function let go of its task before the function returned";

/// What a future holds to run code of the program's as it is dropped.
struct OnDrop(Option<Box<dyn FnOnce() + Send>>);

impl Drop for OnDrop {
    fn drop(&mut self) {
        if let Some(then) = self.0.take() {
            then();
        }
    }
}

/// A wait finds a firing ended whose task the executor let go of on
/// another thread, though the task let go of the firing after the wait's
/// sweep had looked at it and before the wait asked to be told: here, as
/// the sweep stops another firing's function at its limit, whose future's
/// drop lets the task go on and waits until it has let go.
#[test]
fn a_wait_finds_a_task_let_go_of_between_its_look_and_its_asking() {
    use std::pin::Pin;
    use std::task::{Context, Waker};

    use petritype::FiringTask;

    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    let other = b.place::<u32>("Other");
    b.seed(inbox, [7]);
    b.seed(other, [8]);
    // Fetch's future, dropped as its task is let go of, waits at `held`.
    let held = Gate::new();
    let at = held.clone();
    let fetch = b
        .transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (),
            move |n: Loan<u32>| {
                let at = at.clone();
                let waits = OnDrop(Some(Box::new(move || at.pass())));
                async move {
                    let _held = (waits, n);
                    std::future::pending::<()>().await;
                }
            },
        )
        .real_time_limit(secs(60))
        .id();
    let (gone, went) = mpsc::channel::<()>();
    let went = Arc::new(Mutex::new(went));
    let opens = held.clone();
    let slow = b
        .transition_async(
            "Slow",
            (TakeArc::new(other).named("n"),),
            (),
            move |n: Loan<u32>| {
                let (opens, went) = (opens.clone(), Arc::clone(&went));
                let lets_go_on = OnDrop(Some(Box::new(move || {
                    opens.open();
                    let _ = went.lock().unwrap().recv_timeout(support::gate::PATIENCE);
                })));
                async move {
                    let _held = (lets_go_on, n);
                    std::future::pending::<()>().await;
                }
            },
        )
        .real_time_limit(secs(5))
        .id();
    let mut net = b.build().unwrap();
    let tasks: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
    let keeps = Arc::clone(&tasks);
    net.set_spawner(Spawner::on_own_threads(move |task| {
        keeps.lock().unwrap().push(task);
        Ok(())
    }))
    .unwrap();

    let fetching = net.fire(fetch).unwrap().unwrap();
    let slowing = net.fire(slow).unwrap().unwrap();
    let mut tasks = std::mem::take(&mut *tasks.lock().unwrap());
    for task in &mut tasks {
        let polled = Pin::new(task).poll(&mut Context::from_waker(Waker::noop()));
        assert!(polled.is_pending(), "each function waits");
    }
    let fetch_task = tasks.remove(0);
    let letting_go = thread::spawn(move || {
        drop(fetch_task);
        let _ = gone.send(());
    });
    held.arrivals(1);
    hand.move_on(secs(6));

    // On a thread of its own, so that a wait that is never told fails the
    // test rather than hang it.
    let (answer, answered) = mpsc::channel();
    let waiting = fetching.clone();
    thread::spawn(move || {
        let waited = net.wait(std::slice::from_ref(&waiting));
        let _ = answer.send((waited.is_ok(), net));
    });
    let (waited, net) = answered
        .recv_timeout(support::gate::PATIENCE)
        .expect("the wait ends");
    letting_go.join().unwrap();
    assert!(waited);
    assert_eq!(failure(&fetching).kind, FailureKind::Cancelled);
    assert_eq!(failure(&slowing).kind, FailureKind::TimedOut);
    assert_eq!(values(&net, inbox), [7]);
    assert_eq!(values(&net, other), [8]);
}

/// On an executor of the calling thread, a wait for a firing whose task
/// the executor let go of on another thread waits while that thread lets
/// go of it, since nothing need run the task, and finds the firing
/// cancelled. Here the task's future, dropped, holds it marked let go of
/// from before the wait; the wait's first sweep stops another function,
/// whose drop moves the time past a third's limit, so that the wait looks
/// again rather than sleep, and its second sweep stops the third, whose
/// drop lets the task finish letting go and waits until it has.
#[test]
fn a_wait_waits_for_a_task_being_let_go_of_on_another_thread() {
    use std::pin::Pin;
    use std::task::{Context, Waker};

    use petritype::FiringTask;

    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    let first = b.place::<u32>("First");
    let second = b.place::<u32>("Second");
    b.seed(inbox, [7]);
    b.seed(first, [8]);
    b.seed(second, [9]);
    // Fetch's future, dropped as its task is let go of, waits at `held`.
    let held = Gate::new();
    let at = held.clone();
    let fetch = b
        .transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (),
            move |n: Loan<u32>| {
                let at = at.clone();
                let waits = OnDrop(Some(Box::new(move || at.pass())));
                async move {
                    let _held = (waits, n);
                    std::future::pending::<()>().await;
                }
            },
        )
        .real_time_limit(secs(60))
        .id();
    // Stopped by the wait's first sweep, Soon moves the time past Later's
    // limit.
    let moves = hand.clone();
    let soon = b
        .transition_async(
            "Soon",
            (TakeArc::new(first).named("n"),),
            (),
            move |n: Loan<u32>| {
                let moves = moves.clone();
                let moves_on = OnDrop(Some(Box::new(move || moves.move_on(secs(5)))));
                async move {
                    let _held = (moves_on, n);
                    std::future::pending::<()>().await;
                }
            },
        )
        .real_time_limit(secs(5))
        .id();
    // Stopped by the second, Later lets Fetch's task go on.
    let (gone, went) = mpsc::channel::<()>();
    let went = Arc::new(Mutex::new(went));
    let opens = held.clone();
    let later = b
        .transition_async(
            "Later",
            (TakeArc::new(second).named("n"),),
            (),
            move |n: Loan<u32>| {
                let (opens, went) = (opens.clone(), Arc::clone(&went));
                let lets_go_on = OnDrop(Some(Box::new(move || {
                    opens.open();
                    let _ = went.lock().unwrap().recv_timeout(support::gate::PATIENCE);
                })));
                async move {
                    let _held = (lets_go_on, n);
                    std::future::pending::<()>().await;
                }
            },
        )
        .real_time_limit(secs(10))
        .id();
    let mut net = b.build().unwrap();
    let tasks: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
    let keeps = Arc::clone(&tasks);
    net.set_spawner(Spawner::on_calling_thread(move |task| {
        keeps.lock().unwrap().push(task);
        Ok(())
    }))
    .unwrap();

    let fetching = net.fire(fetch).unwrap().unwrap();
    let soon_firing = net.fire(soon).unwrap().unwrap();
    let later_firing = net.fire(later).unwrap().unwrap();
    let mut tasks = std::mem::take(&mut *tasks.lock().unwrap());
    for task in &mut tasks {
        let polled = Pin::new(task).poll(&mut Context::from_waker(Waker::noop()));
        assert!(polled.is_pending(), "each function waits");
    }
    let fetch_task = tasks.remove(0);
    let letting_go = thread::spawn(move || {
        drop(fetch_task);
        let _ = gone.send(());
    });
    held.arrivals(1);
    hand.move_on(secs(6));

    // On a thread of its own, so that a wait that is never told fails the
    // test rather than hang it.
    let (answer, answered) = mpsc::channel();
    let waiting = fetching.clone();
    thread::spawn(move || {
        let waited = net.wait(std::slice::from_ref(&waiting));
        let _ = answer.send((waited, net));
    });
    let answer = answered.recv_timeout(support::gate::PATIENCE);
    // A wait that answered while the task was held leaves it to go on.
    held.open();
    letting_go.join().unwrap();
    let (waited, net) = answer.expect("the wait ends");
    let waited = waited.expect("the wait waits");
    assert!(
        matches!(&waited[..], [Waited::Ended(Outcome::Failed(failed))]
            if failed.kind == FailureKind::Cancelled),
        "{waited:?}"
    );
    assert!(
        failure(&fetching)
            .error
            .to_string()
            .contains("let go of its task")
    );
    assert_eq!(failure(&soon_firing).kind, FailureKind::TimedOut);
    assert_eq!(failure(&later_firing).kind, FailureKind::TimedOut);
    assert_eq!(values(&net, inbox), [7]);
    assert_eq!(values(&net, first), [8]);
    assert_eq!(values(&net, second), [9]);
}

/// Each try is a new task, handed its token afresh; a try stopped at its
/// limit while waiting is tried again, and the next lands.
#[test]
fn each_try_is_a_new_task_and_a_try_stopped_at_its_limit_tries_again() {
    let handed: Arc<Mutex<Vec<u32>>> = Arc::default();
    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [7]);
    let first = Signal::new();
    let (seen, waits) = (Arc::clone(&handed), first.clone());
    let fetch = b
        .transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"), AskFiring),
            (out.named("out").passing_on("n"),),
            move |n: Loan<u32>, firing: FiringInfo| {
                let (seen, first) = (Arc::clone(&seen), waits.clone());
                async move {
                    seen.lock().unwrap().push(*n);
                    if firing.id().get() == 1 && seen.lock().unwrap().len() == 1 {
                        first.wait().await;
                    }
                    (n.pass_on(),)
                }
            },
        )
        .real_time_limit(secs(5))
        .tries(2)
        .wait_between_tries(Timing::after(Duration::ZERO))
        .id();
    let mut net = b.build().unwrap();
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();

    let firing = net.fire(fetch).unwrap().unwrap();
    by_hand.run_until_stalled();
    assert_eq!(by_hand.tasks(), 1);
    hand.move_on(secs(6));
    // The call stops the first try, which goes between tries, and launches
    // the next, a new task.
    net.catch_up().unwrap();
    assert!(firing.outcome().is_none());
    assert_eq!(
        by_hand.tasks(),
        2,
        "the first, stopped, and the second, its next try"
    );
    by_hand.run_until_stalled();
    assert_eq!(by_hand.tasks(), 0);
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    assert!(firing.outcome().unwrap().landed());
    assert_eq!(
        *handed.lock().unwrap(),
        [7, 7],
        "each try handed its token afresh"
    );
    assert_eq!(values(&net, out), [7]);
}

/// A try stopped at its limit inside a step goes between tries with its
/// function abandoned: the token it read stays in use until the step
/// returns and its task lets go, then comes free at a call.
#[test]
fn a_try_stopped_in_its_step_and_gone_between_tries_keeps_its_tokens_in_use() {
    let gate = Gate::new();
    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let jobs = b.place::<u32>("Jobs");
    let config = b.place::<u32>("Config");
    b.seed(jobs, [1]);
    b.seed(config, [10]);
    let held = gate.clone();
    let slow = b
        .transition_async(
            "Slow",
            (
                TakeArc::new(jobs).named("job"),
                ReadArc::new(config).named("config"),
            ),
            (),
            move |_: Loan<u32>, _: ReadLoan<u32>| {
                let gate = held.clone();
                async move { gate.pass() }
            },
        )
        .real_time_limit(secs(5))
        .tries(2)
        .wait_between_tries(Timing::after(secs(3600)))
        .id();
    let mut net = b.build().unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);

    let firing = net.fire(slow).unwrap().unwrap();
    gate.arrivals(1);
    hand.move_on(secs(6));
    net.catch_up().unwrap();
    assert!(firing.is_between_tries());
    assert_eq!(net.abandoned().len(), 1, "its try runs on in its step");
    // Cancelled between tries, the firing puts its tokens back, which the
    // stopped try's task keeps in use.
    net.cancel(firing.id()).unwrap();
    assert_eq!(failure(&firing).kind, FailureKind::Cancelled);
    assert_eq!(values(&net, jobs), [1]);
    let status = net.transition_status(slow).unwrap();
    assert_eq!(status.enabling_degree, 0);
    assert!(status.waiting_for_free_token);
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty());
    assert_eq!(
        net.transition_status(slow).unwrap().enabling_degree,
        1,
        "free once the task let go"
    );
}

/// The placement function runs in the function's task, right after its
/// value is ready, and not at all when the function fails.
#[test]
fn the_placement_function_runs_in_the_task() {
    let ran_on: Arc<Mutex<Vec<ThreadId>>> = Arc::default();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let even = b.place::<u32>("Even");
    let odd = b.place::<u32>("Odd");
    b.seed(inbox, [1, 2, 3]);
    let ran = Arc::clone(&ran_on);
    let arcs = (even.named("even").at_most(1), odd.named("odd").at_most(1));
    let (to_even, to_odd) = (arcs.0.arc_ref(), arcs.1.arc_ref());
    let sort = b
        .transition_async(
            "Sort",
            (TakeArc::new(inbox).named("n"),),
            arcs,
            (|n: Loan<u32>| async move {
                if *n == 3 {
                    return Err(std::fmt::Error);
                }
                Ok(*n)
            })
            .placement_function("by_parity", move |n: u32| {
                ran.lock().unwrap().push(thread::current().id());
                let arc = if n.is_multiple_of(2) {
                    &to_even
                } else {
                    &to_odd
                };
                Placement::new().along(arc, n)
            }),
        )
        .id();
    let mut net = b.build().unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let mut outcomes = Vec::new();
    for _ in 0..3 {
        let firing = patiently("the fire", &mut net, move |net| {
            net.fire_with(sort, Launch::WAIT)
        })
        .unwrap()
        .unwrap();
        outcomes.push(firing.outcome().unwrap().landed());
    }
    assert_eq!(outcomes, [true, true, false]);
    assert_eq!((values(&net, even), values(&net, odd)), (vec![2], vec![1]));
    let ran = ran_on.lock().unwrap();
    assert_eq!(ran.len(), 2, "not for the function that failed");
    assert!(ran.iter().all(|id| pool.polled_on().contains(id)));
}

/// A panic of the placement function in the task fails the firing of its
/// own kind, its token back, and a panic of the function before it of the
/// function's, for a future that gives its value plainly and one that gives
/// it in an `Ok`.
#[test]
fn a_panic_of_the_placement_function_in_the_task_fails_the_firing_of_its_own_kind() {
    let cases = [
        (3, FailureKind::PlacementFunction, "no arc for 3"),
        (4, FailureKind::TransitionFunction, "no 4 today"),
    ];
    for fallible in [false, true] {
        for (n, kind, message) in cases {
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            let out = b.place::<u32>("Out");
            b.seed(inbox, [n]);
            let to_out = out.named("out");
            let along = to_out.arc_ref();
            let place = move |n: u32| {
                assert_ne!(n, 3, "no arc for 3");
                Placement::new().along(&along, n)
            };
            let get = |n: u32| {
                assert_ne!(n, 4, "no 4 today");
                n
            };
            let inputs = (TakeArc::new(inbox).named("n"),);
            let sort = if fallible {
                b.transition_async(
                    "Sort",
                    inputs,
                    (to_out,),
                    (move |n: Loan<u32>| async move { Ok::<_, std::fmt::Error>(get(*n)) })
                        .placement_function("by_number", place),
                )
                .id()
            } else {
                b.transition_async(
                    "Sort",
                    inputs,
                    (to_out,),
                    (move |n: Loan<u32>| async move { get(*n) })
                        .placement_function("by_number", place),
                )
                .id()
            };
            let mut net = b.build().unwrap();
            let pool = Pool::new(1);
            net.set_spawner(pool.spawner()).unwrap();
            let firing = patiently("the fire", &mut net, move |net| {
                net.fire_with(sort, Launch::WAIT)
            })
            .unwrap()
            .unwrap();
            let failed = failure(&firing);
            let case = format!("fallible {fallible}, {n}");
            assert_eq!(failed.kind, kind, "{case}");
            let panicked = failed
                .error
                .downcast_ref::<petritype::Panicked>()
                .expect("a panic");
            assert!(panicked.message.contains(message), "{case}: {panicked}");
            assert_eq!(values(&net, inbox), [n], "{case}");
        }
    }
}

/// A function that blocks its executor's thread past its limit, which no
/// call can notice meanwhile, fails as timed out when it returns, its
/// result refused.
#[test]
fn a_function_that_blocks_its_executor_past_its_limit_ends_late() {
    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [7]);
    let moves = hand.clone();
    let fetch = b
        .transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (out.named("out"),),
            move |n: Loan<u32>| {
                let hand = moves.clone();
                async move {
                    // Blocks the executor's only thread past its limit.
                    hand.move_on(secs(6));
                    (*n,)
                }
            },
        )
        .real_time_limit(secs(5))
        .id();
    let mut net = b.build().unwrap();
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();
    let firing = net.fire(fetch).unwrap().unwrap();
    by_hand.run_until_stalled();
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    let failed = failure(&firing);
    let timed_out = failed.error.downcast_ref::<TimedOut>().unwrap();
    assert!(timed_out.begun && !timed_out.abandoned);
    assert!(
        timed_out
            .to_string()
            .ends_with("it ended late, and its result is refused"),
        "{timed_out}"
    );
    assert_eq!(net.count(out.id()), 0, "its result refused");
    assert_eq!(values(&net, inbox), [7]);
}

/// A loan moved out of the future keeps its token in use until it is
/// dropped: here a read loan sent to the test, after its firing landed.
#[test]
fn a_loan_moved_out_of_the_future_keeps_its_token_in_use() {
    let (send, loans) = mpsc::channel::<ReadLoan<u32>>();
    let send = Mutex::new(send);
    let mut b = NetBuilder::new();
    let config = b.place::<u32>("Config");
    let gauge = b.place::<u32>("Gauge");
    b.seed(config, [10]);
    b.seed(gauge, [1]);
    let peek = b
        .transition_async(
            "Peek",
            (
                TakeArc::new(gauge).named("gauge"),
                ReadArc::new(config).named("config"),
            ),
            (),
            move |_: Loan<u32>, config: ReadLoan<u32>| {
                let _ = send.lock().unwrap().send(config);
                async {}
            },
        )
        .id();
    let take_config = b
        .transition(
            "TakeConfig",
            (TakeArc::new(config).named("config"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let mut net = b.build().unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let firing = patiently("the fire", &mut net, move |net| {
        net.fire_with(peek, Launch::WAIT)
    })
    .unwrap()
    .unwrap();
    assert!(firing.outcome().unwrap().landed());
    let kept = loans
        .recv_timeout(support::gate::PATIENCE)
        .expect("the future sent its loan");
    assert_eq!(kept, 10);
    assert!(
        matches!(net.fire(take_config), Err(NetError::TokensBeingRead { .. })),
        "the loan kept keeps its token in use"
    );
    drop(kept);
    assert!(net.fire(take_config).unwrap().is_some());
}

/// A panic inside a step fails the firing as a panicking function does.
#[test]
fn a_panic_inside_a_step_fails_the_firing() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [7]);
    let fetch = b
        .transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (),
            |n: Loan<u32>| async move {
                assert_ne!(*n, 7, "the scales are broken");
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let firing = patiently("the fire", &mut net, move |net| {
        net.fire_with(fetch, Launch::WAIT)
    })
    .unwrap()
    .unwrap();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    let panicked = failed.error.downcast_ref::<petritype::Panicked>().unwrap();
    assert!(
        panicked.message.contains("the scales are broken"),
        "{}",
        panicked.message
    );
    assert_eq!(values(&net, inbox), [7]);
}

/// An async batch firing is one task, handed a list of loans along each arc
/// that takes a number, and a list of read loans along a survey.
#[test]
fn an_async_batch_firing_is_one_task_handed_lists_of_loans() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut b = NetBuilder::new();
    let parts = b.place::<u32>("Parts");
    let tags = b.place::<u32>("Tags");
    let boxes = b.place::<u32>("Boxes");
    b.seed(parts, [1, 2, 3, 4]);
    b.seed(tags, [100]);
    let counted = Arc::clone(&calls);
    let pack = b
        .transition_async(
            "Pack",
            (
                TakeArc::new(parts).list_of(2).named("parts"),
                SurveyArc::new(tags).named("tags"),
            ),
            (boxes.named("boxes").passing_on("parts"),),
            move |parts: Vec<Loan<u32>>, tags: Vec<ReadLoan<u32>>| {
                counted.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert_eq!(tags.len(), 1);
                    assert_eq!(
                        parts.iter().map(|part| **part).collect::<Vec<_>>(),
                        [1, 2, 3, 4]
                    );
                    (parts.pass_on(),)
                }
            },
        )
        .batch()
        .id();
    let mut net = b.build().unwrap();
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();
    let firing = net.fire(pack).unwrap().unwrap();
    assert_eq!(by_hand.tasks(), 1, "one task");
    by_hand.run_until_stalled();
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    assert!(firing.outcome().unwrap().landed(), "{:?}", firing.outcome());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(values(&net, boxes), [1, 2, 3, 4]);
}

// ----- waits ----------------------------------------------------------------------------

/// Where the executor runs tasks only on the calling thread, a call that
/// would block on an async function is refused, saying so: a `wait` for a
/// firing in flight, a fire, named or the net's choice, and a step, that
/// wait (before they launch), and a run that comes to such a wait, which
/// leaves its firing in flight for `catch_up`. A wait for one whose result
/// is home lands it.
#[test]
fn a_wait_that_would_block_a_calling_thread_executor_is_refused() {
    let signal = Signal::new();
    let mut k = shop_with(&[1, 2, 3, 4], &signal, |fetch| {
        fetch.auto_concurrency(4);
    });
    let by_hand = ByHand::new();
    k.net.set_spawner(by_hand.spawner()).unwrap();

    let firing = k.net.fire(k.fetch).unwrap().unwrap();
    let refused = k
        .net
        .wait(std::slice::from_ref(&firing))
        .expect_err("would block");
    let NetError::WaitWouldBlock(WaitWouldBlock {
        firing: Some(id),
        transition,
        ..
    }) = &refused
    else {
        panic!("{refused:?}")
    };
    assert_eq!((*id, *transition), (firing.id(), k.fetch));
    assert_eq!(
        refused.to_string(),
        "a wait for firing 1 of transition \"Fetch\" would block: its function is async, and its \
         executor runs tasks only on the calling thread; land it with catch_up once the executor \
         has run it"
    );
    assert!(firing.outcome().is_none(), "the wait changed nothing");

    let (inbox, counts) = (values(&k.net, k.inbox), k.net.counts());
    let named = k.net.fire_with(k.fetch, Launch::WAIT);
    assert!(
        matches!(
            named,
            Err(NetError::WaitWouldBlock(WaitWouldBlock {
                firing: None,
                ..
            }))
        ),
        "{named:?}"
    );
    assert_eq!(
        (values(&k.net, k.inbox), k.net.counts()),
        (inbox.clone(), counts),
        "nothing launched"
    );
    let unnamed = k.net.fire_with(None, Launch::WAIT);
    assert!(
        matches!(
            unnamed,
            Err(NetError::WaitWouldBlock(WaitWouldBlock {
                firing: None,
                ..
            }))
        ),
        "{unnamed:?}"
    );
    assert_eq!(
        (values(&k.net, k.inbox), k.net.counts()),
        (inbox, counts),
        "the net's choice is refused before it launches"
    );

    let stepped = k.net.step_with(Launch::WAIT);
    assert!(
        matches!(stepped, Err(NetError::WaitWouldBlock(_))),
        "{stepped:?}"
    );
    assert_eq!(
        k.net.firings_in_flight().len(),
        1,
        "the step launched nothing"
    );

    signal.give();
    by_hand.run_until_stalled();
    let waited = k.net.wait(std::slice::from_ref(&firing)).unwrap();
    assert!(matches!(&waited[..], [Waited::Ended(outcome)] if outcome.landed()));
    k.net.catch_up().unwrap();
    assert_eq!(k.net.count(k.out.id()), 1);

    // A run comes to it: the sequential one at the fire it would wait for,
    // before it launches; the concurrent one once it has launched, leaving
    // its firing in flight for catch_up.
    let blocked = Signal::new();
    let mut k2 = shop(&[5], &blocked);
    k2.net.set_spawner(by_hand.spawner()).unwrap();
    let run = drivers::run(&mut k2.net, Mode::Sequential, Limits::default());
    assert!(
        matches!(&run, Err(DriverError::WaitWouldBlock { error, .. }) if error.transition == k2.fetch),
        "{run:?}"
    );
    assert!(k2.net.in_flight().is_empty(), "nothing launched");
    let run = drivers::run(&mut k2.net, Mode::Concurrent, Limits::default());
    assert!(
        matches!(&run, Err(DriverError::WaitWouldBlock { error, .. }) if error.transition == k2.fetch),
        "{run:?}"
    );
    assert_eq!(
        k2.net.in_flight(),
        [k2.fetch],
        "left in flight for catch_up"
    );
    blocked.give();
    by_hand.run_until_stalled();
    assert_eq!(k2.net.catch_up().unwrap().len(), 1);
    let _ = &mut k;
}

/// A wait for an async function on an executor with threads of its own
/// waits for its return, and `wake_on_return` is called on the executor's
/// thread as for a thread.
#[test]
fn a_wait_on_an_executor_of_its_own_waits_for_the_return() {
    let signal = Signal::new();
    let mut k = shop(&[7], &signal);
    let returns = Returns::of(&mut k.net);
    let pool = Pool::new(1);
    k.net.set_spawner(pool.spawner()).unwrap();
    let firing = k.net.fire(k.fetch).unwrap().unwrap();
    signal.arrivals(1);
    signal.give();
    returns.next();
    let waited = patiently("the wait", &mut k.net, move |net| net.wait(&[firing])).unwrap();
    assert!(waited[0].landed());
    assert_eq!(values(&k.net, k.out), [8]);
}

// ----- a step that waits ------------------------------------------------------------------

/// A net of one token in `Inbox`, on a clock that stands still, and two
/// transitions that take it: `Copy`, on a thread and declared first, so a
/// step's first choice, and `Fetch`, async, which `declare` says more of.
struct CopyOrFetch {
    net: Net,
    inbox: PlaceRef<u32>,
    copy: TransitionId,
    fetch: TransitionId,
}

fn copy_or_fetch(declare: impl FnOnce(&mut petritype::TransitionBuilder<'_>)) -> CopyOrFetch {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [7]);
    let copy = b
        .transition(
            "Copy",
            (TakeArc::new(inbox).named("n"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n,),
        )
        .id();
    let mut fetch = b.transition_async(
        "Fetch",
        (TakeArc::new(inbox).named("n"),),
        (out.named("out"),),
        |n: Loan<u32>| async move { (*n,) },
    );
    declare(&mut fetch);
    let fetch = fetch.id();
    CopyOrFetch {
        net: b.build().expect("a well-formed net"),
        inbox,
        copy,
        fetch,
    }
}

fn transitions(firings: &[Firing]) -> Vec<TransitionId> {
    firings.iter().map(Firing::transition).collect()
}

/// Where the executor runs tasks only on the calling thread, a step that
/// waits is refused before its first choice wherever an async transition
/// is firable, one it would not have launched included: here `Copy` takes
/// the token first, as the same step not asked to wait shows. Nothing
/// changed: no task, no firing, the token where it was.
#[test]
fn a_step_that_waits_is_refused_where_an_async_transition_is_firable() {
    let mut k = copy_or_fetch(|_| {});
    let by_hand = ByHand::new();
    k.net.set_spawner(by_hand.spawner()).unwrap();
    assert_eq!(k.net.firable().unwrap(), [k.copy, k.fetch]);
    let (counts, version) = (k.net.counts(), k.net.state_counter());

    let refused = k.net.step_with(Launch::WAIT);
    assert!(
        matches!(
            &refused,
            Err(NetError::WaitWouldBlock(WaitWouldBlock { firing: None, transition, .. }))
                if *transition == k.fetch
        ),
        "{refused:?}"
    );
    assert_eq!(
        (k.net.counts(), k.net.state_counter()),
        (counts, version),
        "nothing changed"
    );
    assert_eq!(values(&k.net, k.inbox), [7]);
    assert!(k.net.in_flight().is_empty());
    assert_eq!(by_hand.tasks(), 0, "no task spawned");

    let launched = k.net.step().unwrap();
    assert_eq!(transitions(&launched), [k.copy], "Copy alone");
    k.net.wait(&launched).unwrap();
}

/// A wait or a step that is refused has by then landed what returned and
/// launched the tries that were due (`rules/in-rust.md` 18): `Copy`'s
/// function on a thread has returned, and `Again`'s second try is due.
#[test]
fn a_refused_wait_and_a_refused_step_have_first_landed_and_launched_the_tries_due() {
    for steps in [false, true] {
        let hand = ManualTime::new(start());
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(start()).rate(1.0).source(hand.clone()));
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        let jobs = b.place::<u32>("Jobs");
        b.seed(inbox, [7]);
        b.seed(jobs, [1, 2]);
        let copy = b
            .transition(
                "Copy",
                (TakeArc::new(inbox).named("n"),),
                (out.named("out"),),
                |n: Lent<u32>| (*n,),
            )
            .id();
        let more = b.place::<u32>("More");
        b.seed(more, [3]);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let again = b
            .transition(
                "Again",
                (TakeArc::new(more).named("n"),),
                (),
                move |_: Lent<u32>| match calls.fetch_add(1, Ordering::SeqCst) {
                    0 => Err(std::io::Error::other("declined")),
                    _ => Ok(()),
                },
            )
            .inline()
            .tries(2)
            .wait_between_tries(petritype::Timing::after(Duration::from_secs(5)))
            .id();
        let fetch = b
            .transition_async(
                "Fetch",
                (TakeArc::new(jobs).named("n"),),
                (),
                |_: Loan<u32>| async {},
            )
            .auto_concurrency(2)
            .id();
        let mut net = b.build().unwrap();
        let by_hand = ByHand::new();
        net.set_spawner(by_hand.spawner()).unwrap();
        let retried = net.fire(again).unwrap().unwrap();
        assert!(retried.is_between_tries());
        let fetching = net.fire(fetch).unwrap().unwrap();
        let returns = Returns::of(&mut net);
        let copied = net.fire(copy).unwrap().unwrap();
        returns.next();
        hand.move_on(Duration::from_secs(5));
        assert!(copied.outcome().is_none() && retried.outcome().is_none());

        let refused = if steps {
            net.step_with(Launch::WAIT).map(drop)
        } else {
            net.wait(&[fetching]).map(drop)
        };
        assert!(
            matches!(refused, Err(NetError::WaitWouldBlock(_))),
            "{refused:?}"
        );
        assert!(copied.outcome().is_some_and(Outcome::landed), "{steps}");
        assert!(retried.outcome().is_some_and(Outcome::landed), "{steps}");
        assert_eq!(values(&net, out), [7]);
        assert_eq!(values(&net, jobs), [2], "nothing it was asked");
    }
}

/// Firable takes in a transition that waits for a free token, which no
/// step could launch: async `Fetch`, whose token `Look`, on a thread, is
/// reading. A step that waits is refused all the same, whether the priorities
/// are numbers or one is a function.
#[test]
fn a_step_that_waits_is_refused_where_an_async_transition_waits_for_a_free_token() {
    for by_function in [false, true] {
        let gate = Gate::new();
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [7]);
        let held = gate.clone();
        let look = b
            .transition(
                "Look",
                (ReadArc::new(inbox).named("n"),),
                (),
                move |_: &u32| held.pass(),
            )
            .id();
        let mut fetch = b.transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (out.named("out"),),
            |n: Loan<u32>| async move { (*n,) },
        );
        if by_function {
            fetch.priority(Priority::function("none", ("n",), |_: &u32| 0.0));
        }
        let fetch = fetch.id();
        let mut net = b.build().unwrap();
        let by_hand = ByHand::new();
        net.set_spawner(by_hand.spawner()).unwrap();
        let reading = net.fire(look).unwrap().unwrap();
        assert!(net.transition_status(fetch).unwrap().waiting_for_free_token);
        assert!(net.firable().unwrap().contains(&fetch));

        let refused = net.step_with(Launch::WAIT);
        assert!(
            matches!(
                &refused,
                Err(NetError::WaitWouldBlock(WaitWouldBlock { transition, .. })) if *transition == fetch
            ),
            "{refused:?}"
        );
        assert_eq!(net.in_flight(), [look], "nothing launched");
        assert_eq!(by_hand.tasks(), 0);

        gate.open();
        net.wait(&[reading]).unwrap();
    }
}

/// Where no async transition is firable, a step that waits launches and
/// waits as ever: here `Fetch` is enabled and not firable, outranked by
/// `Copy`, or not yet due.
#[test]
fn a_step_with_no_async_transition_firable_launches_and_waits() {
    let outranked = copy_or_fetch(|fetch| {
        fetch.priority(-1.0);
    });
    let not_due = copy_or_fetch(|fetch| {
        fetch.timing(Timing::after(secs(60)));
    });
    for mut k in [outranked, not_due] {
        let by_hand = ByHand::new();
        k.net.set_spawner(by_hand.spawner()).unwrap();
        assert!(k.net.enabled().contains(&k.fetch));
        assert_eq!(k.net.firable().unwrap(), [k.copy]);

        let stepped = k.net.step_with(Launch::WAIT).unwrap();
        assert_eq!(transitions(&stepped), [k.copy]);
        assert!(
            stepped[0].outcome().is_some_and(Outcome::landed),
            "waited for"
        );
        assert!(values(&k.net, k.inbox).is_empty());
        assert_eq!(by_hand.tasks(), 0);
    }
}

/// A step launches only its own net's transitions. Asked of a net inside,
/// which goes by its tree's executor, one that waits is refused where an
/// async transition there is firable; asked of the net around, it is not,
/// and launches and waits for its own.
#[test]
fn a_step_that_waits_goes_by_its_own_net_s_async_transitions() {
    let signal = Signal::new();
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(desks, [desk(&signal)]);
    b.seed(jobs, [1]);
    // Only the program steps the desk, so `Tidy` need not wait for it.
    b.stepping(desks, petritype::Stepping::Passive);
    b.exposed();
    b.transition(
        "Tidy",
        (TakeArc::new(jobs).named("job"),),
        (done.named("done"),),
        |n: Lent<u32>| (*n,),
    );
    let mut net = b.build().unwrap();
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();

    let (token, _) = net.tokens(desks.id()).next().unwrap();
    let inside = net
        .nested_scope(desks.id(), token, |nets| {
            nets[0]
                .1
                .step_with(Launch::WAIT)
                .map(|firings| firings.len())
        })
        .unwrap();
    assert!(
        matches!(&inside, Err(NetError::WaitWouldBlock(refused)) if refused.name == "Work"),
        "{inside:?}"
    );
    assert_eq!(by_hand.tasks(), 0);
    assert_eq!(net.summary_in_flight(), 0, "nothing launched inside");

    let around = net.step_with(Launch::WAIT).unwrap();
    assert_eq!(around.len(), 1, "Tidy");
    assert!(around[0].outcome().is_some_and(Outcome::landed));
    assert_eq!(net.count(done.id()), 1);
    assert_eq!(by_hand.tasks(), 0, "nothing launched inside");
}

/// On an executor with threads of its own, a step that waits launches and
/// waits as ever: the net refused on the calling thread's executor above,
/// and one whose step launches its async function.
#[test]
fn a_step_that_waits_on_an_executor_of_its_own_launches_and_waits() {
    let pool = Pool::new(1);
    let mut k = copy_or_fetch(|_| {});
    k.net.set_spawner(pool.spawner()).unwrap();
    let stepped = patiently("the step", &mut k.net, |net| net.step_with(Launch::WAIT)).unwrap();
    assert_eq!(transitions(&stepped), [k.copy]);
    assert!(stepped[0].outcome().is_some_and(Outcome::landed));

    let signal = Signal::new();
    signal.give();
    let mut k = shop(&[1], &signal);
    k.net.set_spawner(pool.spawner()).unwrap();
    let stepped = patiently("the step", &mut k.net, |net| net.step_with(Launch::WAIT)).unwrap();
    assert_eq!(transitions(&stepped), [k.fetch]);
    assert!(
        stepped[0].outcome().is_some_and(Outcome::landed),
        "waited for"
    );
    assert_eq!(values(&k.net, k.out), [2]);
}

// ----- the tree's spawner -----------------------------------------------------------------

/// A desk net with an async transition: `Inbox` of one token, `Work` putting
/// it out to `Done`.
fn desk(signal: &Signal) -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let done = b.place::<u32>("Done");
    b.seed(inbox, [1]);
    let signal = signal.clone();
    b.transition_async(
        "Work",
        (TakeArc::new(inbox).named("n"),),
        (done.named("done").passing_on("n"),),
        move |n: Loan<u32>| {
            let signal = signal.clone();
            async move {
                signal.wait().await;
                (n.pass_on(),)
            }
        },
    );
    b.build().unwrap()
}

/// A firing in a net inside runs on the outermost net's spawner, which a
/// net inside cannot set; a net taken out of the tree has none until given
/// one, and neither has a net rebuilt.
#[test]
fn the_outermost_net_s_spawner_serves_its_tree() {
    let signal = Signal::new();
    signal.give();
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    b.seed(desks, [desk(&signal)]);
    b.exposed();
    let mut net = b.build().unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();

    let (token, _) = net.tokens(desks.id()).next().unwrap();
    let refused = net
        .nested_scope(desks.id(), token, |nets| {
            let desk = &mut *nets[0].1;
            [desk.set_spawner(pool.spawner()), desk.clear_spawner()]
        })
        .unwrap();
    for (refused, asked) in refused.iter().zip(["setting", "clearing"]) {
        assert!(matches!(refused, Err(NetError::NotOutermost { act, .. })
            if *act == format!("{asked} the spawner")));
    }

    // An unnamed fire launches the firing inside on the pool.
    let fired = patiently("the fire", &mut net, |net| {
        net.fire_with(None, Launch::WAIT)
    })
    .unwrap()
    .expect("the desk works");
    assert_eq!(fired.path().len(), 1);
    assert!(fired.outcome().is_some_and(Outcome::landed));
    assert!(!pool.polled_on().is_empty());

    // Taken out of the tree, a net has no spawner.
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    b.seed(desks, [desk(&signal)]);
    b.exposed();
    let mut net = b.build().unwrap();
    net.set_spawner(pool.spawner()).unwrap();
    let mut out = net.take(desks, 1);
    let work = out[0].transition_named("Work").unwrap();
    assert!(matches!(out[0].fire(work), Err(NetError::NoSpawner(_))));
    out[0].set_spawner(pool.spawner()).unwrap();
    let fired = patiently("the fire", &mut out[0], move |net| {
        net.fire_with(work, Launch::WAIT)
    });
    assert!(fired.unwrap().is_some());

    // A net rebuilt has none.
    let mut rebuilt = desk(&signal);
    let work = rebuilt.transition_named("Work").unwrap();
    assert!(matches!(rebuilt.fire(work), Err(NetError::NoSpawner(_))));
}

/// A net says whether a launch of its async functions would find a
/// spawner: none when built, one once given and none once cleared; a net
/// inside answers as its tree does, and a net taken out of the tree has
/// none.
#[test]
fn a_net_says_whether_its_tree_has_a_spawner() {
    let signal = Signal::new();
    let mut alone = desk(&signal);
    assert!(!alone.has_spawner(), "built with none");
    let by_hand = ByHand::new();
    alone.set_spawner(by_hand.spawner()).unwrap();
    assert!(alone.has_spawner());
    alone.clear_spawner().unwrap();
    assert!(!alone.has_spawner());

    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    b.seed(desks, [desk(&signal)]);
    b.exposed();
    let mut net = b.build().unwrap();
    let (token, _) = net.tokens(desks.id()).next().unwrap();
    let inside = |net: &mut Net| {
        net.nested_scope(desks.id(), token, |nets| nets[0].1.has_spawner())
            .unwrap()
    };
    assert!(!inside(&mut net), "the tree has none");
    net.set_spawner(by_hand.spawner()).unwrap();
    assert!(inside(&mut net), "the outermost net's serves it");
    net.clear_spawner().unwrap();
    assert!(!inside(&mut net));
    net.set_spawner(by_hand.spawner()).unwrap();
    let out = net.take(desks, 1);
    assert!(!out[0].has_spawner(), "taken out of the tree");
    assert!(net.has_spawner());
}

/// An unnamed fire that waits for a firing inside whose executor runs on the
/// calling thread is refused before it launches.
#[test]
fn an_unnamed_fire_that_waits_refuses_an_inner_async_firing_on_the_calling_thread() {
    let signal = Signal::new();
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    b.seed(desks, [desk(&signal)]);
    let mut net = b.build().unwrap();
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();
    let refused = net.fire_with(None, Launch::WAIT).expect_err("would block");
    let NetError::WaitWouldBlock(refused) = refused else {
        panic!("{refused:?}")
    };
    assert_eq!((refused.firing, refused.path.len()), (None, 1));
    assert_eq!(by_hand.tasks(), 0, "nothing launched");
    assert_eq!(net.summary_in_flight(), 0);
}

trait InFlight {
    fn summary_in_flight(&self) -> usize;
}

impl InFlight for Net {
    /// Firings in flight here and in every net inside.
    fn summary_in_flight(&self) -> usize {
        self.in_flight().len()
            + self
                .places()
                .filter(|(_, info)| info.nested)
                .map(|(place, _)| {
                    self.tokens(place)
                        .map(|(token, _)| {
                            self.nested(place, token)
                                .unwrap_or_default()
                                .iter()
                                .map(|(_, inner)| inner.in_flight().len())
                                .sum::<usize>()
                        })
                        .sum::<usize>()
                })
                .sum::<usize>()
    }
}

/// The concurrent driver runs async functions on the spawner and functions
/// on threads on its crew, in the net and in the nets inside it, and lands
/// both.
#[test]
fn the_concurrent_driver_lands_async_and_thread_functions_alike() {
    let signal = Signal::new();
    signal.give();
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    let inbox = b.place::<u32>("Inbox");
    let middle = b.place::<u32>("Middle");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(desks, [desk(&signal), desk(&signal)]);
    b.seed(inbox, [1, 2, 3]);
    b.transition_async(
        "Fetch",
        (TakeArc::new(inbox).named("n"),),
        (middle.named("middle"),),
        |n: Loan<u32>| async move { (*n * 2,) },
    )
    .auto_concurrency(3);
    b.transition(
        "Count",
        (TakeArc::new(middle).named("n"),),
        (out.named("out"),),
        |n: Lent<u32>| (*n + 1,),
    );
    let mut net = b.build().unwrap();
    let pool = Pool::new(2);
    net.set_spawner(pool.spawner()).unwrap();
    for mode in [Mode::Concurrent, Mode::Sequential] {
        let summary = patiently(&format!("the {mode:?} run"), &mut net, move |net| {
            drivers::run(net, mode, Limits::default())
        })
        .unwrap();
        assert!(summary.quiesced, "{mode:?}");
        net.put(inbox, 4);
    }
    assert_eq!(net.count(out.id()), 4);
    assert_eq!(net.summary_in_flight(), 0);
}

// ----- a reservation's tries, and a wait for a try ----------------------------------------

/// A wait for a firing between tries whose next try is async, on an
/// executor of the calling thread, is refused: the try would run there.
#[test]
fn a_wait_for_a_try_not_yet_launched_is_refused_on_the_calling_thread() {
    let signal = Signal::new();
    let mut k = shop_with(&[7], &signal, |fetch| {
        fetch.tries(2).wait_between_tries(Timing::after(secs(30)));
    });
    let by_hand = ByHand::new();
    k.net.set_spawner(by_hand.spawner()).unwrap();
    let firing = k.net.fire(k.fetch).unwrap().unwrap();
    by_hand.run_until_stalled();
    k.hand.move_on(secs(6));
    k.net.catch_up().unwrap();
    assert!(firing.is_between_tries());
    let refused = k.net.wait(std::slice::from_ref(&firing));
    assert!(
        matches!(&refused, Err(NetError::WaitWouldBlock(WaitWouldBlock { firing: Some(id), .. })) if *id == firing.id()),
        "{refused:?}"
    );
}

/// An executor that lets go of a task before its job comes, taking it and
/// dropping it: the launch goes ahead, and the next call fails the firing
/// as cancelled, its token back.
#[test]
fn a_task_let_go_of_before_its_job_comes_fails_its_firing_as_cancelled() {
    let signal = Signal::new();
    let mut k = shop(&[7], &signal);
    k.net
        .set_spawner(Spawner::on_own_threads(|task| {
            drop(task);
            Ok(())
        }))
        .unwrap();
    let firing = k.net.fire(k.fetch).unwrap().unwrap();
    assert_eq!(k.net.catch_up().unwrap(), std::slice::from_ref(&firing));
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::Cancelled);
    assert!(failed.error.to_string().contains("let go of its task"));
    assert_eq!(values(&k.net, k.inbox), [7]);
}

/// A seat the launch never uses ends its task: here a firing whose
/// net-time deadline failed at its launch, which ends in that call, its
/// function never called.
#[test]
fn a_task_its_launch_never_uses_ends() {
    let called = Arc::new(AtomicBool::new(false));
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [7]);
    let calls = Arc::clone(&called);
    let fetch = b
        .transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (),
            move |_: Loan<u32>| {
                calls.store(true, Ordering::SeqCst);
                async {}
            },
        )
        .net_time_deadline(Timing::after(Duration::ZERO))
        .id();
    let mut net = b.build().unwrap();
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();
    let firing = net.fire(fetch).unwrap().unwrap();
    assert_eq!(failure(&firing).kind, FailureKind::DeadlinePassed);
    assert_eq!(by_hand.tasks(), 1);
    by_hand.run_until_stalled();
    assert_eq!(by_hand.tasks(), 0, "the task ended at its first step");
    assert!(!called.load(Ordering::SeqCst));
}

/// A `FiringTask` is a `Send` future an executor can box, and a net that
/// holds a spawner is still `Send + Sync`.
#[test]
fn a_firing_task_is_send_and_a_net_stays_send_and_sync() {
    const fn assert_send<T: Send + Unpin + 'static>() {}
    const fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send::<petritype::FiringTask>();
    assert_send_sync::<Spawner>();
    assert_send_sync::<Net>();
}

/// A duplicated or restored net has no spawner: its async launch is refused
/// until it is given one.
#[cfg(feature = "serde")]
#[test]
fn a_duplicated_or_restored_net_has_no_spawner() {
    use petritype::{Params, Templates};

    let signal = Signal::new();
    signal.give();
    let mut templates = Templates::new();
    let made = signal.clone();
    templates.register("Shop", move |_: &Params| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.serializable(inbox);
        b.serializable(out);
        b.seed(inbox, [1, 2, 3]);
        let signal = made.clone();
        b.transition_async(
            "Fetch",
            (TakeArc::new(inbox).named("n"),),
            (out.named("out"),),
            move |n: Loan<u32>| {
                let signal = signal.clone();
                async move {
                    signal.wait().await;
                    (*n,)
                }
            },
        );
        b.build()
    });
    let mut net = templates.build("Shop", &Params::new()).unwrap();
    let fetch = net.transition_named("Fetch").unwrap();
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    patiently("the fire", &mut net, move |net| {
        net.fire_with(fetch, Launch::WAIT)
    })
    .unwrap();

    let duplicate = net.duplicate().unwrap();
    let restored = templates.restore(net.to_json().unwrap()).unwrap();
    for mut copy in [duplicate, restored] {
        assert!(!copy.has_spawner());
        let fetch = copy.transition_named("Fetch").unwrap();
        let refused = copy.fire(fetch);
        assert!(
            matches!(refused, Err(NetError::NoSpawner(_))),
            "{refused:?}"
        );
        copy.set_spawner(pool.spawner()).unwrap();
        let fired = patiently("the fire", &mut copy, move |net| {
            net.fire_with(fetch, Launch::WAIT)
        });
        assert!(fired.unwrap().is_some());
    }
    let fired = patiently("the fire", &mut net, move |net| {
        net.fire_with(fetch, Launch::WAIT)
    });
    assert!(fired.unwrap().is_some(), "the original keeps its own");
}

/// A pool dropped while a worker is between finding nothing to do and going
/// to sleep still sends that worker home. Many pools dropped at once, since
/// a worker is in that gap only for a moment as it starts.
#[test]
fn a_pool_dropped_at_once_sends_its_workers_home() {
    for _ in 0..20_000 {
        drop(Pool::new(2));
    }
}
