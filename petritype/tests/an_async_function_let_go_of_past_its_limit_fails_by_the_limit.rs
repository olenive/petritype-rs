//! An async transition function whose executor lets go of its task once its
//! firing's real-time limit or its deadline has passed fails its firing by
//! that limit, the letting go told after it and its cause: as every other
//! late ending, and as a call that looks between the two finds it. So its
//! transition is switched off where declared, and a run goes on. One let go
//! of before its limit fails its firing as cancelled, however late a call
//! looks. Either way it is tried no more, since a cancellation ends a firing
//! whatever tries remain.
//!
//! The library's own stopping of the task is no letting go: a firing whose
//! task the executor lets go of as the library stops it fails by its limit
//! alone, and is tried again.
//!
//! Tasks are polled by hand, or by a pool where another thread lets go of
//! them; time passes only as the test moves it.

use std::error::Error;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Mode, RunSignal};
use petritype::{
    Clock, Event, FailureKind, Firing, FiringFailed, FiringTask, Loan, ManualTime, Net, NetBuilder,
    Outcome, PlaceRef, Spawner, TakeArc, Timing, TransitionBuilder, TransitionId, Waited,
};

use crate::support;
use support::executors::{ByHand, Pool, Signal};
use support::gate::Gate;

/// What a firing whose executor let go of its task says of it.
const LET_GO: &str =
    "the executor of its async function let go of its task before the function returned";

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Which limit of 5 s a firing of `Fetch` has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Limit {
    RealTime,
    Deadline,
}

const LIMITS: [Limit; 2] = [Limit::RealTime, Limit::Deadline];

impl Limit {
    fn kind(self) -> FailureKind {
        match self {
            Limit::RealTime => FailureKind::TimedOut,
            Limit::Deadline => FailureKind::DeadlinePassed,
        }
    }

    /// What a firing that ran out of it, its first, says up to its colon.
    fn words(self) -> &'static str {
        match self {
            Limit::RealTime => {
                "firing 1 of transition \"Fetch\" ran out of its real_time_limit of 5 s"
            }
            Limit::Deadline => {
                "firing 1 of transition \"Fetch\" had not landed by its net-time deadline, \
                 2027-01-15T08:00:05.000Z"
            }
        }
    }
}

/// What a future holds to run code of the test's as it is dropped.
struct OnDrop(Option<Box<dyn FnOnce() + Send>>);

impl Drop for OnDrop {
    fn drop(&mut self) {
        if let Some(then) = self.0.take() {
            then();
        }
    }
}

/// `Pages -(Fetch)-> Read`, one page, and `Notes -(File)-> Filed`, inline,
/// with no note yet. `Fetch` is async and waits for `signal`; its limit is
/// 5 s of the time `hand` tells, which the net's clock moves with.
struct Site {
    net: Net,
    pages: PlaceRef<u32>,
    notes: PlaceRef<u32>,
    filed: PlaceRef<u32>,
    fetch: TransitionId,
    hand: ManualTime,
    signal: Signal,
}

fn site(limit: Limit, declare: impl FnOnce(&mut TransitionBuilder<'_>)) -> Site {
    site_holding(limit, || None, declare)
}

/// [`site`], each call of `Fetch`'s function holding what `holds` gives,
/// dropped with its future.
fn site_holding(
    limit: Limit,
    holds: impl Fn() -> Option<OnDrop> + Send + Sync + 'static,
    declare: impl FnOnce(&mut TransitionBuilder<'_>),
) -> Site {
    let hand = ManualTime::new(start());
    let signal = Signal::new();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()).rate(1.0).source(hand.clone()));
    let pages = b.place::<u32>("Pages");
    let read = b.place::<u32>("Read");
    let notes = b.place::<u32>("Notes");
    let filed = b.place::<u32>("Filed");
    b.port(notes);
    b.seed(pages, [7]);
    let waits = signal.clone();
    let mut fetch = b.transition_async(
        "Fetch",
        (TakeArc::new(pages).named("page"),),
        (read.named("page"),),
        move |page: Loan<u32>| {
            let (signal, held) = (waits.clone(), holds());
            async move {
                let _held = held;
                signal.wait().await;
                (*page,)
            }
        },
    );
    match limit {
        Limit::RealTime => fetch.real_time_limit(secs(5)),
        Limit::Deadline => fetch
            .real_time_limit(secs(600))
            .net_time_deadline(Timing::after(secs(5))),
    };
    declare(&mut fetch);
    let fetch = fetch.id();
    b.transition(
        "File",
        (TakeArc::new(notes).named("note"),),
        (filed.named("note").passing_on("note"),),
        |note: petritype::Lent<u32>| (note.pass_on(),),
    )
    .inline();
    let mut net = b.build().expect("a well-formed net");
    net.record_events(true);
    Site {
        net,
        pages,
        notes,
        filed,
        fetch,
        hand,
        signal,
    }
}

