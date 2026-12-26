//! A function that fails as its firing is ended from outside it, by its
//! real-time limit, its deadline or a cancel, with nothing abandoned, says
//! so: what ended the firing sets the kind and leads, as before, and the
//! function's own failure follows it, `<the limit or the cancel>; then its
//! transition function failed: <its error>`, or its placement function
//! failed, in `FiringFailed::later`. So for a function that returns late,
//! on a thread, inline or async, whichever call ends its firing; and for
//! an async function the engine stops between steps, or its executor lets
//! go of, whose future panics as it is dropped. One that returns well past
//! its limit, or whose future drops cleanly, is told by the limit or the
//! cancel alone. A function a cancel reaches as it returns is told
//! returned, its failure after the cancel, or abandoned, its failure on its
//! return: never neither. A write a function makes as a cancel abandons it
//! is told after the cancel where its refusal was kept first, and is a
//! write of an abandoned function, told nowhere, where it was not.
//!
//! A function on a thread waits at a gate while the test moves real time,
//! held by hand, past its limit; an inline or async one moves it itself.
//! Async functions are polled by hand.

use std::error::Error;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, Event, FailureKind, Firing, FiringFailed, Lent, Loan, ManualTime, Net, NetBuilder,
    Outcome, PassOn, PlaceRef, Placement, PlacementFunction, TakeArc, Timing, TransitionBuilder,
    TransitionId,
};

use crate::support;
use support::executors::{ByHand, Signal};
use support::gate::{Gate, PATIENCE, Returns};

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The real-time limit, on a real-time clock moved by hand.
const LIMIT: Duration = Duration::from_secs(5);

/// The net-time deadline, on a simulated clock that moves with the hand.
const DEADLINE: Duration = Duration::from_secs(300);

/// What a function that raises says.
const CRACKED: &str = "Teapot cracked as it cooled";

/// What a stopped function's future says as it panics on being dropped.
const STOPPED: &str = "Teapot cracked as it was stopped";

/// What a placement function that raises says.
const NO_ROOM: &str = "no room on the shelf for Teapot";

/// Why a function failed.
#[derive(Debug)]
struct Cracked(String);

impl fmt::Display for Cracked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for Cracked {}

/// Where `Dry` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runs {
    Thread,
    Inline,
    Async,
}

/// What ends the firing: its real-time limit or its deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Limit {
    TimedOut,
    DeadlinePassed,
}

impl Limit {
    fn kind(self) -> FailureKind {
        match self {
            Limit::TimedOut => FailureKind::TimedOut,
            Limit::DeadlinePassed => FailureKind::DeadlinePassed,
        }
    }

    /// How far the hand moves to take the firing past it.
    fn past(self) -> Duration {
        match self {
            Limit::TimedOut => LIMIT + secs(1),
            Limit::DeadlinePassed => DEADLINE + secs(60),
        }
    }
}

/// How `Dry`'s function ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// It returns `Err`.
    Raises,
    /// It panics.
    Panics,
    /// It returns, and its placement function panics.
    Places,
    /// It returns its pot.
    Returns,
}

impl Ends {
    /// What follows the limit for a function that ends so: its kind and
    /// its words.
    fn later(self) -> Option<(FailureKind, String)> {
        match self {
            Ends::Raises => Some((FailureKind::TransitionFunction, CRACKED.to_owned())),
            Ends::Panics => Some((
                FailureKind::TransitionFunction,
                format!("panicked: {CRACKED}"),
            )),
            Ends::Places => Some((
                FailureKind::PlacementFunction,
                format!("panicked: {NO_ROOM}"),
            )),
            Ends::Returns => None,
        }
    }
}

/// `Rack -(Dry)-> Shelf`, one teapot on the rack. `Dry`'s function, on a
/// thread, waits at `gate` and ends as it is told; inline or async, it
/// moves `hand` past its limit itself and then ends. Real time is `hand`'s,
/// and so is net time for a deadline.
struct Cooling {
    net: Net,
    dry: TransitionId,
    rack: PlaceRef<String>,
    shelf: PlaceRef<String>,
    gate: Gate,
    hand: ManualTime,
    by_hand: ByHand,
}

fn cooling(runs: Runs, limit: Limit, ends: Ends) -> Cooling {
    cooling_with(runs, limit, ends, 1, |_| {})
}

