//! A firing's real-time limit has passed once the real time since its
//! launch, or since its try's, reaches it, as its net-time deadline has
//! once the clock reads it (`firing.md` 17, `time.md` 18): at the limit
//! itself, and not an instant before. Everything that judges the limit
//! judges it so: the return of an inline or an async function, a later
//! try's return and a call that finds it still running, what its firing
//! reads of it, `real_time_left` and `abandoned`, a write an inline function
//! asks, and an async function's start.
//!
//! Real time is a `ManualTime`, moved by the test, or by an inline function
//! as it runs; a function on a thread waits at a gate, and an async one at
//! a signal, on an executor the test polls. Nothing sleeps or polls.

use std::error::Error;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime};

use petritype::{
    AskFiring, Clock, FailureKind, Firing, FiringFailed, FiringInfo, Launch, Lent, Loan,
    ManualTime, Net, NetBuilder, NetError, Outcome, PassOn, PlaceRef, TakeArc, TimedOut, Timing,
};

use crate::support;
use support::executors::{ByHand, Signal};
use support::gate::{Gate, PATIENCE, Returns};

/// The real-time limit of every firing here but a later try's.
const LIMIT: Duration = Duration::from_secs(5);

/// The least real time a test stops short of a limit by.
const INSTANT: Duration = Duration::from_micros(1);

/// 2027-01-15T08:00:00Z.
fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// Where real time stands, from the launch, as what is judged happens.
#[derive(Debug, Clone, Copy, PartialEq)]
enum At {
    /// At the limit exactly.
    Limit,
    /// An instant short of it.
    InstantBefore,
}

const BOTH: [At; 2] = [At::InstantBefore, At::Limit];

impl At {
    /// The real time from the launch, for a limit of `limit`.
    fn of(self, limit: Duration) -> Duration {
        match self {
            At::Limit => limit,
            At::InstantBefore => limit - INSTANT,
        }
    }
}

/// A launch on a thread, judged against four threads, returning at launch.
const ROOM: Launch = Launch {
    threads: std::num::NonZeroUsize::new(4),
    wait: false,
};

/// What a first try fails with of its own.
#[derive(Debug)]
struct Declined;

impl fmt::Display for Declined {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("declined")
    }
}

impl Error for Declined {}

fn landed(firing: &Firing) -> bool {
    firing.outcome().is_some_and(Outcome::landed)
}

/// The failure of `firing`, which has ended.
fn failure(firing: &Firing) -> FiringFailed {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed.clone(),
        other => panic!("failed, not {other:?}"),
    }
}

/// The failure of `firing`, timed out, and its words.
fn timed_out(firing: &Firing) -> (TimedOut, String) {
    let failed = failure(firing);
    assert_eq!(failed.kind, FailureKind::TimedOut);
    let words = failed.error.to_string();
    let timed_out = failed
        .error
        .downcast_ref::<TimedOut>()
        .expect("a timed-out firing fails with a TimedOut")
        .clone();
    (timed_out, words)
}

/// A builder of a net whose clock reads real time from `hand`, with
/// `Inbox`, holding 7, and `Out`.
fn workshop(hand: &ManualTime) -> (NetBuilder, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [7]);
    (b, inbox, out)
}

/// An inline function that returns as its limit is reached has returned
/// late: its firing fails as timed out, its result refused, its token back,
/// and nothing is abandoned. An instant before, it lands.
#[test]
fn an_inline_function_that_returns_as_its_limit_is_reached_ends_late() {
    for at in BOTH {
        let hand = ManualTime::new(start());
        let (mut b, inbox, out) = workshop(&hand);
        let moves = hand.clone();
        let work = b
            .transition(
                "Work",
                (TakeArc::new(inbox).named("n"),),
                (out.named("out").passing_on("n"),),
                move |n: Lent<u32>| {
                    moves.move_on(at.of(LIMIT));
                    (n.pass_on(),)
                },
            )
            .inline()
            .real_time_limit(LIMIT)
            .id();
        let mut net = b.build().unwrap();
        let firing = net.fire(work).unwrap().expect("named");
        if at == At::InstantBefore {
            assert!(landed(&firing), "{at:?}");
            assert_eq!(net.count(out.id()), 1);
            continue;
        }
        let (timed_out, words) = timed_out(&firing);
        assert!(timed_out.begun && !timed_out.abandoned);
        assert_eq!(
            words,
            "firing 1 of transition \"Work\" ran out of its real_time_limit of 5 s: it ended late, \
             and its result is refused"
        );
        assert!(net.abandoned().is_empty());
        assert_eq!(net.count(inbox.id()), 1, "its token is back");
    }
}

