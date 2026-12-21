//! How a firing ends, crossed: what ends it, how its function runs, what
//! the function does at or after that moment, and who lands or notices it.
//! For every combination that can occur in Rust, the decided rules hold:
//!
//! - the kind told is that of what ended the firing first, and a failure of
//!   its function afterwards is told after it and never in its place;
//! - a firing ended from outside places no output, and its tokens go back;
//! - a write its function asks once the end has come is refused at once
//!   (`NetError::FiringAbandoned`) and is not told as a failure of its own;
//! - an abandoned function's return, `FunctionReturned`, is told after the
//!   end;
//! - the threads in use change only at moments the net tells, never exceed
//!   the thread limit, 1, and read zero at the end;
//! - nothing lands twice.
//!
//! What ends `Park`: it lands; its function fails; its try fails with a try
//! remaining, the next landing; its real-time limit or its net-time
//! deadline is reached, the function moving real time past it itself; a
//! cancel of what is in flight; a run's stop. `Park` runs on a thread, as an
//! async task, or inline. At the moment its end comes it returns, fails,
//! writes into the garage it took, reads it, or keeps running, to write,
//! read and fail once the end has been noticed. Who lands or notices
//! it: the call (`fire` and then `wait` for it, as `fire_with` with
//! `Launch::WAIT` does; for a cancel the cancel itself, and for an inline
//! function the fire), a catch-up of its net, a call on the net around it
//! (`Park` then in a subnet), a sequential or a concurrent run, or the
//! runner's wake.
//!
//! How each interleaving is fixed, with no hook into the library: a function
//! on a thread, or an async one, waits at a gate as it begins, blocking
//! inside its task's step, so that the engine cannot drop its future while
//! the test acts. A call that would notice a limit is made only once the
//! function that moved real time past it has returned, since a call that
//! waits looks again at each move of the time; a function that keeps
//! running waits at a second gate, which the net's observer opens as the
//! end is told. A cancel's turn: `Idle`, reserved before `Park` launches, is
//! the first firing the cancel ends, and as its failure is told the observer
//! lets `Park`'s function do what the case says and return, before the
//! cancel comes to it; one that keeps running stays at its gate. A cancel or
//! a stop in a run, and a catch-up inside a run, are made by the run's
//! `each_round`, which a run calls before its first round. Real time moves
//! only by hand, and nothing sleeps or polls.
//!
//! A combination that cannot occur is left out by [`cannot_occur`], which
//! says why.

use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal, RunSummary};
use petritype::{
    Clock, Counts, Event, FailureKind, Firing, Launch, Lent, Loan, ManualTime, Net, NetBuilder,
    NetError, Outcome, PassOn, PlaceId, TakeArc, Timing, TransitionId,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

/// The executors the core crate's tests share; they read [`gate::PATIENCE`].
#[path = "../../petritype/tests/support/executors.rs"]
#[allow(dead_code)]
mod executors;

use executors::Pool;
use gate::{Gate, PATIENCE};

/// 2027-01-15T08:00:00Z.
fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// `Park`'s real-time limit.
const LIMIT: Duration = Duration::from_secs(5);

/// `Park`'s net-time deadline after its launch, where it has one; its
/// real-time limit is then ten minutes.
const DEADLINE: Duration = Duration::from_secs(60);

/// How far a function that passes its limit moves real time.
const PAST: Duration = Duration::from_secs(120);

/// What `Park`'s own failure says.
const BROKE: &str = "the car broke";

/// What a cancelled firing fails with.
const CANCELLED: &str = "the firing was cancelled before it landed";

/// How a firing whose function is abandoned ends its limit's words.
const ABANDONED: &str =
    "its function, abandoned, has not returned, and no net launches beside it until it returns";

// ----- the axes ------------------------------------------------------------------------------

/// What ends `Park`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Lands,
    Fails,
    TriesAgain,
    RealTimeLimit,
    Deadline,
    Cancel,
    RunCancelled,
    RunStopped,
}

impl End {
    const ALL: [End; 8] = [
        End::Lands,
        End::Fails,
        End::TriesAgain,
        End::RealTimeLimit,
        End::Deadline,
        End::Cancel,
        End::RunCancelled,
        End::RunStopped,
    ];

    /// The kind of an end from outside the function, `None` for any other.
    fn kind(self) -> Option<FailureKind> {
        match self {
            End::RealTimeLimit => Some(FailureKind::TimedOut),
            End::Deadline => Some(FailureKind::DeadlinePassed),
            End::Cancel => Some(FailureKind::Cancelled),
            _ => None,
        }
    }

    fn limit(self) -> bool {
        matches!(self, End::RealTimeLimit | End::Deadline)
    }
}

/// How `Park`'s function runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runs {
    Thread,
    Async,
    Inline,
}

impl Runs {
    const ALL: [Runs; 3] = [Runs::Thread, Runs::Async, Runs::Inline];
}

/// What `Park`'s function does at the moment its end comes, or after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Returns,
    Fails,
    Writes,
    Reads,
    KeepsRunning,
}

impl Does {
    const ALL: [Does; 5] = [
        Does::Returns,
        Does::Fails,
        Does::Writes,
        Does::Reads,
        Does::KeepsRunning,
    ];
}

/// Who lands `Park`, or notices its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    TheCall,
    CatchUp,
    Around,
    Sequential,
    Concurrent,
    RunnersWake,
}

impl Who {
    const ALL: [Who; 6] = [
        Who::TheCall,
        Who::CatchUp,
        Who::Around,
        Who::Sequential,
        Who::Concurrent,
        Who::RunnersWake,
    ];

    fn runs(self) -> bool {
        matches!(self, Who::Sequential | Who::Concurrent)
    }