/// [`cooling`] with `teapots` on the rack, `Dry` declared further by
/// `declare`.
fn cooling_with(
    runs: Runs,
    limit: Limit,
    ends: Ends,
    teapots: usize,
    declare: impl FnOnce(&mut TransitionBuilder<'_>),
) -> Cooling {
    let (gate, hand, by_hand) = (Gate::new(), ManualTime::new(start()), ByHand::new());
    let mut b = NetBuilder::new();
    b.clock(match limit {
        Limit::TimedOut => Clock::real().source(hand.clone()),
        Limit::DeadlinePassed => Clock::simulated(start()).rate(1.0).source(hand.clone()),
    });
    let rack = b.place::<String>("Rack");
    let shelf = b.place::<String>("Shelf");
    b.seed(rack, vec!["Teapot".to_owned(); teapots]);
    let inputs = (TakeArc::new(rack).named("pot"),);
    let outputs = (shelf.named("pot"),);
    let (held, moves) = (gate.clone(), hand.clone());
    // Ends past the limit: held at the gate on a thread, else moving the
    // hand itself.
    let past = move || {
        if runs == Runs::Thread {
            held.pass();
        } else {
            moves.move_on(limit.past());
        }
    };
    let ends_so = move |pot: String| -> Result<(String,), Cracked> {
        match ends {
            Ends::Raises => Err(Cracked(format!("{pot} cracked as it cooled"))),
            Ends::Panics => panic!("{pot} cracked as it cooled"),
            Ends::Places | Ends::Returns => Ok((pot,)),
        }
    };
    let onto_the_shelf = |pot: String| -> Placement { panic!("no room on the shelf for {pot}") };
    let mut dry = match (runs, ends) {
        (Runs::Async, Ends::Places) => b.transition_async(
            "Dry",
            inputs,
            outputs,
            (move |pot: Loan<String>| {
                let past = past.clone();
                async move {
                    past();
                    (*pot).clone()
                }
            })
            .placement_function("onto_the_shelf", onto_the_shelf),
        ),
        (Runs::Async, _) => b.transition_async("Dry", inputs, outputs, move |pot: Loan<String>| {
            let (past, ends_so) = (past.clone(), ends_so);
            async move {
                past();
                ends_so((*pot).clone())
            }
        }),
        (_, Ends::Places) => b.transition(
            "Dry",
            inputs,
            outputs,
            (move |pot: Lent<String>| {
                past();
                (*pot).clone()
            })
            .placement_function("onto_the_shelf", onto_the_shelf),
        ),
        _ => b.transition("Dry", inputs, outputs, move |pot: Lent<String>| {
            past();
            ends_so((*pot).clone())
        }),
    };
    match limit {
        Limit::TimedOut => dry.real_time_limit(LIMIT),
        Limit::DeadlinePassed => dry
            .real_time_limit(secs(600))
            .net_time_deadline(Timing::after(DEADLINE)),
    };
    if runs == Runs::Inline {
        dry.inline();
    }
    declare(&mut dry);
    let dry = dry.id();
    let mut net = b.build().unwrap();
    if runs == Runs::Async {
        net.set_spawner(by_hand.spawner()).unwrap();
    }
    net.record_events(true);
    Cooling {
        net,
        dry,
        rack,
        shelf,
        gate,
        hand,
        by_hand,
    }
}

impl Cooling {
    /// Fires `Dry` and, once its function has ended past its limit, no
    /// call on the net having looked meanwhile, lands it.
    fn ended(&mut self, runs: Runs, limit: Limit) -> Firing {
        let returns = Returns::of(&mut self.net);
        let firing = self.net.fire(self.dry).unwrap().expect("named");
        match runs {
            Runs::Thread => {
                self.gate.arrivals(1);
                self.hand.move_on(limit.past());
                self.gate.open();
                returns.next();
            }
            Runs::Async => {
                self.by_hand.run_until_stalled();
                returns.next();
            }
            Runs::Inline => {
                assert!(
                    firing.outcome().is_some(),
                    "an inline one lands as it launches"
                );
            }
        }
        self.net.catch_up().unwrap();
        firing
    }

    /// The `Failed` and `TryFailed` events told since, as (kind, error).
    fn told(&mut self) -> Vec<(FailureKind, String)> {
        self.net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed { kind, error, .. } | Event::TryFailed { kind, error, .. } => {
                    Some((kind, error))
                }
                _ => None,
            })
            .collect()
    }

    /// Nothing landed, the teapot is back on the rack, and nothing runs on.
    fn as_before(&self) {
        assert_eq!(self.net.count(self.rack.id()), 1, "the teapot is back");
        assert_eq!(self.net.count(self.shelf.id()), 0, "nothing landed");
        assert!(self.net.abandoned().is_empty(), "nothing runs on");
    }
}

