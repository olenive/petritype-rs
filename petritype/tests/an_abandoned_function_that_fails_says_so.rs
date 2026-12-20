//! A function the engine abandoned that goes wrong once abandoned says so:
//! its `FunctionReturned` carries `error`, rendered as a `Failed`'s error
//! is. That is its own `Err` or panic, or its placement function's panic,
//! after any refused write it went on from, which is left out; or a panic
//! as what it came to is let go of: its late result on a thread of its own
//! or an async function's task, or what an async function held as the
//! engine's stop drops it. A return that went well, and an async function
//! the engine stops cleanly while it waits, carry none. Nothing else
//! changes: the firing failed already, nothing the function does lands, and
//! the net launches again once it has returned. A run's worker is in
//! `drivers.rs`.
//!
//! Each function waits at a gate until its firing has ended, on a clock
//! moved by hand, and its return is heard through `wake_on_return`.

use std::error::Error;
use std::fmt;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    Clock, Event, FailureKind, Firing, FiringFailed, Launch, Lent, Loan, ManualTime, Net,
    NetBuilder, NetError, Outcome, PassOn, PlaceRef, Placement, PlacementFunction, TakeArc,
    TransitionId,
};

mod support;
use support::executors::Pool;
use support::gate::{Gate, PATIENCE, Returns, patiently};

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The real-time limit of every firing here, on a clock moved by hand.
const LIMIT: Duration = Duration::from_secs(5);

/// What a panicking function says.
const CRACKED: &str = "Teapot cracked as it cooled";

/// How a function ends once its gate opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// It returns a shard.
    Returns,
    /// It returns `Err`.
    Errs,
    /// It panics.
    Panics,
    /// It returns a shard whose `Drop` panics.
    Breaks,
    /// It writes into the kiln it took, which is refused, goes on, and
    /// returns a shard.
    WritesThenReturns,
    /// It writes, is refused, goes on, and panics.
    WritesThenPanics,
    /// It writes, is refused, and passes the refusal on with `?`.
    PassesOn,
    /// Async only: it waits for what never comes, and the engine's stop
    /// drops it cleanly.
    Waits,
    /// Async only: it waits for what never comes, holding a guard whose
    /// `Drop` panics as the engine's stop drops it.
    WaitsAndJams,
}

impl Ends {
    fn writes(self) -> bool {
        matches!(
            self,
            Ends::WritesThenReturns | Ends::WritesThenPanics | Ends::PassesOn
        )
    }
}

/// How the test ends the firing while its function runs.
#[derive(Debug, Clone, Copy)]
enum Ending {
    /// Its real-time limit passes, found by a catch-up.
    TimedOut,
    /// `cancel_in_flight`.
    Cancelled,
}

impl Ending {
    fn kind(self) -> FailureKind {
        match self {
            Ending::TimedOut => FailureKind::TimedOut,
            Ending::Cancelled => FailureKind::Cancelled,
        }
    }
}

/// Why a function failed.
#[derive(Debug)]
enum Broke {
    /// Its pot cracked.
    Cracked,
    /// A write its kiln refused, passed on.
    Refused(NetError),
}

impl fmt::Display for Broke {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Broke::Cracked => f.write_str(CRACKED),
            Broke::Refused(refused) => refused.fmt(f),
        }
    }
}

impl Error for Broke {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Broke::Cracked => None,
            Broke::Refused(refused) => Some(refused),
        }
    }
}

impl From<NetError> for Broke {
    fn from(refused: NetError) -> Broke {
        Broke::Refused(refused)
    }
}

/// What a firing leaves on the shelf: a shard, whose `Drop` panics where it
/// `breaks`, but while a panic unwinds.
#[derive(Debug, Clone)]
struct Shard {
    breaks: bool,
}

impl Drop for Shard {
    fn drop(&mut self) {
        if self.breaks && !thread::panicking() {
            panic!("a shard broke as it was let go of");
        }
    }
}

/// What a waiting async function holds, whose `Drop` panics.
struct Jam;