    /// How a run of this lander goes: sequential for a sequential run,
    /// else concurrent, with the thread limit of 1.
    fn mode(self) -> Mode {
        if self == Who::Sequential {
            Mode::Sequential
        } else {
            Mode::ConcurrentWith {
                threads: NonZeroUsize::MIN,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Case {
    end: End,
    runs: Runs,
    does: Does,
    who: Who,
}

impl Case {
    /// Whether `Park` lands.
    fn lands(self) -> bool {
        matches!(self.end, End::Lands | End::TriesAgain)
            || (self.end == End::RunStopped && self.does != Does::Fails)
    }

    /// Whether its function is still running as its end is noticed.
    fn abandoned(self) -> bool {
        self.does == Does::KeepsRunning
    }

    /// `Park`'s firing's number: 2 where `Idle` was reserved first, to be
    /// cancelled first.
    fn firing(self) -> u64 {
        if self.end == End::Cancel { 2 } else { 1 }
    }

    /// Whether a run of the library's going as `Park` fails ends with its
    /// failure: a failure ends a run, whoever lands it, a cancel excepted.
    fn ends_the_run(self) -> bool {
        (self.who.runs() && matches!(self.end, End::Fails | End::RealTimeLimit | End::Deadline))
            || (self.end == End::RunStopped && self.does == Does::Fails)
    }
}

/// A rule that leaves a combination out, as one that cannot occur in Rust,
/// each saying why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeftOut {
    /// No run of Rust's can be cancelled: a run is a call that holds its
    /// net until it ends, and only its signal's stop ends it early, which
    /// cancels nothing.
    NoRunIsCancelled,
    /// An inline function runs within the call that launches it: no cancel
    /// or stop comes while it runs.
    InlineIsNotStopped,
    /// An inline firing has landed, failed or gone between tries before the
    /// call that launched it answers.
    InlineEndsInItsCall,
    /// An async function does not reach into the nets of the tokens it
    /// takes (`BuildError::AsyncRefused`), so it writes into none.
    AsyncReachesNothing,
    /// Only an end from outside leaves a function running, and an inline
    /// one cannot be cut off.
    OnlyAnEndFromOutside,
    /// A function that fails does not land.
    FailingDoesNotLand,
    /// A function that returns fails no firing and no try.
    ReturningFailsNothing,
    /// The runner cancels what is in flight only as it resets or loads, one
    /// request at a time, its net then replaced: its wake never comes
    /// inside that.
    TheRunnerCancelsOnReset,
    /// The call is the run, crossed by its mode.
    TheCallIsTheRun,
    /// A cancel ends every firing in flight within its own call, so no
    /// other call of the net lands one: a catch-up after it only tells the
    /// return, as every case's last does.
    ACancelEndsWhatItCancels,
}

impl LeftOut {
    const ALL: [LeftOut; 10] = [
        LeftOut::NoRunIsCancelled,
        LeftOut::InlineIsNotStopped,
        LeftOut::InlineEndsInItsCall,
        LeftOut::AsyncReachesNothing,
        LeftOut::OnlyAnEndFromOutside,
        LeftOut::FailingDoesNotLand,
        LeftOut::ReturningFailsNothing,
        LeftOut::TheRunnerCancelsOnReset,
        LeftOut::TheCallIsTheRun,
        LeftOut::ACancelEndsWhatItCancels,
    ];
}

/// The rule that leaves `case` out, as one that cannot occur in Rust, or
/// `None` where it can.
fn cannot_occur(case: Case) -> Option<LeftOut> {
    let Case {
        end,
        runs,
        does,
        who,
    } = case;
    let rule = if end == End::RunCancelled {
        LeftOut::NoRunIsCancelled
    } else if runs == Runs::Inline && matches!(end, End::Cancel | End::RunStopped) {
        LeftOut::InlineIsNotStopped
    } else if runs == Runs::Inline && who != Who::TheCall {
        LeftOut::InlineEndsInItsCall
    } else if runs == Runs::Async && does == Does::Writes {
        LeftOut::AsyncReachesNothing
    } else if does == Does::KeepsRunning && (end.kind().is_none() || runs == Runs::Inline) {
        LeftOut::OnlyAnEndFromOutside
    } else if end == End::Lands && does == Does::Fails {
        LeftOut::FailingDoesNotLand
    } else if matches!(end, End::Fails | End::TriesAgain) && does == Does::Returns {
        LeftOut::ReturningFailsNothing
    } else if who == Who::RunnersWake && end == End::Cancel {
        LeftOut::TheRunnerCancelsOnReset
    } else if who == Who::TheCall && end == End::RunStopped {
        LeftOut::TheCallIsTheRun
    } else if who == Who::CatchUp && end == End::Cancel {
        LeftOut::ACancelEndsWhatItCancels
    } else {
        return None;
    };
    Some(rule)
}

/// Every combination, those that cannot occur included.
fn combinations() -> impl Iterator<Item = Case> {
    End::ALL.into_iter().flat_map(|end| {
        Runs::ALL.into_iter().flat_map(move |runs| {
            Does::ALL.into_iter().flat_map(move |does| {
                Who::ALL.into_iter().map(move |who| Case {
                    end,
                    runs,
                    does,
                    who,
                })
            })
        })
    })
}

// ----- what the function does, and what the test sees -----------------------------------------

/// `Park`'s own failure.
#[derive(Debug)]
struct Broke;

impl std::fmt::Display for Broke {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(BROKE)
    }
}

impl std::error::Error for Broke {}

/// What an act of `Park`'s function came to.
#[derive(Debug)]
enum Answer {
    /// Its put of a car into the garage's bay.
    Wrote(Result<(), NetError>),
    /// The cars it read in the garage's bay.
    Read(Vec<String>),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many of `Park`'s calls have returned, each counted once its result
/// is with the net, as the wake of the tree or of the runner tells it.
#[derive(Clone, Default)]
struct Returns(Arc<(Mutex<usize>, Condvar)>);

impl Returns {
    /// What the net's or the runner's `wake_on_return` calls.
    fn wake(&self) -> impl Fn() + Send + Sync + 'static {
        let returns = self.clone();
        move || {
            *lock(&returns.0.0) += 1;
            returns.0.1.notify_all();
        }
    }

    /// Waits until `count` calls in all have returned.
    fn until(&self, count: usize) {
        let returned = lock(&self.0.0);
        let (returned, waited) = self
            .0
            .1
            .wait_timeout_while(returned, PATIENCE, |returned| *returned < count)
            .unwrap_or_else(PoisonError::into_inner);
        assert!(
            !waited.timed_out(),
            "{} of {count} of Park's calls returned",
            *returned
        );
    }
}

/// What `Park`'s function and the test share: the case, real time, the gate
/// the function waits at as it begins, the one a function that keeps running
/// waits at once its end has come, how many times it was called and how
/// many of those calls have returned, and what each act it asked came to.
#[derive(Clone)]
struct Hooks {
    case: Case,
    hand: ManualTime,
    gate: Gate,
    release: Gate,
    calls: Arc<AtomicUsize>,
    returns: Returns,
    answers: Arc<Mutex<Vec<Answer>>>,
}

impl Hooks {
    fn new(case: Case) -> Hooks {
        Hooks {
            case,
            hand: ManualTime::new(start()),
            gate: Gate::new(),
            release: Gate::new(),
            calls: Arc::default(),
            returns: Returns::default(),
            answers: Arc::default(),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// What `Park`'s function does with `garage`, which `write` puts a car
    /// into: as the case says on its first call, and nothing on a later
    /// try, which lands.
    fn park(&self, garage: &Net, write: &dyn Fn() -> Result<(), NetError>) -> Result<(), Broke> {
        let case = self.case;
        if self.calls.fetch_add(1, Ordering::SeqCst) > 0 {
            return Ok(());
        }
        if case.runs != Runs::Inline {
            self.gate.pass();
        }
        if case.end.limit() {
            self.hand.move_on(PAST);
        }
        if case.does == Does::KeepsRunning {
            self.release.pass();
            if case.runs != Runs::Async {
                self.write(write);
            }
            self.read(garage);
            return Err(Broke);
        }
        match case.does {
            Does::Writes => self.write(write),
            Does::Reads => self.read(garage),
            _ => {}
        }
        if case.does == Does::Fails || matches!(case.end, End::Fails | End::TriesAgain) {
            return Err(Broke);
        }
        Ok(())
    }

    fn write(&self, write: &dyn Fn() -> Result<(), NetError>) {
        let wrote = write();
        lock(&self.answers).push(Answer::Wrote(wrote));
    }

    fn read(&self, garage: &Net) {
        let cars = bay(garage);
        lock(&self.answers).push(Answer::Read(cars));
    }
}

/// The cars in `garage`'s bay.
fn bay(garage: &Net) -> Vec<String> {
    let bay = garage.place_named("Bay").expect("a garage has a bay");
    garage
        .tokens(bay)
        .map(|(_, car)| car.downcast_ref::<String>().expect("a car").clone())
        .collect()
}

/// The bays of the garages at `place` of `net`.
fn bays(net: &Net, place: PlaceId) -> Vec<Vec<String>> {
    net.tokens(place)
        .map(|(token, _)| bay(net.nested(place, token).expect("a place of nets")[0].1))
        .collect()
}

/// `Park`'s net, as its places stand: the bays of the garages at `Garages`
/// and at `Parked`, and what is at `Done`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Marking {
    garages: Vec<Vec<String>>,
    parked: Vec<Vec<String>>,
    done: Vec<String>,
}

/// `Park`'s net's places.
#[derive(Debug, Clone, Copy)]
struct Places {
    garages: PlaceId,
    parked: PlaceId,
    done: PlaceId,
}

impl Marking {
    fn of(net: &Net, places: Places) -> Marking {
        Marking {
            garages: bays(net, places.garages),
            parked: bays(net, places.parked),
            done: net
                .tokens(places.done)
                .map(|(_, done)| done.downcast_ref::<String>().expect("a text").clone())
                .collect(),
        }
    }
}

/// One of `Park`'s events, as told.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Told {
    Launched,
    TryLaunched,
    Landed,
    Failed {
        kind: FailureKind,
        error: String,
        abandoned: bool,
    },
    TryFailed {
        kind: FailureKind,
        error: String,
    },
    Returned {
        error: Option<String>,
    },
}

impl Told {
    fn of(event: &Event, park: TransitionId) -> Option<Told> {
        match event {
            Event::Launched { transition, .. } if *transition == park => Some(Told::Launched),
            Event::TryLaunched { transition, .. } if *transition == park => Some(Told::TryLaunched),
            Event::Landed { transition, .. } if *transition == park => Some(Told::Landed),
            Event::Failed {
                transition,
                kind,
                error,
                abandoned,
                ..
            } if *transition == park => Some(Told::Failed {
                kind: *kind,
                error: error.clone(),
                abandoned: *abandoned,
            }),
            Event::TryFailed {
                transition,
                kind,
                error,
                ..
            } if *transition == park => Some(Told::TryFailed {
                kind: *kind,
                error: error.clone(),
            }),
            Event::FunctionReturned {
                transition, error, ..
            } if *transition == park => Some(Told::Returned {
                error: error.clone(),
            }),
            _ => None,
        }
    }

    fn ends(&self) -> bool {
        matches!(self, Told::Landed | Told::Failed { .. })
    }
}

/// What the net's observer saw of `Park`'s net: `Park`'s events, each with
/// the threads in use as it was told; the threads in use at every event of
/// the net; and the net as its last event left it.
#[derive(Default)]
struct Seen {
    told: Vec<(Told, u64)>,
    in_use: Vec<u64>,
    marking: Option<Marking>,
}

impl Seen {
    fn ended(&self) -> bool {
        self.told.iter().any(|(told, _)| told.ends())
    }
}

/// The tree the case runs `Park` in, with an observer that keeps what it
/// sees in `seen` and lets a function that keeps running go on as its
/// firing's end is told.
struct Built {
    net: Net,
    park: TransitionId,
    /// `Idle`, which a cancel ends before `Park`.
    idle: TransitionId,
    /// The subnet place `Park`'s net is at, where the case lands it from the
    /// net around.
    inner: Option<PlaceId>,
    places: Places,
}

/// A garage whose port is `Bay`, an old car in it.
fn garage() -> Net {
    let mut b = NetBuilder::new();
    let bay = b.place::<String>("Bay");
    b.port(bay);
    b.seed(bay, ["Old car".to_owned()]);
    b.build().unwrap()
}

/// `Garages -(Park)-> Parked, Done`, a garage at `Garages`. `Park` takes
/// the garage, reaching its `Bay` where it runs on a thread or inline, and
/// passes it on to `Parked`, putting `"parked"` at `Done`. `Cars -(Idle)->
/// Cars`, whose firings wait for their launch, a car at `Cars` where the
/// case cancels: `Idle` reserved before `Park` launches is the first firing
/// the cancel ends, which gives the cancel a turn before it comes to `Park`. Real time is `hooks.hand`; on a clock
/// that moves with it at rate 1 where `Park` has a deadline. Where the case
/// lands `Park` from the net around, `Park`'s net is the subnet `Yard` of a
/// net around it.
fn yard(hooks: &Hooks, seen: &Arc<Mutex<Seen>>) -> Built {
    let case = hooks.case;
    let clock = if case.end == End::Deadline {
        Clock::simulated(start())
            .rate(1.0)
            .source(hooks.hand.clone())
    } else {
        Clock::real().source(hooks.hand.clone())
    };
    let around = case.who == Who::Around;
    let mut b = NetBuilder::new();
    if !around {
        b.clock(clock.clone());
    }
    let garages = b.place_nested::<Net>("Garages");
    let parked = b.place_nested::<Net>("Parked");
    let done = b.place::<String>("Done");
    let cars = b.place::<String>("Cars");
    b.seed(garages, [garage()]);
    if case.end == End::Cancel {
        b.seed(cars, ["car".to_owned()]);
    }
    let outputs = (
        parked.named("back").passing_on("garage"),
        done.named("done"),
    );
    let function = hooks.clone();
    let mut park = if case.runs == Runs::Async {
        b.transition_async(
            "Park",
            (TakeArc::new(garages).named("garage"),),
            outputs,
            move |garage: Loan<Net>| {
                let hooks = function.clone();
                async move {
                    hooks.park(&garage, &|| {
                        unreachable!("an async function reaches into no net it takes")
                    })?;
                    Ok::<_, Broke>((garage.pass_on(), "parked".to_owned()))
                }
            },
        )
    } else {
        b.transition(
            "Park",
            (TakeArc::new(garages).reaching(["Bay"]).named("garage"),),
            outputs,
            move |garage: Lent<Net>| -> Result<(PassOn<Net>, String), Broke> {
                {
                    let write = || {
                        let bay = garage
                            .place_ref::<String>("Bay")
                            .expect("a garage has a bay");
                        garage.net().put(bay, "car".to_owned()).map(drop)
                    };
                    function.park(&garage, &write)?;
                }
                Ok((garage.pass_on(), "parked".to_owned()))
            },
        )
    };
    if case.runs == Runs::Inline {
        park.inline();
    }
    match case.end {
        End::Deadline => {
            park.real_time_limit(Duration::from_secs(600))
                .net_time_deadline(Timing::after(DEADLINE));
        }
        End::TriesAgain => {
            park.real_time_limit(LIMIT)
                .tries(2)
                .wait_between_tries(Timing::after(Duration::ZERO));
        }
        _ => {
            park.real_time_limit(LIMIT);
        }
    }
    let park = park.id();
    let idle = b
        .transition(
            "Idle",
            (TakeArc::new(cars).named("car"),),
            (cars.named("car").passing_on("car"),),
            |car: Lent<String>| (car.pass_on(),),
        )
        .waits_for_launch()
        .id();
    let net = b.build().unwrap();
    let park_net = net.id();
    let (mut net, inner) = if around {
        let mut site = NetBuilder::new();
        site.clock(clock);
        let lot = site.subnet_place("Yard", net);
        site.exposed();
        (site.build().unwrap(), Some(lot.id()))
    } else {
        (net, None)
    };
    let places = Places {
        garages: garages.id(),
        parked: parked.id(),
        done: done.id(),
    };
    let (seen, observed) = (Arc::clone(seen), hooks.clone());
    net.observe(move |event, _, net| {
        if net.id() != park_net {
            return;
        }
        if let Event::Failed { transition, .. } = event
            && *transition == idle
            && observed.case.does != Does::KeepsRunning
        {
            // The cancel's turn: `Park`'s function does what it does, and
            // returns, before the cancel comes to it.
            observed.gate.open();
            observed.returns.until(1);
        }
        let in_use = net.threads_in_use().values().sum();
        let mut seen = lock(&seen);
        seen.in_use.push(in_use);
        seen.marking = Some(Marking::of(net, places));
        if let Some(told) = Told::of(event, park) {
            if matches!(told, Told::Failed { .. }) {
                observed.release.open();
            }
            seen.told.push((told, in_use));
        }
    });
    Built {
        net,
        park,
        idle,
        inner,
        places,
    }
}

/// The returns of `Park`'s calls the test has waited for.
struct Heard {
    returns: Returns,
    count: usize,
}

impl Heard {
    fn of(hooks: &Hooks) -> Heard {
        Heard {
            returns: hooks.returns.clone(),
            count: 0,
        }
    }

    /// Waits for the next return.
    fn next(&mut self) {
        self.count += 1;
        self.returns.until(self.count);
    }

    /// Waits until every one of `calls` calls has returned.
    fn all(&mut self, calls: usize) {
        self.count = self.count.max(calls);
        self.returns.until(self.count);
    }
}

// ----- the library's calls ---------------------------------------------------------------------

/// `Park`'s tree, driven by the library's calls.
struct Yard {
    hooks: Hooks,
    seen: Arc<Mutex<Seen>>,
    net: Net,
    park: TransitionId,
    idle: TransitionId,
    inner: Option<PlaceId>,
    places: Places,
    heard: Heard,
    /// The executor of an async `Park`, kept as long as the net is.
    _pool: Option<Pool>,
}

/// One thread, stated for the tree, and no wait.
const ONE_THREAD: Launch = Launch {
    threads: Some(NonZeroUsize::MIN),
    wait: false,
};

impl Yard {
    fn new(case: Case) -> Yard {
        let hooks = Hooks::new(case);
        let seen = Arc::default();
        let built = yard(&hooks, &seen);
        let mut net = built.net;
        net.wake_on_return(hooks.returns.wake());
        let pool = (case.runs == Runs::Async).then(|| Pool::new(1));
        if let Some(pool) = &pool {
            net.set_spawner(pool.spawner()).unwrap();
        }
        Yard {
            heard: Heard::of(&hooks),
            hooks,
            seen,
            net,
            park: built.park,
            idle: built.idle,
            inner: built.inner,
            places: built.places,
            _pool: pool,
        }
    }

    fn case(&self) -> Case {
        self.hooks.case
    }

    /// `f` called on `Park`'s net, with `Park`.
    fn on_park<R>(&mut self, f: impl FnOnce(&mut Net, TransitionId) -> R) -> R {
        let park = self.park;
        match self.inner {
            Some(lot) => self
                .net
                .subnet_scope(lot, |net| f(net, park))
                .expect("the yard is lent"),
            None => f(&mut self.net, park),
        }
    }

    fn ended(&self) -> bool {
        lock(&self.seen).ended()
    }

    /// `Park`'s net as it stands.
    fn marking(&self) -> Marking {
        let net = match self.inner {
            Some(lot) => self.net.subnet(lot).expect("the yard"),
            None => &self.net,
        };
        Marking::of(net, self.places)
    }

    /// Launches `Park`, ends it and lands it as the case says, and tells the
    /// return of a function left running: `Park`'s firing, and what a run
    /// ended with.
    fn drive(&mut self) -> (Firing, Option<Result<RunSummary, DriverError>>) {
        let case = self.case();
        if case.end == End::Cancel {
            let idle = self.idle;
            let reserved = self.on_park(|net, _| net.fire(idle));
            assert!(reserved.expect("Idle is reserved").is_some());
        }
        let firing = self
            .on_park(|net, park| net.fire_with(park, ONE_THREAD))
            .expect("Park launches")
            .expect("named");
        if case.runs == Runs::Inline {
            // The fire has run it, and landed or failed it.
            self.net.catch_up();
            return (firing, None);
        }
        self.hooks.gate.arrivals(1);
        if case.end != End::TriesAgain {
            // So that no run fires it again with what an end puts back.
            self.on_park(|net, park| net.switch_off(park))
                .expect("Park is its net's");
        }
        let run = match case.end {
            End::Lands | End::Fails | End::TriesAgain | End::RealTimeLimit | End::Deadline => {
                self.hooks.gate.open();
                self.land(&firing)
            }
            End::Cancel => self.cancel(),
            End::RunStopped => self.stop(),
            End::RunCancelled => unreachable!("left out"),
        };
        if case.abandoned() {
            self.heard.all(self.hooks.calls());
        }
        // Tells a return, and lands nothing more.
        self.net.catch_up();
        (firing, run)
    }

    /// Lands `Park` once its gate is open: by the call's wait, catch-ups
    /// until it has ended, a try between them, or a run. A call that would
    /// notice a limit waits for the function's return, or for one that
    /// keeps running to come to its second gate.
    fn land(&mut self, firing: &Firing) -> Option<Result<RunSummary, DriverError>> {
        let case = self.case();
        let keeps = case.does == Does::KeepsRunning;
        if case.end.limit() {
            if keeps {
                self.hooks.release.arrivals(1);
            } else {
                self.heard.next();
            }
        }
        match case.who {
            Who::TheCall => {
                self.on_park(|net, _| net.wait(std::slice::from_ref(firing)))
                    .expect("the call waits");
                None
            }
            Who::CatchUp | Who::Around => {
                // A limit's return was waited for above.
                let mut waits = !case.end.limit();
                loop {
                    if waits && !keeps {
                        self.heard.next();
                    }
                    if case.who == Who::Around {
                        self.net.catch_up();
                    } else {
                        self.on_park(|net, _| net.catch_up());
                    }
                    if self.ended() {
                        return None;
                    }
                    assert!(!keeps, "a catch-up notices a limit passed");
                    waits = true;
                }
            }
            Who::Sequential | Who::Concurrent => Some(drivers::run(
                &mut self.net,
                case.who.mode(),
                Limits::default(),
            )),
            Who::RunnersWake => unreachable!("the runner's own"),
        }
    }

    /// Cancels what is in flight while `Park`'s function waits at its gate,
    /// by the call itself, on the net around it, or in a run's
    /// `each_round`. In the cancel's turn, as `Idle` fails, the observer
    /// opens the gate for a function that does not keep running; for one
    /// that does, it opens once the cancel has returned.
    fn cancel(&mut self) -> Option<Result<RunSummary, DriverError>> {
        let who = self.case().who;
        match who {
            Who::TheCall => {
                self.on_park(|net, _| net.cancel_in_flight());
                self.hooks.gate.open();
                None
            }
            Who::Around => {
                self.net.cancel_in_flight();
                self.hooks.gate.open();
                None
            }
            Who::Sequential | Who::Concurrent => {
                let signal = RunSignal::new();
                let mut first = true;
                let Yard {
                    net, hooks, heard, ..
                } = self;
                Some(drivers::run_indefinitely(
                    net,
                    who.mode(),
                    None,
                    &signal,
                    |net| {
                        if std::mem::take(&mut first) {
                            net.cancel_in_flight();
                            hooks.gate.open();
                            heard.next();
                            signal.stop();
                        }
                    },
                ))
            }
            Who::CatchUp | Who::RunnersWake => unreachable!("left out"),
        }
    }

    /// Stops a run while `Park`'s function waits at its gate, then opens
    /// the gate: the run lands it, or a catch-up in the run's `each_round`
    /// does, of its net or of the net around it.
    fn stop(&mut self) -> Option<Result<RunSummary, DriverError>> {
        let who = self.case().who;
        let signal = RunSignal::new();
        let mut first = true;
        let catches_up = matches!(who, Who::CatchUp | Who::Around);
        let Yard {
            net, hooks, heard, ..
        } = self;
        Some(drivers::run_indefinitely(
            net,
            who.mode(),
            None,
            &signal,
            |net| {
                if std::mem::take(&mut first) {
                    signal.stop();
                    hooks.gate.open();
                    if catches_up {
                        heard.next();
                        net.catch_up();
                    }
                }
            },
        ))
    }
}

// ----- the runner's wake -----------------------------------------------------------------------

/// An owner loaded with `Park`'s tree, fed by hand.
struct Runner {
    owner: Owner,
    heard: Heard,
    next: u64,
    /// The executor of an async `Park`.
    _pool: Option<Pool>,
}

impl Runner {
    /// Handles request `method` with `params`, answered with a result.
    fn send(&mut self, method: &str, params: Value) {
        self.next += 1;
        let id = self.next.to_string();
        let told: Vec<Value> = self
            .owner
            .handle(Input::Request(Request {
                id: id.clone(),
                method: method.into(),
                params,
            }))
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect();
        let answer = told
            .iter()
            .find(|line| line["id"] == id.as_str())
            .unwrap_or_else(|| panic!("{method} is answered: {told:#?}"));
        assert!(answer.get("result").is_some(), "{method}: {answer:#}");
    }

    /// Feeds `input`, and a tick each time a running net asks for one.
    fn feed(&mut self, input: Input) {
        self.owner.handle(input);
        while self.owner.wants_tick() {
            self.owner.handle(Input::Tick);
        }
    }
}

/// Loads `Park`'s tree in a runner with one thread, fires `Park` by a
/// request, or has the runner's own run fire it and stops the run as it
/// runs, and lets the runner's wake land it or notice its end.
fn by_the_runner(hooks: &Hooks, seen: &Arc<Mutex<Seen>>) {
    let case = hooks.case;
    let (built, kept) = (hooks.clone(), Arc::clone(seen));
    let mut owner = Owner::new(
        vec![NetEntry::new("yard", move |_| Ok(yard(&built, &kept).net))],
        Default::default(),
        Duration::from_secs(30),
    );
    owner.wake_on_return(hooks.returns.wake());
    let pool = (case.runs == Runs::Async).then(|| Pool::new(1));
    if let Some(pool) = &pool {
        owner.set_spawner(pool.spawner());
    }
    let mut runner = Runner {
        owner,
        heard: Heard::of(hooks),
        next: 0,
        _pool: pool,
    };
    let mut load = json!({"net": "yard", "threads": 1});
    if case.end == End::Deadline {
        load["clock"] =
            json!({"kind": "simulated", "start": "2027-01-15T08:00:00.000Z", "rate": 1});
    }
    runner.send("load", load);
    if case.end == End::RunStopped {
        runner.send("start", json!({}));
        hooks.gate.arrivals(1);
        runner.send("stop", json!({}));
    } else {
        runner.send("fire", json!({"transition": "Park"}));
        hooks.gate.arrivals(1);
    }
    hooks.gate.open();
    if case.end.limit() {
        if case.does == Does::KeepsRunning {
            hooks.release.arrivals(1);
            runner.feed(Input::Tick);
        } else {
            runner.heard.next();
            runner.feed(Input::Returned);
        }
    } else {
        while !lock(seen).ended() {
            runner.heard.next();
            runner.feed(Input::Returned);
        }
    }
    if case.abandoned() {
        runner.heard.all(hooks.calls());
        runner.feed(Input::Returned);
    }
}

// ----- the checks ------------------------------------------------------------------------------

/// What `Park`'s firing fails with, where it fails.
fn failure_words(case: Case) -> String {
    let then = format!("; then its transition function failed: {BROKE}");
    let lead = match case.end {
        End::Cancel if !case.abandoned() && case.does == Does::Fails => {
            return format!("{CANCELLED}{then}");
        }
        End::Cancel => return CANCELLED.to_owned(),
        End::RealTimeLimit => {
            "firing 1 of transition \"Park\" ran out of its real_time_limit of 5 s".to_owned()
        }
        End::Deadline => "firing 1 of transition \"Park\" had not landed by its net-time \
                          deadline, 2027-01-15T08:01:00.000Z"
            .to_owned(),
        _ => return BROKE.to_owned(),
    };
    if case.abandoned() {
        format!("{lead}: {ABANDONED}")
    } else if case.does == Does::Fails {
        format!("{lead}: it failed late{then}")
    } else {
        format!("{lead}: it ended late, and its result is refused")
    }
}

/// The decided rules, as `seen` and `hooks` show them.
fn expect_the_rules(case: Case, seen: &Seen, hooks: &Hooks) {
    let told: Vec<&Told> = seen.told.iter().map(|(told, _)| told).collect();
    let ends: Vec<usize> = (0..told.len()).filter(|&at| told[at].ends()).collect();
    assert_eq!(ends.len(), 1, "it ends once: {told:?}");
    let end = ends[0];
    let tries: Vec<&&Told> = told
        .iter()
        .filter(|told| matches!(told, Told::TryFailed { .. }))
        .collect();
    if case.end == End::TriesAgain {
        assert_eq!(
            tries,
            [&&Told::TryFailed {
                kind: FailureKind::TransitionFunction,
                error: BROKE.to_owned()
            }]
        );
    } else {
        assert!(tries.is_empty(), "{told:?}");
    }
    let marking = seen.marking.as_ref().expect("Park's net told its events");
    let old = vec!["Old car".to_owned()];
    if case.lands() {
        assert_eq!(told[end], &Told::Landed);
        let mut cars = old;
        if case.does == Does::Writes && case.end != End::TriesAgain {
            cars.push("car".to_owned());
        }
        assert_eq!(
            marking,
            &Marking {
                garages: vec![],
                parked: vec![cars],
                done: vec!["parked".to_owned()]
            }
        );
    } else {
        assert_eq!(
            told[end],
            &Told::Failed {
                kind: case.end.kind().unwrap_or(FailureKind::TransitionFunction),
                error: failure_words(case),
                abandoned: case.abandoned(),
            },
            "what ended it first sets the kind and leads"
        );
        assert_eq!(
            marking,
            &Marking {
                garages: vec![old],
                parked: vec![],
                done: vec![]
            },
            "no output placed, its tokens back, and nothing it wrote"
        );
    }
    let returns: Vec<usize> = (0..told.len())
        .filter(|&at| matches!(told[at], Told::Returned { .. }))
        .collect();
    if case.abandoned() {
        assert_eq!(returns.len(), 1, "its return is told: {told:?}");
        assert!(returns[0] > end, "its return is told after its end");
        assert_eq!(
            told[returns[0]],
            &Told::Returned {
                error: Some(BROKE.to_owned())
            },
            "what it failed with once abandoned, and no write refused for its end"
        );
    } else {
        assert!(returns.is_empty(), "{told:?}");
    }
    expect_answers(case, &lock(&hooks.answers));
    expect_threads(case, seen);
}

/// What each act the function asked came to: a write asked once the end
/// has come is refused at once, for that end; any other is taken.
fn expect_answers(case: Case, answers: &[Answer]) {
    let (writes, reads) = match case.does {
        Does::Writes => (1, 0),
        Does::Reads => (0, 1),
        Does::KeepsRunning => (usize::from(case.runs != Runs::Async), 1),
        _ => (0, 0),
    };
    let counted = |wrote: bool| {
        answers
            .iter()
            .filter(|answer| matches!(answer, Answer::Wrote(_)) == wrote)
            .count()
    };
    assert_eq!(
        (counted(true), counted(false)),
        (writes, reads),
        "{answers:?}"
    );
    for answer in answers {
        match (answer, case.end.kind()) {
            (Answer::Wrote(Ok(())), None) => {}
            (
                Answer::Wrote(Err(
                    refused @ NetError::FiringAbandoned {
                        kind,
                        act,
                        place_name,
                        ..
                    },
                )),
                Some(end),
            ) => {
                assert_eq!(
                    (*kind, *act, &**place_name),
                    (end, "put a token into", "Bay")
                );
                let why = match end {
                    FailureKind::TimedOut => "ran out of time and was abandoned",
                    FailureKind::DeadlinePassed => "passed its deadline and was abandoned",
                    _ => "was cancelled and abandoned",
                };
                let words = refused.to_string();
                assert!(
                    words.contains(&format!(
                        "firing {} of transition \"Park\" {why}",
                        case.firing()
                    )),
                    "{words}"
                );
            }
            // The rule for a read of a lent net once its firing has ended
            // is with the owner: Rust answers it today, with the net as it
            // was at the launch.
            (Answer::Read(cars), _) => assert_eq!(cars, &["Old car".to_owned()]),
            (other, end) => panic!("{other:?} where the end is {end:?}"),
        }
    }
}

/// The threads in use as each event was told: `Park` on a thread holds one
/// from the launch of each try until its landing, its failure or its try's
/// failure is told, and an abandoned function's until its return is told;
/// never above the thread limit, 1, and none at the end. An async or an
/// inline function holds none.
fn expect_threads(case: Case, seen: &Seen) {
    let mut held = 0;
    for (told, in_use) in &seen.told {
        if case.runs == Runs::Thread {
            held = match told {
                Told::Launched | Told::TryLaunched => 1,
                Told::Landed | Told::TryFailed { .. } | Told::Returned { .. } => 0,
                Told::Failed { abandoned, .. } => u64::from(*abandoned),
            };
        }
        assert_eq!(*in_use, held, "at {told:?}: {:?}", seen.told);
    }
    assert!(
        seen.in_use.iter().all(|in_use| *in_use <= 1),
        "{:?}",
        seen.in_use
    );
    assert_eq!(seen.in_use.last(), Some(&0), "every share given back");
}

/// Runs `case`, by the library's calls or by the runner, and checks it.
fn one(case: Case) {
    if case.who == Who::RunnersWake {
        let hooks = Hooks::new(case);
        let seen = Arc::default();
        by_the_runner(&hooks, &seen);
        expect_the_rules(case, &lock(&seen), &hooks);
        return;
    }
    let mut yard = Yard::new(case);
    let (firing, run) = yard.drive();
    expect_the_rules(case, &lock(&yard.seen), &yard.hooks);
    assert_eq!(
        Some(yard.marking()),
        lock(&yard.seen).marking,
        "the net stands as its last event left it"
    );
    assert!(
        yard.net.threads_in_use().is_empty(),
        "{:?}",
        yard.net.threads_in_use()
    );
    match firing.outcome() {
        Some(Outcome::Landed { .. }) => assert!(case.lands()),
        Some(Outcome::Failed(failed)) => {
            assert!(!case.lands());
            assert_eq!(
                (failed.kind, failed.error_text()),
                (
                    case.end.kind().unwrap_or(FailureKind::TransitionFunction),
                    failure_words(case)
                )
            );
        }
        other => panic!("ended, not {other:?}"),
    }
    let ended = Counts {
        reserved: 0,
        launched: 0,
        landed: u64::from(case.lands()),
        failed: u64::from(!case.lands()),
    };
    // `Idle`, reserved before a run that cancels it.
    let idle = u64::from(case.end == End::Cancel);
    let park = yard.park;
    let counted = yard.on_park(|net, _| net.transition_counts(park));
    assert_eq!(
        counted,
        Counts {
            reserved: 1,
            launched: 1,
            ..ended
        },
        "one firing, however many tries"
    );
    let summary = match run {
        None => {
            assert!(!case.who.runs() || case.runs == Runs::Inline);
            return;
        }
        Some(Ok(summary)) => {
            assert!(!case.ends_the_run(), "the run ended well");
            summary
        }
        Some(Err(DriverError::FiringFailed { error, summary })) => {
            assert!(case.ends_the_run(), "the run ended with {error}");
            assert_eq!(
                (error.kind, error.error_text()),
                (
                    case.end.kind().unwrap_or(FailureKind::TransitionFunction),
                    failure_words(case)
                )
            );
            *summary
        }
        Some(Err(other)) => panic!("the run ended with {other}"),
    };
    assert_eq!(
        summary.counts,
        Counts {
            failed: ended.failed + idle,
            ..ended
        },
        "a run counts the end of a firing it took over once, and no launch"
    );
}

/// Why no decided rule settles what `case` should do, where it is one
/// the main tests leave to [`the_cases_no_rule_decides_yet`]; `None` for
/// every other.
fn undecided(case: Case) -> Option<&'static str> {
    (case.end == End::Cancel && case.does == Does::Writes).then_some(
        "a write asked in a cancel's turn, once the cancel of the whole net has begun and before \
         it comes to the firing, is taken and dropped with the firing; the Python library refuses \
         it at once; whether a cancel is asked of every firing before it ends any is not decided",
    )
}

/// Runs each of `cases`, and fails with every case that broke a rule.
fn each_of(cases: impl Iterator<Item = Case>) -> usize {
    let mut broken = Vec::new();
    let mut ran = 0;
    for case in cases {
        ran += 1;
        if let Err(panic) = catch_unwind(AssertUnwindSafe(|| one(case))) {
            let why = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|why| (*why).to_owned()))
                .unwrap_or_default();
            broken.push(format!("{case:?}: {why}"));
        }
    }
    assert!(
        broken.is_empty(),
        "{} cases broke a rule:\n{}",
        broken.len(),
        broken.join("\n")
    );
    ran
}