/// An async function whose task returns as its limit is reached has
/// returned late: the call that lands it fails its firing as timed out, its
/// result refused, and nothing runs on. An instant before, it lands.
#[test]
fn an_async_function_that_returns_as_its_limit_is_reached_ends_late() {
    for at in BOTH {
        let hand = ManualTime::new(start());
        let signal = Signal::new();
        let (mut b, inbox, out) = workshop(&hand);
        let waits = signal.clone();
        let fetch = b
            .transition_async(
                "Fetch",
                (TakeArc::new(inbox).named("n"),),
                (out.named("out").passing_on("n"),),
                move |n: Loan<u32>| {
                    let signal = waits.clone();
                    async move {
                        signal.wait().await;
                        (n.pass_on(),)
                    }
                },
            )
            .real_time_limit(LIMIT)
            .id();
        let mut net = b.build().unwrap();
        let by_hand = ByHand::new();
        net.set_spawner(by_hand.spawner()).unwrap();
        let firing = net.fire(fetch).unwrap().expect("named");
        by_hand.run_until_stalled();
        assert_eq!(signal.arrived(), 1, "it waits");
        hand.move_on(at.of(LIMIT));
        signal.give();
        by_hand.run_until_stalled();
        assert_eq!(by_hand.tasks(), 0, "its task returned");

        assert_eq!(
            net.catch_up().unwrap(),
            std::slice::from_ref(&firing),
            "{at:?}"
        );
        if at == At::InstantBefore {
            assert!(landed(&firing));
            assert_eq!(net.count(out.id()), 1);
            continue;
        }
        let (timed_out, words) = timed_out(&firing);
        assert!(timed_out.begun && !timed_out.abandoned);
        assert!(
            words.ends_with(": it ended late, and its result is refused"),
            "{words}"
        );
        assert!(net.abandoned().is_empty());
        assert_eq!(net.count(inbox.id()), 1, "its token is back");
    }
}

/// The limit of a later try counts from the try's own launch, and is
/// reached there exactly. With a limit of 200 ms, the first try fails of
/// its own 100 ms in, and the second, launched then, has run out of its
/// limit as real time reads 300 ms: an inline function that returns then
/// has returned late, and a call finds a function on a thread out of time
/// and abandons it. An instant before, the one lands and the other is in
/// time.
#[test]
fn a_later_try_reaches_its_limit_as_the_real_time_since_its_own_launch_does() {
    const TRY_LIMIT: Duration = Duration::from_millis(200);
    const FIRST: Duration = Duration::from_millis(100);
    for inline in [true, false] {
        for at in BOTH {
            let hand = ManualTime::new(start());
            let gate = Gate::new();
            let (mut b, inbox, out) = workshop(&hand);
            let (moves, held, calls) = (hand.clone(), gate.clone(), AtomicUsize::new(0));
            let mut again = b.transition(
                "Again",
                (TakeArc::new(inbox).named("n"),),
                (out.named("out").passing_on("n"),),
                move |n: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
                    if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        moves.move_on(FIRST);
                        return Err(Declined);
                    }
                    if inline {
                        moves.move_on(at.of(TRY_LIMIT));
                    } else {
                        held.pass();
                    }
                    Ok((n.pass_on(),))
                },
            );
            again
                .real_time_limit(TRY_LIMIT)
                .tries(2)
                .wait_between_tries(Timing::after(Duration::ZERO));
            if inline {
                again.inline();
            }
            let again = again.id();
            let mut net = b.build().unwrap();
            let returns = Returns::of(&mut net);
            let firing = net.fire_with(again, ROOM).unwrap().expect("named");
            if !inline {
                returns.next();
            }
            // The first try's failure recorded, the second launches, due at once.
            net.catch_up().unwrap();
            let case = format!("inline {inline}, {at:?}");
            if inline {
                if at == At::InstantBefore {
                    assert!(landed(&firing), "{case}");
                } else {
                    let (timed_out, _) = timed_out(&firing);
                    assert!(timed_out.begun && !timed_out.abandoned, "{case}");
                    assert_eq!(timed_out.limit, TRY_LIMIT);
                }
                continue;
            }
            gate.arrivals(1);
            assert!(!firing.is_between_tries(), "{case}: its second try runs");
            hand.move_on(at.of(TRY_LIMIT));
            let ended = net.catch_up().unwrap();
            if at == At::InstantBefore {
                assert_eq!(ended, [], "{case}: in time");
                assert!(net.abandoned().is_empty(), "{case}");
                gate.open();
                returns.next();
                net.catch_up().unwrap();
                assert!(landed(&firing), "{case}");
                continue;
            }
            assert_eq!(ended, std::slice::from_ref(&firing), "{case}");
            let (timed_out, _) = timed_out(&firing);
            assert!(timed_out.begun && timed_out.abandoned, "{case}");
            assert_eq!(net.abandoned().len(), 1, "{case}: its function runs on");
            gate.open();
            returns.next();
            net.catch_up().unwrap();
            assert!(net.abandoned().is_empty(), "{case}: its return told");
            assert_eq!(net.count(inbox.id()), 1, "{case}: its token is back");
        }
    }
}