impl Drop for Jam {
    fn drop(&mut self) {
        if !thread::panicking() {
            panic!("the kiln door jammed as it was let go of");
        }
    }
}

/// The kiln a function writes into, through its port `Hatch`.
fn kiln() -> Net {
    let mut b = NetBuilder::new();
    let hatch = b.place::<String>("Hatch");
    b.port(hatch);
    b.build().unwrap()
}

/// A workshop whose `Fire` takes the kiln from `Kilns`, reaching its
/// `Hatch`, and puts a shard on `Shelf`, or, for an async `Fire`, takes the
/// teapot from `Rack`. Its function waits at `gate`, then ends as `ends`
/// says; what its write was refused with is told on `refusals`. Real time
/// is `hand`'s, moved by the test.
struct Workshop {
    net: Net,
    fire: TransitionId,
    shelf: PlaceRef<Shard>,
    gate: Gate,
    hand: ManualTime,
    refusals: Receiver<String>,
}

/// The function on a thread, ending as `ends` says.
fn on_a_thread(ends: Ends) -> Workshop {
    let (gate, hand) = (Gate::new(), ManualTime::new(start()));
    let (tell, refusals) = mpsc::channel();
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let kilns = b.place_nested::<Net>("Kilns");
    let shelf = b.place::<Shard>("Shelf");
    b.seed(kilns, [kiln()]);
    let held = gate.clone();
    let fire = b
        .transition(
            "Fire",
            (TakeArc::new(kilns).reaching(["Hatch"]).named("kiln"),),
            (kilns.named("back").passing_on("kiln"), shelf.named("shard")),
            move |kiln: Lent<Net>| -> Result<(PassOn<Net>, Shard), Broke> {
                let hatch = kiln.place_ref::<String>("Hatch").expect("the kiln's hatch");
                held.pass();
                if ends.writes() {
                    let written = kiln.net().put(hatch, "Ash".to_owned());
                    if let Err(refused) = &written {
                        tell.send(refused.to_string()).expect("the test listens");
                    }
                    if ends == Ends::PassesOn {
                        written?;
                    }
                }
                match ends {
                    Ends::Errs => Err(Broke::Cracked),
                    Ends::Panics | Ends::WritesThenPanics => panic!("{CRACKED}"),
                    _ => Ok((
                        kiln.pass_on(),
                        Shard {
                            breaks: ends == Ends::Breaks,
                        },
                    )),
                }
            },
        )
        .real_time_limit(LIMIT)
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Workshop {
        net,
        fire,
        shelf,
        gate,
        hand,
        refusals,
    }
}

/// The function on a thread, whose placement function panics.
fn placing() -> Workshop {
    let (gate, hand) = (Gate::new(), ManualTime::new(start()));
    let (_, refusals) = mpsc::channel();
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let rack = b.place::<String>("Rack");
    let shelf = b.place::<Shard>("Shelf");
    b.seed(rack, ["Teapot".to_owned()]);
    let held = gate.clone();
    let fire = b
        .transition(
            "Fire",
            (TakeArc::new(rack).named("pot"),),
            (shelf.named("shard"),),
            (move |_: Lent<String>| {
                held.pass();
                Shard { breaks: false }
            })
            .placement_function("onto_the_shelf", |_: Shard| -> Placement {
                panic!("no room on the shelf")
            }),
        )
        .real_time_limit(LIMIT)
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Workshop {
        net,
        fire,
        shelf,
        gate,
        hand,
        refusals,
    }
}