fn failure(firing: &Firing) -> FiringFailed {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed.clone(),
        other => panic!("failed, not {other:?}"),
    }
}

/// The `Failed`, `TryFailed` and `Switched` events of `net` since last
/// asked, each in short.
fn told(net: &mut Net) -> Vec<String> {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Failed {
                kind,
                abandoned: false,
                ..
            } => Some(format!("failed {kind:?}")),
            Event::Failed { kind, .. } => Some(format!("failed {kind:?}, abandoned")),
            Event::TryFailed { kind, .. } => Some(format!("try failed {kind:?}")),
            Event::Switched { switched_on, .. } => Some(format!("switched on {switched_on}")),
            Event::FunctionReturned { .. } => Some("function returned".to_owned()),
            _ => None,
        })
        .collect()
}

/// Which call looks once the task is let go of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Path {
    CatchUp,
    Wait,
    CancelInFlight,
    Fire,
    RunSequential,
    RunConcurrent,
}

const PATHS: [Path; 6] = [
    Path::CatchUp,
    Path::Wait,
    Path::CancelInFlight,
    Path::Fire,
    Path::RunSequential,
    Path::RunConcurrent,
];

/// Lands what there is as `path` says; a run ends as it does for the
/// firing's failure, or once the net is at rest.
fn look(site: &mut Site, path: Path, firing: &Firing) {
    let net = &mut site.net;
    match path {
        Path::CatchUp => {
            net.catch_up().unwrap();
        }
        Path::Wait => {
            let waited = net.wait(std::slice::from_ref(firing)).unwrap();
            assert!(matches!(&waited[..], [Waited::Ended(_)]), "{waited:?}");
        }
        Path::CancelInFlight => {
            net.cancel_in_flight();
        }
        Path::Fire => {
            // Its landing comes first; nothing is asked for here.
            let _ = net.fire(TransitionId::new(1));
        }
        Path::RunSequential | Path::RunConcurrent => {
            let mode = if path == Path::RunSequential {
                Mode::Sequential
            } else {
                Mode::Concurrent
            };
            let _ = drivers::run(net, mode, drivers::Limits::default());
        }
    }
}

/// Let go of past its limit, no call having looked: the firing fails by the
/// limit, whichever call looks, the letting go after it and its cause, its
/// transition switched off and nothing abandoned. So too where the function
/// had not begun.
#[test]
fn let_go_of_past_its_limit_it_fails_by_the_limit_the_letting_go_told_after_it() {
    for limit in LIMITS {
        for path in PATHS {
            for begun in [true, false] {
                let case = format!("{limit:?}, {path:?}, begun {begun}");
                let mut site = site(limit, |fetch| {
                    fetch.switched_off_when_failed(true);
                });
                let by_hand = ByHand::new();
                site.net.set_spawner(by_hand.spawner()).unwrap();
                let firing = site.net.fire(site.fetch).unwrap().expect("named");
                if begun {
                    by_hand.run_until_stalled();
                    assert_eq!(site.signal.arrived(), 1, "{case}");
                }
                site.hand.move_on(secs(6));
                by_hand.let_go_of_all();
                look(&mut site, path, &firing);

                let failed = failure(&firing);
                assert_eq!(failed.kind, limit.kind(), "{case}");
                assert_eq!(
                    failed.error_text(),
                    format!(
                        "{}: it failed late; then its transition function failed: {LET_GO}",
                        limit.words()
                    ),
                    "{case}"
                );
                assert_eq!(
                    Error::source(&*failed.error).map(ToString::to_string),
                    Some(LET_GO.to_owned()),
                    "{case}: the limit's cause"
                );
                assert!(!site.net.is_switched_on(site.fetch), "{case}");
                assert_eq!(
                    told(&mut site.net),
                    [
                        format!("failed {:?}", limit.kind()),
                        "switched on false".to_owned()
                    ],
                    "{case}"
                );
                assert_eq!(site.net.count(site.pages.id()), 1, "{case}: its token back");
                assert!(site.net.abandoned().is_empty(), "{case}");
            }
        }
    }
}