/// Runs every case of `who` that can occur and that a rule decides,
/// `cases` of them.
fn every_case_of(who: Who, cases: usize) {
    let ran = each_of(combinations().filter(|case| {
        case.who == who && cannot_occur(*case).is_none() && undecided(*case).is_none()
    }));
    assert_eq!(ran, cases);
}

// ----- the tests -------------------------------------------------------------------------------

/// One test for each lander, so that they run side by side, with how many
/// cases each runs.
macro_rules! landed_by {
    ($($name:ident: $who:expr, $cases:literal;)*) => {$(
        #[test]
        fn $name() {
            every_case_of($who, $cases);
        }
    )*};
}

landed_by! {
    a_firing_the_call_lands_or_ends_ends_once_as_what_ended_it_first: Who::TheCall, 58;
    a_firing_a_catch_up_of_its_net_lands_ends_once_as_what_ended_it_first: Who::CatchUp, 40;
    a_firing_a_call_on_the_net_around_it_lands_ends_once_as_what_ended_it_first: Who::Around, 48;
    a_firing_a_sequential_run_lands_ends_once_as_what_ended_it_first: Who::Sequential, 48;
    a_firing_a_concurrent_run_lands_ends_once_as_what_ended_it_first: Who::Concurrent, 48;
    a_firing_the_runner_s_wake_lands_ends_once_as_what_ended_it_first: Who::RunnersWake, 40;
}