/// The function async, on a pool of one thread, ending as `ends` says.
fn async_on(ends: Ends, pool: &Pool) -> Workshop {
    let (gate, hand) = (Gate::new(), ManualTime::new(start()));
    let (_, refusals) = mpsc::channel();
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let rack = b.place::<String>("Rack");
    let shelf = b.place::<Shard>("Shelf");
    b.seed(rack, ["Teapot".to_owned()]);
    let held = gate.clone();
    let fire = b
        .transition_async(
            "Fire",
            (TakeArc::new(rack).named("pot"),),
            (shelf.named("shard"),),
            move |pot: Loan<String>| {
                let gate = held.clone();
                async move {
                    // Inside its step: the engine's stop finds it there.
                    gate.pass();
                    drop(pot);
                    match ends {
                        Ends::Errs => Err(Broke::Cracked),
                        Ends::Panics => panic!("{CRACKED}"),
                        Ends::Waits => {
                            std::future::pending::<()>().await;
                            unreachable!("nothing comes")
                        }
                        Ends::WaitsAndJams => {
                            let _jam = Jam;
                            std::future::pending::<()>().await;
                            unreachable!("nothing comes")
                        }
                        _ => Ok((Shard {
                            breaks: ends == Ends::Breaks,
                        },)),
                    }
                }
            },
        )
        .real_time_limit(LIMIT)
        .id();
    let mut net = b.build().unwrap();
    net.set_spawner(pool.spawner()).unwrap();
    net.record_events(true);
    Workshop {
        net,
        fire,
        shelf,
        gate,
        hand,
        refusals,
    }
}

impl Workshop {
    /// Fires `Fire` and, once its function has begun, ends its firing as
    /// `ending` says, its function abandoned: the firing's failure.
    fn abandon(&mut self, ending: Ending) -> FiringFailed {
        let firing = self.net.fire(self.fire).unwrap().expect("named");
        self.gate.arrivals(1);
        let ended = match ending {
            Ending::TimedOut => {
                self.hand.move_on(LIMIT + secs(1));
                self.net.catch_up()
            }
            Ending::Cancelled => self.net.cancel_in_flight(),
        };
        assert_eq!(ended, std::slice::from_ref(&firing));
        self.abandoned(&firing, ending.kind())
    }

    /// The failure of `firing`, of kind `kind`, its function abandoned.
    fn abandoned(&mut self, firing: &Firing, kind: FailureKind) -> FiringFailed {
        let Some(Outcome::Failed(failed)) = firing.outcome() else {
            panic!("failed, not {:?}", firing.outcome());
        };
        assert_eq!(failed.kind, kind);
        assert_eq!(self.net.abandoned().len(), 1, "its function runs on");
        failed.clone()
    }

    /// Opens the gate, hears the function's end, and has a call on the net
    /// tell it: the error its `FunctionReturned` carries, the only one the
    /// call tells.
    fn returned(&mut self, returns: &Returns) -> Option<String> {
        self.gate.open();
        returns.next();
        self.net.catch_up();
        let told: Vec<Option<String>> = self
            .net
            .drain_events()
            .filter_map(|event| match event {
                Event::FunctionReturned { error, .. } => Some(error),
                _ => None,
            })
            .collect();
        assert_eq!(told.len(), 1, "one return told: {told:?}");
        assert!(self.net.abandoned().is_empty());
        told.into_iter().next().unwrap()
    }

    /// Nothing the function did landed, its token is back, and nothing
    /// keeps the net from launching.
    fn as_before(&self) {
        assert_eq!(
            self.net.count(self.shelf.id()),
            0,
            "its result went nowhere"
        );
        assert!(self.net.is_enabled(self.fire), "its token is back");
        assert!(
            self.net.function_still_running().is_none(),
            "the net launches again"
        );
    }
}

#[test]
fn a_function_on_a_thread_that_fails_once_abandoned_is_told_with_its_error() {
    for ending in [Ending::TimedOut, Ending::Cancelled] {
        for (ends, error) in [
            (Ends::Panics, format!("panicked: {CRACKED}")),
            (Ends::Errs, CRACKED.to_owned()),
        ] {
            let mut w = on_a_thread(ends);
            let returns = Returns::of(&mut w.net);
            let failed = w.abandon(ending);
            let told = w.returned(&returns);
            assert_eq!(told.as_deref(), Some(&*error), "{ending:?}, {ends:?}");
            assert_eq!(failed.kind, ending.kind(), "its firing failed as before");
            w.as_before();
        }
    }
}