/// Let go of before its limit, and looked at after it: cancelled, its
/// transition left on.
#[test]
fn let_go_of_before_its_limit_it_fails_as_cancelled_however_late_a_call_looks() {
    for limit in LIMITS {
        for path in PATHS {
            let case = format!("{limit:?}, {path:?}");
            let mut site = site(limit, |fetch| {
                fetch.switched_off_when_failed(true);
            });
            let by_hand = ByHand::new();
            site.net.set_spawner(by_hand.spawner()).unwrap();
            let firing = site.net.fire(site.fetch).unwrap().expect("named");
            by_hand.run_until_stalled();
            site.hand.move_on(secs(4));
            by_hand.let_go_of_all();
            site.hand.move_on(secs(2));
            look(&mut site, path, &firing);

            let failed = failure(&firing);
            assert_eq!(failed.kind, FailureKind::Cancelled, "{case}");
            assert_eq!(failed.error_text(), LET_GO, "{case}");
            assert!(site.net.is_switched_on(site.fetch), "{case}");
        }
    }
}

/// Whatever tries remain, the firing ends: none is told as failed, and none
/// is left due.
#[test]
fn it_is_tried_no_more_whatever_tries_remain() {
    for limit in LIMITS {
        for path in [Path::CatchUp, Path::Wait, Path::CancelInFlight, Path::Fire] {
            let case = format!("{limit:?}, {path:?}");
            let mut site = site(limit, |fetch| {
                fetch
                    .tries(3)
                    .wait_between_tries(Timing::after(Duration::ZERO));
            });
            let by_hand = ByHand::new();
            site.net.set_spawner(by_hand.spawner()).unwrap();
            let firing = site.net.fire(site.fetch).unwrap().expect("named");
            by_hand.run_until_stalled();
            site.hand.move_on(secs(6));
            by_hand.let_go_of_all();
            look(&mut site, path, &firing);

            assert_eq!(failure(&firing).kind, limit.kind(), "{case}");
            assert_eq!(
                told(&mut site.net),
                [format!("failed {:?}", limit.kind())],
                "{case}: no try failed"
            );
            assert_eq!(site.signal.arrived(), 1, "{case}: called once");
            assert!(site.net.firings_between_tries().is_empty(), "{case}");
        }
    }
}

/// Its executor lets go of its task past its limit while a run goes, before
/// the run looks: where a failure switches its transition off, the run goes
/// on and fires what comes next; where none does, it ends with the limit's
/// error.
#[test]
fn a_run_goes_on_past_it_where_its_failure_switches_its_transition_off() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for switched_off in [true, false] {
            let case = format!("{mode:?}, switched off {switched_off}");
            let mut site = site(Limit::RealTime, |fetch| {
                fetch.switched_off_when_failed(switched_off);
            });
            let by_hand = ByHand::new();
            site.net.set_spawner(by_hand.spawner()).unwrap();
            let firing = site.net.fire(site.fetch).unwrap().expect("named");
            by_hand.run_until_stalled();
            let (hand, notes, filed) = (site.hand.clone(), site.notes, site.filed);
            let signal = RunSignal::new();
            let mut first = true;
            let run = drivers::run_indefinitely(&mut site.net, mode, None, &signal, |net| {
                if std::mem::take(&mut first) {
                    hand.move_on(secs(6));
                    by_hand.let_go_of_all();
                    net.put(notes, 1);
                }
                if net.count(filed.id()) == 1 {
                    signal.stop();
                }
            });
            assert_eq!(failure(&firing).kind, FailureKind::TimedOut, "{case}");
            if switched_off {
                run.unwrap_or_else(|error| panic!("{case}: {error}"));
                assert_eq!(site.net.count(filed.id()), 1, "{case}");
                assert!(!site.net.is_switched_on(site.fetch), "{case}");
            } else {
                assert!(
                    matches!(&run, Err(DriverError::FiringFailed { error, .. })
                        if error.kind == FailureKind::TimedOut
                            && error.error_text().ends_with(LET_GO)),
                    "{case}: {run:?}"
                );
            }
        }
    }
}