/// The failure `firing` ended with.
fn failure(firing: &Firing) -> FiringFailed {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed.clone(),
        other => panic!("failed, not {other:?}"),
    }
}

/// The text a firing that failed with `failed`, of the limit's kind and
/// what followed it, tells: the limit, then the later failure.
fn after_the_limit(failed: &FiringFailed, later: Option<&(FailureKind, String)>) -> String {
    let words = |kind: FailureKind| match kind {
        FailureKind::PlacementFunction => "its placement function failed",
        _ => "its transition function failed",
    };
    match later {
        Some((kind, said)) => format!("{}; then {}: {said}", failed.error, words(*kind)),
        None => failed.error.to_string(),
    }
}

#[test]
fn a_function_that_ends_past_its_limit_is_told_by_the_limit_then_its_own_failure() {
    for runs in [Runs::Thread, Runs::Inline, Runs::Async] {
        for limit in [Limit::TimedOut, Limit::DeadlinePassed] {
            for ends in [Ends::Raises, Ends::Panics, Ends::Places, Ends::Returns] {
                let case = format!("{runs:?}, {limit:?}, {ends:?}");
                let mut c = cooling(runs, limit, ends);
                let firing = c.ended(runs, limit);
                let failed = failure(&firing);
                assert_eq!(failed.kind, limit.kind(), "{case}: the limit sets the kind");
                // A function that failed failed late; one that returned
                // ended late.
                let late = if ends == Ends::Returns {
                    ": it ended late, and its result is refused"
                } else {
                    ": it failed late"
                };
                assert!(failed.error.to_string().ends_with(late), "{case}: {failed}");
                let later = ends.later();
                assert_eq!(
                    failed
                        .later
                        .as_ref()
                        .map(|later| (later.kind, later.error.to_string())),
                    later,
                    "{case}"
                );
                // What it failed with is the limit's source too.
                assert_eq!(
                    Error::source(&*failed.error).map(ToString::to_string),
                    later.as_ref().map(|(_, said)| said.clone()),
                    "{case}"
                );
                let both = after_the_limit(&failed, later.as_ref());
                assert_eq!(failed.error_text(), both, "{case}");
                assert_eq!(
                    c.told(),
                    [(limit.kind(), both)],
                    "{case}: the Failed says so"
                );
                c.as_before();
            }
        }
    }
}