/// What a firing reads of its limit as real time reaches it: no time left,
/// and abandoned, before any call has noticed; and the call that looks then
/// fails it as timed out, a function on a thread listed as abandoned and an
/// async one stopped. An instant before, an instant is left, nothing is
/// abandoned, the call finds it in time and it lands.
#[test]
fn a_firing_reads_no_time_left_and_abandoned_once_its_limit_is_reached() {
    for on_thread in [true, false] {
        for at in BOTH {
            let hand = ManualTime::new(start());
            let (gate, signal) = (Gate::new(), Signal::new());
            let (told, heard) = mpsc::channel::<FiringInfo>();
            let (mut b, inbox, out) = workshop(&hand);
            let into = (TakeArc::new(inbox).named("n"), AskFiring);
            let back = (out.named("out").passing_on("n"),);
            let mut work = if on_thread {
                let held = gate.clone();
                b.transition(
                    "Work",
                    into,
                    back,
                    move |n: Lent<u32>, firing: FiringInfo| {
                        told.send(firing).unwrap();
                        held.pass();
                        (n.pass_on(),)
                    },
                )
            } else {
                let waits = signal.clone();
                b.transition_async(
                    "Work",
                    into,
                    back,
                    move |n: Loan<u32>, firing: FiringInfo| {
                        let (told, signal) = (told.clone(), waits.clone());
                        async move {
                            told.send(firing).unwrap();
                            signal.wait().await;
                            (n.pass_on(),)
                        }
                    },
                )
            };
            let work = work.real_time_limit(LIMIT).id();
            let mut net = b.build().unwrap();
            let by_hand = ByHand::new();
            net.set_spawner(by_hand.spawner()).unwrap();
            let returns = Returns::of(&mut net);
            let firing = net.fire_with(work, ROOM).unwrap().expect("named");
            by_hand.run_until_stalled();
            let info = heard.recv_timeout(PATIENCE).expect("its function starts");
            hand.move_on(at.of(LIMIT));
            let case = format!("on a thread {on_thread}, {at:?}");

            if at == At::InstantBefore {
                assert_eq!(info.real_time_left(), INSTANT, "{case}");
                assert!(!info.abandoned(), "{case}");
                assert_eq!(net.catch_up().unwrap(), [], "{case}: in time");
                assert!(net.abandoned().is_empty(), "{case}");
                if on_thread {
                    gate.open();
                    returns.next();
                } else {
                    signal.give();
                    by_hand.run_until_stalled();
                }
                net.catch_up().unwrap();
                assert!(landed(&firing), "{case}");
                continue;
            }
            assert_eq!(info.real_time_left(), Duration::ZERO, "{case}");
            assert!(info.abandoned(), "{case}: before any call has noticed");
            assert_eq!(
                net.catch_up().unwrap(),
                std::slice::from_ref(&firing),
                "{case}"
            );
            let (timed_out, words) = timed_out(&firing);
            assert!(timed_out.begun, "{case}");
            assert_eq!(timed_out.abandoned, on_thread, "{case}");
            let after = if on_thread {
                ": its function, abandoned, has not returned, and no net launches beside it until \
                 it returns"
            } else {
                ": its async function was stopped, and nothing runs on"
            };
            assert!(words.ends_with(after), "{case}: {words}");
            assert_eq!(
                net.abandoned().len(),
                usize::from(on_thread),
                "{case}: a function on a thread is listed as abandoned"
            );
            if on_thread {
                gate.open();
                returns.next();
                net.catch_up().unwrap();
                assert!(net.abandoned().is_empty(), "{case}: its return told");
            }
        }
    }
}