/// The task a spawner kept, for a test that drops it from inside a future.
type Kept = Arc<Mutex<Option<FiringTask>>>;

/// The library stops the function at its limit, and as its future is
/// dropped the executor lets go of the task, as one whose task is dropped by
/// the future's own clean-up does: the library had stopped it, so the firing
/// fails by its limit alone, and is tried again where a try remains.
#[test]
fn let_go_of_as_the_library_stops_it_it_fails_by_the_limit_alone_and_is_tried_again() {
    for tries in [1, 2] {
        let kept: Kept = Arc::default();
        let drops = Arc::clone(&kept);
        let mut site = site_holding(
            Limit::RealTime,
            move || {
                let kept = Arc::clone(&drops);
                Some(OnDrop(Some(Box::new(move || {
                    let task = kept.lock().unwrap().take();
                    drop(task);
                }))))
            },
            |fetch| {
                fetch.tries(tries).switched_off_when_failed(true);
                if tries > 1 {
                    fetch.wait_between_tries(Timing::after(secs(60)));
                }
            },
        );
        let keeps = Arc::clone(&kept);
        site.net
            .set_spawner(Spawner::on_calling_thread(move |task| {
                *keeps.lock().unwrap() = Some(task);
                Ok(())
            }))
            .unwrap();
        let firing = site.net.fire(site.fetch).unwrap().expect("named");
        {
            use std::future::Future;
            use std::pin::Pin;
            use std::task::{Context, Waker};
            let mut task = kept.lock().unwrap();
            let polled = Pin::new(task.as_mut().expect("spawned"))
                .poll(&mut Context::from_waker(Waker::noop()));
            assert!(polled.is_pending());
        }
        site.hand.move_on(secs(6));
        site.net.catch_up().unwrap();
        assert!(kept.lock().unwrap().is_none(), "its task was let go of");
        if tries == 1 {
            assert_eq!(
                failure(&firing).error_text(),
                format!(
                    "{}: its async function was stopped, and nothing runs on",
                    Limit::RealTime.words()
                )
            );
            assert_eq!(
                told(&mut site.net),
                ["failed TimedOut", "switched on false"]
            );
        } else {
            assert!(firing.is_between_tries(), "a try remains");
            assert_eq!(told(&mut site.net), ["try failed TimedOut"]);
        }
    }
}

/// A task let go of on another thread before its limit, its future still
/// being dropped as the time passes the limit and a call looks: it is not
/// out of time, and once it is let go of the firing fails as cancelled. A
/// wait and a run wait for it meanwhile.
#[test]
fn let_go_of_in_time_and_dropped_slowly_it_fails_as_cancelled() {
    for path in [Path::CatchUp, Path::Wait, Path::RunConcurrent] {
        let gate = Gate::new();
        let held = gate.clone();
        let mut site = site_holding(
            Limit::RealTime,
            move || {
                let held = held.clone();
                Some(OnDrop(Some(Box::new(move || held.pass()))))
            },
            |_| {},
        );
        let pool = Arc::new(Pool::new(1));
        site.net.set_spawner(pool.spawner()).unwrap();
        let firing = site.net.fire(site.fetch).unwrap().expect("named");
        site.signal.arrivals(1);
        let lets_go = Arc::clone(&pool);
        let letting_go = thread::spawn(move || lets_go.let_go_of_all());
        gate.arrivals(1);
        site.hand.move_on(secs(6));

        assert_eq!(
            site.net.catch_up().unwrap(),
            [],
            "{path:?}: not out of time"
        );
        assert!(firing.outcome().is_none(), "{path:?}");
        if path == Path::CatchUp {
            gate.open();
            letting_go.join().unwrap();
            look(&mut site, path, &firing);
        } else {
            // The call may come before the gate opens or after it: it ends
            // the same.
            let opens = gate.clone();
            let opening = thread::spawn(move || opens.open());
            look(&mut site, path, &firing);
            opening.join().unwrap();
            letting_go.join().unwrap();
        }
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::Cancelled, "{path:?}");
        assert_eq!(failed.error_text(), LET_GO, "{path:?}");
    }
}