/// Two firings whose functions raise past their limit, ended in one call:
/// the first as it lands, the second found ended by the landing's look at
/// the net before it, and told first. Each is told the same way, its
/// `Failed` or, with a try left, its `TryFailed`.
#[test]
fn a_function_on_a_thread_that_raises_past_its_limit_is_told_alike_whenever_a_call_looks() {
    for tries in [1, 2] {
        let mut c = cooling_with(Runs::Thread, Limit::TimedOut, Ends::Raises, 2, |dry| {
            dry.auto_concurrency(2);
            if tries > 1 {
                dry.tries(tries)
                    .wait_between_tries(Timing::after(Duration::ZERO));
            }
        });
        let dry = c.dry;
        let returns = Returns::of(&mut c.net);
        let firings = [
            c.net.fire(dry).unwrap().expect("named"),
            c.net.fire(dry).unwrap().expect("named"),
        ];
        c.gate.arrivals(2);
        c.hand.move_on(Limit::TimedOut.past());
        c.gate.open();
        returns.take(2);
        c.net.catch_up().unwrap();
        let told: Vec<(petritype::FiringId, FailureKind, String)> = c
            .net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed {
                    firing,
                    kind,
                    error,
                    ..
                }
                | Event::TryFailed {
                    firing,
                    kind,
                    error,
                    ..
                } => Some((firing, kind, error)),
                _ => None,
            })
            .collect();
        let both = |firing: petritype::FiringId| {
            format!(
                "firing {firing} of transition \"Dry\" ran out of its real_time_limit of 5 s: it \
                 failed late; then its transition function failed: {CRACKED}"
            )
        };
        let (first, second) = (firings[0].id(), firings[1].id());
        assert_eq!(
            told,
            [
                (second, FailureKind::TimedOut, both(second)),
                (first, FailureKind::TimedOut, both(first))
            ],
            "tries {tries}: the one swept first"
        );
        assert!(c.net.abandoned().is_empty(), "tries {tries}");
        if tries == 1 {
            for firing in &firings {
                let failed = failure(firing);
                assert_eq!(failed.error_text(), both(firing.id()));
                let timed_out = failed
                    .error
                    .downcast_ref::<petritype::TimedOut>()
                    .expect("timed out");
                assert!(timed_out.begun && !timed_out.abandoned);
            }
        } else {
            // The next tries, in time, end as the gate lets them.
            returns.take(2);
            c.net.catch_up().unwrap();
        }
        assert_eq!(c.net.count(c.rack.id()), 2, "tries {tries}");
    }
}

/// A try that ends past its limit, followed by another, tells both on its
/// `TryFailed`, and the last try on the firing's `Failed`.
#[test]
fn a_try_that_raises_past_its_limit_tells_both() {
    let mut c = cooling_with(Runs::Inline, Limit::TimedOut, Ends::Raises, 1, |dry| {
        dry.tries(2)
            .wait_between_tries(Timing::after(Duration::ZERO));
    });
    // The fire makes both tries, the second due as the first failed.
    let firing = c.net.fire(c.dry).unwrap().expect("named");
    let failed = failure(&firing);
    let both = format!(
        "{}; then its transition function failed: {CRACKED}",
        failed.error
    );
    assert_eq!(
        c.told(),
        [
            (FailureKind::TimedOut, both.clone()),
            (FailureKind::TimedOut, both)
        ]
    );
    c.as_before();
}

/// How the test ends an async function's firing while the function waits
/// between steps.
#[derive(Debug, Clone, Copy)]
enum Stop {
    TimedOut,
    DeadlinePassed,
    Cancelled,
    /// Its executor lets go of its task.
    LetGo,
}

/// What a waiting async function holds, whose `Drop` panics where it
/// `jams`.
struct Jam {
    jams: bool,
}

impl Drop for Jam {
    fn drop(&mut self) {
        if self.jams && !thread::panicking() {
            panic!("{STOPPED}");
        }
    }
}