#[test]
fn a_return_that_went_well_is_told_with_no_error() {
    for ending in [Ending::TimedOut, Ending::Cancelled] {
        let mut w = on_a_thread(Ends::Returns);
        let returns = Returns::of(&mut w.net);
        w.abandon(ending);
        assert_eq!(w.returned(&returns), None, "{ending:?}");
        w.as_before();
    }
}

#[test]
fn a_placement_function_that_panics_once_abandoned_is_told_by_its_own_panic() {
    let mut w = placing();
    let returns = Returns::of(&mut w.net);
    w.abandon(Ending::TimedOut);
    assert_eq!(
        w.returned(&returns).as_deref(),
        Some("panicked: no room on the shelf")
    );
    w.as_before();
}

/// Every write of an abandoned function is refused, saying why it was
/// abandoned. One it goes on from is left out: a return after it went well,
/// and a panic after it is told alone. One it passes on is its error, told
/// in the refusal's words.
#[test]
fn a_refused_write_is_told_only_where_the_function_passes_it_on() {
    for (ending, why) in [
        (Ending::TimedOut, "ran out of time and was abandoned"),
        (Ending::Cancelled, "was cancelled and abandoned"),
    ] {
        for (ends, expected) in [
            (Ends::WritesThenReturns, None),
            (Ends::WritesThenPanics, Some(format!("panicked: {CRACKED}"))),
            (Ends::PassesOn, Some(String::new())),
        ] {
            let mut w = on_a_thread(ends);
            let returns = Returns::of(&mut w.net);
            let failed = w.abandon(ending);
            let told = w.returned(&returns);
            let refused = w
                .refusals
                .recv_timeout(PATIENCE)
                .expect("its write was refused");
            assert!(
                refused.contains(&format!("firing {} {why}", failed.firing)),
                "{ending:?}: {refused}"
            );
            let expected = expected.map(|text| if text.is_empty() { refused } else { text });
            assert_eq!(told, expected, "{ending:?}, {ends:?}");
            w.as_before();
        }
    }
}

/// A late result whose token's `Drop` panics as the function's own thread
/// lets go of it: the panic is told with the return, and the thread goes on
/// to wake the net, as a `fire` and a `fire` that waits hand it back.
#[test]
fn a_late_result_that_panics_as_its_thread_lets_go_of_it_is_told() {
    let error = Some("panicked: a shard broke as it was let go of".to_owned());
    for ending in [Ending::TimedOut, Ending::Cancelled] {
        let mut w = on_a_thread(Ends::Breaks);
        let returns = Returns::of(&mut w.net);
        w.abandon(ending);
        assert_eq!(w.returned(&returns), error, "{ending:?}");
        w.as_before();
    }
    // A `fire` that waits gives the function up at its limit, the hand
    // moved by another thread once the function has begun.
    let mut w = on_a_thread(Ends::Breaks);
    let returns = Returns::of(&mut w.net);
    let (gate, hand) = (w.gate.clone(), w.hand.clone());
    let mover = thread::spawn(move || {
        gate.arrivals(1);
        hand.move_on(LIMIT + secs(1));
    });
    let fire = w.fire;
    let firing = patiently("the fire", &mut w.net, move |net| {
        net.fire_with(fire, Launch::WAIT).unwrap().expect("named")
    });
    mover.join().unwrap();
    w.abandoned(&firing, FailureKind::TimedOut);
    assert_eq!(w.returned(&returns), error);
    w.as_before();
}