/// The library stops the first try at its limit; the executor lets go of the
/// second's task, past that try's limit or before it: each is judged on its
/// own.
#[test]
fn a_later_try_let_go_of_is_judged_on_its_own() {
    for late in [true, false] {
        let mut site = site(Limit::RealTime, |fetch| {
            fetch
                .tries(3)
                .wait_between_tries(Timing::after(Duration::ZERO));
        });
        let by_hand = ByHand::new();
        site.net.set_spawner(by_hand.spawner()).unwrap();
        let firing = site.net.fire(site.fetch).unwrap().expect("named");
        by_hand.run_until_stalled();
        site.hand.move_on(secs(6));
        site.net.catch_up().unwrap();
        by_hand.run_until_stalled();
        assert_eq!(site.signal.arrived(), 2, "late {late}: its second try runs");
        if late {
            site.hand.move_on(secs(6));
        }
        by_hand.let_go_of_all();
        site.net.catch_up().unwrap();
        let kind = if late {
            FailureKind::TimedOut
        } else {
            FailureKind::Cancelled
        };
        assert_eq!(failure(&firing).kind, kind, "late {late}");
        assert_eq!(
            told(&mut site.net),
            ["try failed TimedOut".to_owned(), format!("failed {kind:?}")],
            "late {late}"
        );
    }
}

/// A cancel is asked of two firings; as the library stops the first, whose
/// future's drop does so, the executor lets go of the second's task: the
/// cancel leads, and the letting go is told after it, its cause.
#[test]
fn let_go_of_once_its_cancel_is_asked_it_is_told_after_the_cancel() {
    let tasks: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
    let mut b = NetBuilder::new();
    let first = b.place::<u32>("First");
    let second = b.place::<u32>("Second");
    b.seed(first, [1]);
    b.seed(second, [2]);
    let lets_go = Arc::clone(&tasks);
    let slow = b
        .transition_async(
            "Slow",
            (TakeArc::new(first).named("n"),),
            (),
            move |n: Loan<u32>| {
                let tasks = Arc::clone(&lets_go);
                let held = OnDrop(Some(Box::new(move || {
                    let second = tasks.lock().unwrap().pop();
                    drop(second);
                })));
                async move {
                    let _held = (held, n);
                    std::future::pending::<()>().await;
                }
            },
        )
        .id();
    let fetch = b
        .transition_async(
            "Fetch",
            (TakeArc::new(second).named("n"),),
            (),
            |n: Loan<u32>| async move {
                let _n = n;
                std::future::pending::<()>().await;
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let keeps = Arc::clone(&tasks);
    net.set_spawner(Spawner::on_calling_thread(move |task| {
        keeps.lock().unwrap().push(task);
        Ok(())
    }))
    .unwrap();
    net.fire(slow).unwrap();
    let firing = net.fire(fetch).unwrap().expect("named");
    {
        use std::future::Future;
        use std::pin::Pin;
        use std::task::{Context, Waker};
        for task in tasks.lock().unwrap().iter_mut() {
            let polled = Pin::new(task).poll(&mut Context::from_waker(Waker::noop()));
            assert!(polled.is_pending());
        }
    }
    net.cancel_in_flight();
    assert_eq!(tasks.lock().unwrap().len(), 1, "the second was let go of");
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::Cancelled);
    assert_eq!(
        failed.error_text(),
        format!(
            "the firing was cancelled before it landed; then its transition function failed: {LET_GO}"
        )
    );
    assert_eq!(
        Error::source(&*failed.error).map(ToString::to_string),
        Some(LET_GO.to_owned())
    );
}

/// Let go of past its limit, its future panicking as it is dropped: the
/// limit, then the letting go, whose cause the panic is.
#[test]
fn a_panic_of_a_future_let_go_of_past_its_limit_is_the_letting_go_s_cause() {
    let mut site = site_holding(
        Limit::RealTime,
        || Some(OnDrop(Some(Box::new(|| panic!("the page jammed"))))),
        |_| {},
    );
    let by_hand = ByHand::new();
    site.net.set_spawner(by_hand.spawner()).unwrap();
    let firing = site.net.fire(site.fetch).unwrap().expect("named");
    by_hand.run_until_stalled();
    site.hand.move_on(secs(6));
    by_hand.let_go_of_all();
    site.net.catch_up().unwrap();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TimedOut);
    let mut causes = Vec::new();
    let mut cause = Error::source(&*failed.error);
    while let Some(error) = cause {
        causes.push(error.to_string());
        cause = error.source();
    }
    assert_eq!(causes, [LET_GO, "panicked: the page jammed"]);
}