/// An async function stopped between steps, by the engine at its limit or
/// a cancel, or by its executor, whose future panics as it is dropped:
/// what ended the firing leads, and the panic follows it. One whose future
/// drops cleanly is told by what ended the firing alone.
#[test]
fn an_async_function_whose_future_panics_as_it_is_stopped_is_told_after_the_stop() {
    for stop in [
        Stop::TimedOut,
        Stop::DeadlinePassed,
        Stop::Cancelled,
        Stop::LetGo,
    ] {
        for jams in [true, false] {
            let case = format!("{stop:?}, jams {jams}");
            let (hand, by_hand, signal) = (ManualTime::new(start()), ByHand::new(), Signal::new());
            let mut b = NetBuilder::new();
            b.clock(match stop {
                Stop::DeadlinePassed => Clock::simulated(start()).rate(1.0).source(hand.clone()),
                _ => Clock::real().source(hand.clone()),
            });
            let rack = b.place::<String>("Rack");
            let shelf = b.place::<String>("Shelf");
            b.seed(rack, ["Teapot".to_owned()]);
            let waits = signal.clone();
            let dry = b
                .transition_async(
                    "Dry",
                    (TakeArc::new(rack).named("pot"),),
                    (shelf.named("pot"),),
                    move |pot: Loan<String>| {
                        let signal = waits.clone();
                        async move {
                            let _jam = Jam { jams };
                            signal.wait().await;
                            ((*pot).clone(),)
                        }
                    },
                )
                .real_time_limit(match stop {
                    Stop::DeadlinePassed => secs(600),
                    _ => LIMIT,
                })
                .net_time_deadline(Timing::after(DEADLINE))
                .id();
            let mut net = b.build().unwrap();
            net.set_spawner(by_hand.spawner()).unwrap();
            net.record_events(true);

            let firing = net.fire(dry).unwrap().expect("named");
            by_hand.run_until_stalled();
            assert_eq!(signal.arrived(), 1, "{case}: it waits between steps");
            let ended = match stop {
                Stop::TimedOut => {
                    hand.move_on(LIMIT + secs(1));
                    net.catch_up().unwrap()
                }
                Stop::DeadlinePassed => {
                    hand.move_on(DEADLINE);
                    net.catch_up().unwrap()
                }
                Stop::Cancelled => net.cancel_in_flight(),
                Stop::LetGo => {
                    by_hand.let_go_of_all();
                    net.catch_up().unwrap()
                }
            };
            assert_eq!(ended, std::slice::from_ref(&firing), "{case}");
            let failed = failure(&firing);
            let kind = match stop {
                Stop::TimedOut => FailureKind::TimedOut,
                Stop::DeadlinePassed => FailureKind::DeadlinePassed,
                Stop::Cancelled | Stop::LetGo => FailureKind::Cancelled,
            };
            assert_eq!(failed.kind, kind, "{case}: what ended it sets the kind");
            let later = jams.then(|| {
                (
                    FailureKind::TransitionFunction,
                    format!("panicked: {STOPPED}"),
                )
            });
            assert_eq!(
                failed
                    .later
                    .as_ref()
                    .map(|later| (later.kind, later.error.to_string())),
                later,
                "{case}"
            );
            // A limit or a cancel that stopped it keeps the panic as its
            // source; its executor's letting go has none.
            if !matches!(stop, Stop::LetGo) {
                assert_eq!(
                    Error::source(&*failed.error).map(ToString::to_string),
                    later.as_ref().map(|(_, said)| said.clone()),
                    "{case}"
                );
            }
            let both = after_the_limit(&failed, later.as_ref());
            assert_eq!(failed.error_text(), both, "{case}");
            let told: Vec<(FailureKind, String, bool)> = net
                .drain_events()
                .filter_map(|event| match event {
                    Event::Failed {
                        kind,
                        error,
                        abandoned,
                        ..
                    } => Some((kind, error, abandoned)),
                    _ => None,
                })
                .collect();
            assert_eq!(told, [(kind, both, false)], "{case}");
            assert_eq!(net.count(rack.id()), 1, "{case}: the teapot is back");
            assert!(net.abandoned().is_empty(), "{case}");
            signal.give();
            by_hand.run_until_stalled();
        }
    }
}

/// What `File`'s function fails with: its words, read past `display` the
/// first time only. The net first reads them as it asks whether the failure
/// passes the function's refused write on, once the function is marked
/// returned and before its result reaches the net: there the test holds the
/// function's thread.
struct HeldWords {
    display: Gate,
    read: AtomicBool,
}

impl fmt::Debug for HeldWords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HeldWords")
    }
}

impl fmt::Display for HeldWords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.read.swap(true, Ordering::SeqCst) {
            self.display.pass();
        }
        f.write_str(CRACKED)
    }
}

impl Error for HeldWords {}

/// `File` takes the unit from `Field`, reaching its port `Orders In`, and
/// puts a note into its `Notes`, which is no port: the unit refuses it. The
/// function tells the refusal on `refusals`, goes on, waits at `hold`, and
/// fails with [`HeldWords`] read past `display`. Its returns are heard on
/// `returns`, through `wake_on_return`.
struct Filing {
    net: Net,
    file: TransitionId,
    field: PlaceRef<Net>,
    hold: Gate,
    display: Gate,
    refusals: Receiver<String>,
    returns: Receiver<()>,
}