/// The cases no decided rule settles, each held to what the Python library
/// does: a write `Park`'s function asks in a cancel's turn is refused at once
/// there, and taken in Rust.
#[test]
#[ignore = "whether a write asked once a net's cancel has begun is refused at once is not decided"]
fn the_cases_no_rule_decides_yet() {
    let ran = each_of(
        combinations().filter(|case| cannot_occur(*case).is_none() && undecided(*case).is_some()),
    );
    assert_eq!(ran, 4);
}

/// How many combinations run, and how many each rule leaves out: a change
/// to either is made on purpose.
#[test]
fn the_combinations_that_cannot_occur_are_left_out_each_by_a_stated_rule() {
    let left_out = |rule: LeftOut| {
        combinations()
            .filter(|case| cannot_occur(*case) == Some(rule))
            .count()
    };
    let counts: Vec<(LeftOut, usize)> = LeftOut::ALL
        .into_iter()
        .map(|rule| (rule, left_out(rule)))
        .collect();
    assert_eq!(
        counts,
        [
            (LeftOut::NoRunIsCancelled, 90),
            (LeftOut::InlineIsNotStopped, 60),
            (LeftOut::InlineEndsInItsCall, 125),
            (LeftOut::AsyncReachesNothing, 42),
            (LeftOut::OnlyAnEndFromOutside, 53),
            (LeftOut::FailingDoesNotLand, 13),
            (LeftOut::ReturningFailsNothing, 26),
            (LeftOut::TheRunnerCancelsOnReset, 9),
            (LeftOut::TheCallIsTheRun, 7),
            (LeftOut::ACancelEndsWhatItCancels, 9),
        ]
    );
    let run = combinations()
        .filter(|case| cannot_occur(*case).is_none())
        .count();
    assert_eq!(run, 286);
    assert_eq!(
        run + counts.iter().map(|(_, count)| count).sum::<usize>(),
        8 * 3 * 5 * 6
    );
}