/// A garage whose port is `Bay`.
fn garage() -> Net {
    let mut b = NetBuilder::new();
    let bay = b.place::<String>("Bay");
    b.port(bay);
    b.build().unwrap()
}

/// A write an inline function asks as its limit is reached is refused at
/// once, as an abandoned function's is, though no call has noticed: its
/// firing fails by the limit, the refusal, which the function went on
/// from, not told, and the garage keeps no car. An instant before, the
/// write is taken and the firing lands with it.
#[test]
fn a_write_an_inline_function_asks_once_its_limit_is_reached_is_refused_at_once() {
    for at in BOTH {
        let hand = ManualTime::new(start());
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let garages = b.place_nested::<Net>("Garages");
        b.seed(garages, [garage()]);
        let (moves, (told, heard)) = (hand.clone(), mpsc::channel::<Result<(), String>>());
        let park = b
            .transition(
                "Park",
                (TakeArc::new(garages).reaching(["Bay"]).named("garage"),),
                (garages.named("back").passing_on("garage"),),
                move |garage: Lent<Net>| {
                    moves.move_on(at.of(LIMIT));
                    let bay = garage.place_ref::<String>("Bay").unwrap();
                    let put = garage.net().put(bay, "car".to_owned());
                    told.send(
                        put.map(drop)
                            .map_err(|refused: NetError| refused.to_string()),
                    )
                    .unwrap();
                    (garage.pass_on(),)
                },
            )
            .inline()
            .real_time_limit(LIMIT)
            .id();
        let mut net = b.build().unwrap();
        let firing = net.fire(park).unwrap().expect("named");
        let put = heard.recv_timeout(PATIENCE).expect("it wrote");
        let (token, _) = net.tokens(garages.id()).next().unwrap();
        let cars = {
            let inside = net.nested(garages.id(), token).unwrap()[0].1;
            inside.count(inside.place_named("Bay").unwrap())
        };
        if at == At::InstantBefore {
            assert_eq!(put, Ok(()), "{at:?}");
            assert!(landed(&firing));
            assert_eq!(cars, 1);
            continue;
        }
        let refused = put.expect_err("refused at the limit");
        assert!(refused.contains("ran out of time"), "{refused}");
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::TimedOut);
        assert!(failed.later.is_none(), "the refusal is not told");
        assert_eq!(cars, 0, "the write was refused");
    }
}

/// An async function whose task is first polled as its limit is reached
/// never runs: its firing fails as timed out, its function not begun. An
/// instant before, it runs and lands.
#[test]
fn an_async_function_that_would_start_as_its_limit_is_reached_never_runs() {
    for at in BOTH {
        let hand = ManualTime::new(start());
        let called = Arc::new(AtomicBool::new(false));
        let (mut b, inbox, out) = workshop(&hand);
        let calls = Arc::clone(&called);
        let fetch = b
            .transition_async(
                "Fetch",
                (TakeArc::new(inbox).named("n"),),
                (out.named("out").passing_on("n"),),
                move |n: Loan<u32>| {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls.store(true, Ordering::SeqCst);
                        (n.pass_on(),)
                    }
                },
            )
            .real_time_limit(LIMIT)
            .id();
        let mut net = b.build().unwrap();
        let by_hand = ByHand::new();
        net.set_spawner(by_hand.spawner()).unwrap();
        let firing = net.fire(fetch).unwrap().expect("named");
        hand.move_on(at.of(LIMIT));
        by_hand.run_until_stalled();
        assert_eq!(by_hand.tasks(), 0, "{at:?}: its task ended");
        assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
        if at == At::InstantBefore {
            assert!(called.load(Ordering::SeqCst));
            assert!(landed(&firing));
            continue;
        }
        assert!(!called.load(Ordering::SeqCst), "its function never ran");
        let (timed_out, words) = timed_out(&firing);
        assert!(!timed_out.begun && !timed_out.abandoned);
        assert!(
            words.ends_with(": its transition function had not begun, and never runs"),
            "{words}"
        );
        assert_eq!(net.count(inbox.id()), 1, "its token is back");
    }
}