/// Every cause of `failed`'s error, the nearest first.
fn causes(failed: &FiringFailed) -> Vec<String> {
    let mut causes = Vec::new();
    let mut cause = Error::source(&*failed.error);
    while let Some(error) = cause {
        causes.push(error.to_string());
        cause = error.source();
    }
    causes
}

/// The words of a letting go are lost on no path: let go of in time or past a
/// limit, its function begun or not, its future panicking as it is dropped or
/// not, and whichever call looks first, a cancel of what is in flight among
/// them, the firing tells the letting go, and the panic too, in its text or
/// as its cause.
#[test]
fn no_call_loses_the_words_of_a_letting_go() {
    for path in PATHS {
        for late in [None, Some(Limit::RealTime), Some(Limit::Deadline)] {
            for (begun, panics) in [(false, false), (true, false), (true, true)] {
                let case = format!("{path:?}, late {late:?}, begun {begun}, panics {panics}");
                let mut site = site_holding(
                    late.unwrap_or(Limit::RealTime),
                    move || panics.then(|| OnDrop(Some(Box::new(|| panic!("the page jammed"))))),
                    |_| {},
                );
                let by_hand = ByHand::new();
                site.net.set_spawner(by_hand.spawner()).unwrap();
                let firing = site.net.fire(site.fetch).unwrap().expect("named");
                if begun {
                    by_hand.run_until_stalled();
                }
                site.hand.move_on(secs(if late.is_some() { 6 } else { 1 }));
                by_hand.let_go_of_all();
                look(&mut site, path, &firing);

                let failed = failure(&firing);
                let text = failed.error_text();
                let all = [vec![text.clone()], causes(&failed)].concat().join(" | ");
                assert!(text.contains(LET_GO), "{case}: {text}");
                assert_eq!(all.contains("the page jammed"), panics, "{case}: {all}");
                let kind = late.map_or(FailureKind::Cancelled, Limit::kind);
                assert_eq!(failed.kind, kind, "{case}");
                assert!(!text.contains("the firing was cancelled"), "{case}: {text}");
            }
        }
    }
}

/// Nor does the library's own stop, at a limit or for a cancel, lose the
/// words of a future that panics as it is dropped for it.
#[test]
fn the_library_s_stop_loses_no_words_of_a_future_that_panics() {
    for late in [false, true] {
        let mut site = site_holding(
            Limit::RealTime,
            || Some(OnDrop(Some(Box::new(|| panic!("the page jammed"))))),
            |_| {},
        );
        let by_hand = ByHand::new();
        site.net.set_spawner(by_hand.spawner()).unwrap();
        let firing = site.net.fire(site.fetch).unwrap().expect("named");
        by_hand.run_until_stalled();
        if late {
            site.hand.move_on(secs(6));
            site.net.catch_up().unwrap();
        } else {
            site.net.cancel_in_flight();
        }
        let failed = failure(&firing);
        let kind = if late {
            FailureKind::TimedOut
        } else {
            FailureKind::Cancelled
        };
        assert_eq!(failed.kind, kind);
        assert!(
            failed
                .error_text()
                .ends_with("; then its transition function failed: panicked: the page jammed"),
            "{}",
            failed.error_text()
        );
    }
}