fn filing() -> Filing {
    let (hold, display) = (Gate::new(), Gate::new());
    let (tell, refusals) = mpsc::channel();
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders In");
    b.place::<String>("Notes");
    b.port(orders);
    let unit = b.build().unwrap();
    let mut b = NetBuilder::new();
    let field = b.place_nested::<Net>("Field");
    b.seed(field, [unit]);
    let (held, words) = (hold.clone(), display.clone());
    let file = b
        .transition(
            "File",
            (TakeArc::new(field).reaching(["Orders In"]).named("unit"),),
            (field.named("back").passing_on("unit"),),
            move |unit: Lent<Net>| -> Result<(PassOn<Net>,), HeldWords> {
                let carried = unit.net();
                let notes = carried.place_ref::<String>("Notes").expect("Notes");
                let refused = carried
                    .put(notes, "Forged".to_owned())
                    .expect_err("Notes is no port");
                tell.send(refused.to_string()).expect("the test listens");
                held.pass();
                Err(HeldWords {
                    display: words.clone(),
                    read: AtomicBool::new(false),
                })
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let (tell, returns) = mpsc::channel();
    net.wake_on_return(move || {
        // A test that has stopped listening has gone.
        let _ = tell.send(());
    });
    Filing {
        net,
        file,
        field,
        hold,
        display,
        refusals,
        returns,
    }
}

/// A cancel of what is in flight reaches a function on a thread that went
/// on from a refused write and failed. Marked returned before the cancel
/// looks, its result not yet with the net, it is not abandoned: the cancel
/// is told, then the refused write, with the function's own failure the
/// cancel's source, and nothing is told on its return. Still running as the
/// cancel looks, and failing as the cancel tells the firing failed, it is
/// abandoned: the cancel, then the refused write, and its own failure on
/// its return. Nothing is lost either way.
#[test]
fn a_function_a_cancel_reaches_as_it_returns_is_returned_or_abandoned_and_loses_nothing() {
    for returned in [true, false] {
        let case = if returned { "returned" } else { "running" };
        let mut f = filing();
        if returned {
            f.hold.open();
        } else {
            f.display.open();
        }
        let firing = f.net.fire(f.file).unwrap().expect("named");
        let refusal = f
            .refusals
            .recv_timeout(PATIENCE)
            .expect("the write is refused");
        let returns = if returned {
            // Marked returned, its thread held as the net reads its words.
            f.display.arrivals(1);
            Some(f.returns)
        } else {
            f.hold.arrivals(1);
            // Abandoned as the cancel looks, it fails and returns while the
            // cancel tells its firing failed.
            let (hold, returns) = (f.hold.clone(), f.returns);
            f.net.observe(move |event, _, _| {
                if matches!(event, Event::Failed { .. }) {
                    hold.open();
                    returns
                        .recv_timeout(PATIENCE)
                        .expect("the function returns");
                }
            });
            None
        };
        assert_eq!(
            f.net.cancel_in_flight(),
            std::slice::from_ref(&firing),
            "{case}"
        );
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::Cancelled, "{case}");
        let words = format!(
            "the firing was cancelled before it landed; then its transition function failed: \
             {refusal}"
        );
        assert_eq!(
            failed.error_text(),
            words,
            "{case}: the refused write follows"
        );
        assert_eq!(
            Error::source(&*failed.error).map(ToString::to_string),
            returned.then(|| CRACKED.to_owned()),
            "{case}: a function that had returned failed before the cancel"
        );
        assert_eq!(f.net.abandoned().len(), usize::from(!returned), "{case}");
        if let Some(returns) = returns {
            f.display.open();
            returns
                .recv_timeout(PATIENCE)
                .expect("the function returns");
        }
        f.net.catch_up().unwrap();
        let told: Vec<(&str, Option<String>, bool)> = f
            .net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed {
                    error, abandoned, ..
                } => Some(("Failed", Some(error), abandoned)),
                Event::FunctionReturned { error, .. } => Some(("FunctionReturned", error, false)),
                _ => None,
            })
            .collect();
        let mut expected = vec![("Failed", Some(words), !returned)];
        if !returned {
            expected.push(("FunctionReturned", Some(CRACKED.to_owned()), false));
        }
        assert_eq!(told, expected, "{case}");
        assert!(f.net.abandoned().is_empty(), "{case}");
        assert_eq!(f.net.count(f.field.id()), 1, "{case}: the unit is back");
    }
}

/// A token whose two nets share the name `a`, which no place takes: its
/// `nets` waits at `gate` the first time it is asked, where a write of it
/// has passed the check that its firing is not abandoned and is not yet
/// judged.
struct Doubled {
    a: Net,
    b: Net,
    gate: Gate,
    asked: AtomicBool,
}