/// A firing of a token's net, which an unnamed `fire` runs within the
/// call, waits for its function on its thread until its limit, and gives
/// it up: its late result, sent to a wait that has gone, panics as its
/// thread lets go of it, and the panic is told with its return in the net
/// inside. The function moves real time past its limit itself.
#[test]
fn a_late_result_of_a_firing_inside_a_token_s_net_that_panics_as_it_is_let_go_of_is_told() {
    let (gate, hand) = (Gate::new(), ManualTime::new(start()));
    let mut b = NetBuilder::new();
    let rack = b.place::<String>("Rack");
    let shelf = b.place::<Shard>("Shelf");
    b.seed(rack, ["Teapot".to_owned()]);
    let (held, moves) = (gate.clone(), hand.clone());
    b.transition(
        "Fire",
        (TakeArc::new(rack).named("pot"),),
        (shelf.named("shard"),),
        move |_: Lent<String>| {
            moves.move_on(LIMIT + secs(1));
            held.pass();
            (Shard { breaks: true },)
        },
    )
    .real_time_limit(Duration::from_millis(20));
    let inner = b.build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand));
    let kilns = b.place_nested::<Net>("Kilns");
    b.seed(kilns, [inner]);
    let mut net = b.build().unwrap();
    net.record_events(true);
    let returns = Returns::of(&mut net);

    let firing = net.fire(None).unwrap().expect("the inner Fire");
    assert_eq!(firing.path().len(), 1, "inside");
    let failed = firing
        .outcome()
        .and_then(Outcome::failure)
        .expect("ended within the call");
    assert_eq!(failed.kind, FailureKind::TimedOut);
    let (token, _) = net.tokens(kilns.id()).next().unwrap();
    gate.open();
    returns.next();
    net.nested_scope(kilns.id(), token, |nets| {
        nets[0].1.catch_up();
    })
    .unwrap();
    let told: Vec<Option<String>> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Nested { event, .. } => match *event {
                Event::FunctionReturned { error, .. } => Some(error),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        told,
        [Some(
            "panicked: a shard broke as it was let go of".to_owned()
        )]
    );
    let inside = net.nested(kilns.id(), token).unwrap()[0].1;
    assert!(inside.abandoned().is_empty());
    assert_eq!(inside.count(inside.place_named("Shelf").unwrap()), 0);
}

/// On a run's worker, in either mode: the run ends with the firing out of
/// time, and the function's panic once abandoned is told with its return.
#[test]
fn a_function_on_a_run_s_worker_that_panics_once_abandoned_is_told_with_its_panic() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut w = on_a_thread(Ends::Panics);
        let returns = Returns::of(&mut w.net);
        let (gate, hand) = (w.gate.clone(), w.hand.clone());
        let mover = thread::spawn(move || {
            gate.arrivals(1);
            hand.move_on(LIMIT + secs(1));
        });
        let run = patiently("the run", &mut w.net, move |net| {
            drivers::run(net, mode, Limits::default())
        });
        mover.join().unwrap();
        assert!(
            matches!(&run, Err(DriverError::FiringFailed { error, .. })
                if error.kind == FailureKind::TimedOut),
            "{mode:?}: {run:?}"
        );
        assert_eq!(w.net.abandoned().len(), 1, "{mode:?}");
        assert_eq!(
            w.returned(&returns).as_deref(),
            Some(&*format!("panicked: {CRACKED}")),
            "{mode:?}"
        );
        w.as_before();
    }
}

/// An async function stopped inside a step is abandoned until the step
/// returns. What it comes to then is told with its return: its `Err` or
/// panic, a panic as its late result is let go of, and a panic of what it
/// held as the engine's stop drops it. A return that went well, and a stop
/// that drops it cleanly, are told with none.
#[test]
fn an_async_function_abandoned_inside_a_step_is_told_with_what_went_wrong() {
    let cases = [
        (Ends::Errs, Some(CRACKED.to_owned())),
        (Ends::Panics, Some(format!("panicked: {CRACKED}"))),
        (
            Ends::Breaks,
            Some("panicked: a shard broke as it was let go of".to_owned()),
        ),
        (
            Ends::WaitsAndJams,
            Some("panicked: the kiln door jammed as it was let go of".to_owned()),
        ),
        (Ends::Returns, None),
        (Ends::Waits, None),
    ];
    for ending in [Ending::TimedOut, Ending::Cancelled] {
        for (ends, error) in cases.clone() {
            let pool = Pool::new(1);
            let mut w = async_on(ends, &pool);
            let returns = Returns::of(&mut w.net);
            w.abandon(ending);
            assert_eq!(w.returned(&returns), error, "{ending:?}, {ends:?}");
            w.as_before();
        }
    }
}