impl fmt::Debug for Doubled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Doubled")
    }
}

impl petritype::Nested for Doubled {
    fn nets(&self) -> Vec<(&str, &Net)> {
        if !self.asked.swap(true, Ordering::SeqCst) {
            self.gate.pass();
        }
        vec![("a", &self.a), ("a", &self.b)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("a", &mut self.a), ("a", &mut self.b)]
    }
}

/// A cancel of what is in flight meets a function on a thread that puts a
/// [`Doubled`] into a port of the unit it took, a write refused for its own
/// fault, and then goes on and returns. Its refusal kept before the cancel
/// abandons the function, the cancel takes it and tells it after itself.
/// Judged after, the write is one of an abandoned function: the function is
/// answered its own refusal all the same, and nothing tells it, neither the
/// `Failed` nor the function's return.
#[test]
fn a_write_judged_as_its_function_is_abandoned_is_told_by_the_moment_its_refusal_is_kept() {
    for kept_first in [true, false] {
        let case = if kept_first {
            "kept first"
        } else {
            "judged after"
        };
        let (judged, hold) = (Gate::new(), Gate::new());
        if kept_first {
            judged.open();
        } else {
            hold.open();
        }
        let (tell, answered) = mpsc::channel();
        let mut b = NetBuilder::new();
        let crates = b.place_nested::<Doubled>("Crates");
        b.port(crates);
        let unit = b.build().unwrap();
        let mut b = NetBuilder::new();
        let field = b.place_nested::<Net>("Field");
        b.seed(field, [unit]);
        let (at_the_check, held) = (judged.clone(), hold.clone());
        let file = b
            .transition(
                "File",
                (TakeArc::new(field).reaching(["Crates"]).named("unit"),),
                (field.named("back").passing_on("unit"),),
                move |unit: Lent<Net>| {
                    let carried = unit.net();
                    let crates = carried.place_ref::<Doubled>("Crates").expect("Crates");
                    let doubled = Doubled {
                        a: NetBuilder::new().build().unwrap(),
                        b: NetBuilder::new().build().unwrap(),
                        gate: at_the_check.clone(),
                        asked: AtomicBool::new(false),
                    };
                    let refused = carried.put(crates, doubled).expect_err("two nets named a");
                    tell.send(refused.to_string()).expect("the test listens");
                    held.pass();
                    (unit.pass_on(),)
                },
            )
            .id();
        let mut net = b.build().unwrap();
        net.record_events(true);
        let returns = Returns::of(&mut net);
        let firing = net.fire(file).unwrap().expect("named");
        let refusal = if kept_first {
            let refusal = answered.recv_timeout(PATIENCE).expect("refused");
            hold.arrivals(1);
            Some(refusal)
        } else {
            judged.arrivals(1);
            None
        };
        assert_eq!(
            net.cancel_in_flight(),
            std::slice::from_ref(&firing),
            "{case}"
        );
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::Cancelled, "{case}");
        let words = match &refusal {
            Some(refusal) => format!(
                "the firing was cancelled before it landed; then its transition function failed: \
                 {refusal}"
            ),
            None => "the firing was cancelled before it landed".to_owned(),
        };
        assert_eq!(failed.error_text(), words, "{case}");
        assert_eq!(net.abandoned().len(), 1, "{case}: it runs on, abandoned");
        judged.open();
        hold.open();
        let refusal = refusal.unwrap_or_else(|| answered.recv_timeout(PATIENCE).expect("refused"));
        assert!(
            refusal.starts_with("a token for place \"Crates\" carries two nets named \"a\""),
            "{case}: the function is answered its own refusal: {refusal}"
        );
        returns.next();
        net.catch_up().unwrap();
        let told: Vec<(&str, Option<String>, bool)> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed {
                    error, abandoned, ..
                } => Some(("Failed", Some(error), abandoned)),
                Event::FunctionReturned { error, .. } => Some(("FunctionReturned", error, false)),
                _ => None,
            })
            .collect();
        assert_eq!(
            told,
            [
                ("Failed", Some(words), true),
                ("FunctionReturned", None, false)
            ],
            "{case}"
        );
        assert!(net.abandoned().is_empty(), "{case}");
        assert_eq!(net.count(field.id()), 1, "{case}: the unit is back");
    }
}

/// A transition of two tries whose first try runs out of its real-time limit
/// while a write of its function, a [`Doubled`] into a port of the unit it
/// took, has passed the check that its function is not abandoned and is
/// not yet judged: the try is abandoned and its firing goes between tries.
/// The write, judged once the try has ended, is refused for its own fault,
/// and the function is answered so; once the function has returned, the
/// second try launches and lands. Nothing of the refusal is left on the
/// firing for the second try to fail with, and nothing tells it: the first
/// try is told timed out alone and its function's return with no error.
#[test]
fn a_refusal_met_after_a_try_has_ended_is_not_the_next_tries() {
    let judged = Gate::new();
    let (tell, answered) = mpsc::channel();
    let hand = ManualTime::new(start());
    let mut b = NetBuilder::new();
    let crates = b.place_nested::<Doubled>("Crates");
    b.port(crates);
    let unit = b.build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()).source(hand.clone()));
    let field = b.place_nested::<Net>("Field");
    b.seed(field, [unit]);
    let at_the_check = judged.clone();
    let first = AtomicBool::new(true);
    let mut file = b.transition(
        "File",
        (TakeArc::new(field).reaching(["Crates"]).named("unit"),),
        (field.named("back").passing_on("unit"),),
        move |unit: Lent<Net>| {
            if first.swap(false, Ordering::SeqCst) {
                let carried = unit.net();
                let crates = carried.place_ref::<Doubled>("Crates").expect("Crates");
                let doubled = Doubled {
                    a: NetBuilder::new().build().unwrap(),
                    b: NetBuilder::new().build().unwrap(),
                    gate: at_the_check.clone(),
                    asked: AtomicBool::new(false),
                };
                let refused = carried.put(crates, doubled).expect_err("two nets named a");
                tell.send(refused.to_string()).expect("the test listens");
            }
            (unit.pass_on(),)
        },
    );
    file.real_time_limit(LIMIT)
        .tries(2)
        .wait_between_tries(Timing::after(Duration::ZERO));
    let file = file.id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let returns = Returns::of(&mut net);
    let firing = net.fire(file).unwrap().expect("named");
    judged.arrivals(1);
    hand.move_on(LIMIT);
    net.catch_up().unwrap();
    assert!(firing.is_between_tries(), "the first try ended, abandoned");
    assert_eq!(net.abandoned().len(), 1, "its function runs on");
    judged.open();
    let refusal = answered.recv_timeout(PATIENCE).expect("refused");
    assert!(
        refusal.starts_with("a token for place \"Crates\" carries two nets named \"a\""),
        "the function is answered its own refusal: {refusal}"
    );
    returns.next();
    // The call tells the return, and the second try, due at once, launches.
    net.catch_up().unwrap();
    net.wait(std::slice::from_ref(&firing)).unwrap();
    assert!(
        firing.outcome().is_some_and(Outcome::landed),
        "the second try lands: {:?}",
        firing.outcome()
    );
    let told: Vec<String> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::TryFailed {
                try_number,
                kind,
                error,
                abandoned,
                ..
            } => Some(format!(
                "try_failed {try_number} {kind:?} abandoned {abandoned}: {}",
                error.contains("Crates")
            )),
            Event::FunctionReturned { error, .. } => Some(format!("function_returned {error:?}")),
            Event::TryLaunched { try_number, .. } => Some(format!("try_launched {try_number}")),
            Event::Landed { .. } => Some("landed".to_owned()),
            Event::Failed { error, .. } => Some(format!("failed: {error}")),
            _ => None,
        })
        .collect();
    assert_eq!(
        told,
        [
            "try_failed 1 TimedOut abandoned true: false",
            "function_returned None",
            "try_launched 2",
            "landed",
        ]
    );
    assert!(net.abandoned().is_empty());
    assert_eq!(net.count(field.id()), 1, "the unit is back");
    let token = net.tokens(field.id()).next().unwrap().0;
    let unit = net.nested(field.id(), token).unwrap()[0].1;
    let crates = unit.place_named("Crates").unwrap();
    assert_eq!(unit.count(crates), 0, "the refused write is not applied");
}
