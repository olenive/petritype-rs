//! A transition function that writes into a net it took once its firing has
//! run out of its real-time limit or passed its net-time deadline, before
//! any call has noticed, is refused at once, as an abandoned function's
//! write is: the refusal follows from what ends the firing, and is not told
//! (`abandoned_functions.rs` pins that). What the function then fails with
//! is told after the limit, as for any function abandoned; the limit first
//! found passed, by a write, by the function's start or by a call, is the
//! one its firing fails by; and a later try is not refused for the limit an
//! earlier try ran out of.
//!
//! Real time is a `ManualTime`, moved by the test once the function has
//! come to its gate, and a thread held back before it calls its function
//! is held by the net's thread starter. Nothing sleeps or polls.

use std::error::Error;
use std::fmt;
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, Event, FailureKind, Firing, FiringFailed, Lent, ManualTime, Net, NetBuilder, NetError,
    Outcome, PassOn, PlaceRef, TakeArc, Timing, TransitionId,
};

use crate::support;
use support::gate::{Gate, PATIENCE, Returns};

/// 2027-01-15T08:00:00Z.
fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A garage whose port is `Bay`.
fn garage() -> Net {
    let mut b = NetBuilder::new();
    let bay = b.place::<String>("Bay");
    b.port(bay);
    b.build().unwrap()
}

/// What a function fails with of its own once its write is refused.
#[derive(Debug)]
struct Stuck;

impl fmt::Display for Stuck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the barrier stuck")
    }
}

impl Error for Stuck {}

/// The failure of `firing`, which has ended.
fn failure(firing: &Firing) -> FiringFailed {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed.clone(),
        other => panic!("failed, not {other:?}"),
    }
}

/// The garages, `Park`, which takes a garage reaching its `Bay`, and the
/// garage's `Bay`, by the net it is of.
struct Garages {
    net: Net,
    park: TransitionId,
    garages: PlaceRef<Net>,
}

impl Garages {
    /// The garage's id.
    fn garage(&self) -> petritype::NetId {
        let (token, _) = self.net.tokens(self.garages.id()).next().unwrap();
        self.net.nested(self.garages.id(), token).unwrap()[0].1.id()
    }

    /// How many cars the garage's `Bay` holds.
    fn cars(&self) -> usize {
        let (token, _) = self.net.tokens(self.garages.id()).next().unwrap();
        let inside = self.net.nested(self.garages.id(), token).unwrap()[0].1;
        inside.count(inside.place_named("Bay").unwrap())
    }
}

/// Garages on `clock` whose `Park`, of the real-time limit `limit` and a
/// deadline a minute after its launch, runs `function` on the garage it
/// takes, failing with what it fails with, declared further by `declare`.
fn garages<E: Error + Send + Sync + 'static>(
    clock: Clock,
    limit: Duration,
    function: impl Fn(&Lent<Net>) -> Result<(), E> + Send + Sync + 'static,
    declare: impl FnOnce(&mut petritype::TransitionBuilder<'_>),
) -> Garages {
    let mut b = NetBuilder::new();
    b.clock(clock);
    let garages = b.place_nested::<Net>("Garages");
    b.seed(garages, [garage()]);
    let mut park = b.transition(
        "Park",
        (TakeArc::new(garages).reaching(["Bay"]).named("garage"),),
        (garages.named("back").passing_on("garage"),),
        move |garage: Lent<Net>| -> Result<(PassOn<Net>,), E> {
            function(&garage)?;
            Ok((garage.pass_on(),))
        },
    );
    park.real_time_limit(limit)
        .net_time_deadline(Timing::after(secs(60)));
    declare(&mut park);
    let park = park.id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Garages { net, park, garages }
}

/// A car put into the garage's `Bay`, the answer told on `told`.
fn put_car(garage: &Lent<Net>, told: &mpsc::Sender<Result<(), String>>) -> Result<(), NetError> {
    let bay = garage.place_ref::<String>("Bay").unwrap();
    let put = garage.net().put(bay, "car".to_owned());
    told.send(put.as_ref().map(drop).map_err(ToString::to_string))
        .unwrap();
    put
}

/// Which limit a firing runs out of before any call has noticed.
#[derive(Debug, Clone, Copy)]
enum Limit {
    /// Its real-time limit, five seconds.
    RealTime,
    /// Its deadline, a minute after its launch, on a clock that moves with
    /// real time, its real-time limit five minutes.
    Deadline,
}

/// A function that fails once its write past its limit is refused is told
/// with what it failed with after the limit, as any function abandoned is:
/// its own failure, or the refusal it passed on as its own error, which a
/// caller that names nets its own way reads with the garage so named. The
/// firing fails by the limit, which a write found passed first.
#[test]
fn a_failure_after_a_write_refused_past_the_limit_is_told_after_the_limit() {
    for limit in [Limit::RealTime, Limit::Deadline] {
        for passes_on in [false, true] {
            let case = format!("{limit:?}, passes on {passes_on}");
            let hand = ManualTime::new(start());
            let gate = Gate::new();
            let held = gate.clone();
            let (told, heard) = mpsc::channel();
            let clock = Clock::simulated(start()).rate(1.0).source(hand.clone());
            let real_time_limit = match limit {
                Limit::RealTime => secs(5),
                Limit::Deadline => secs(300),
            };
            let mut g = if passes_on {
                garages(
                    clock,
                    real_time_limit,
                    move |garage| {
                        held.pass();
                        put_car(garage, &told)
                    },
                    |_| {},
                )
            } else {
                garages(
                    clock,
                    real_time_limit,
                    move |garage| {
                        held.pass();
                        put_car(garage, &told).map_err(|_| Stuck)
                    },
                    |_| {},
                )
            };
            let returns = Returns::of(&mut g.net);
            let firing = g.net.fire(g.park).unwrap().expect("named");
            gate.arrivals(1);
            hand.move_on(match limit {
                Limit::RealTime => secs(5),
                Limit::Deadline => secs(60),
            });
            gate.open();
            let refused = heard
                .recv_timeout(PATIENCE)
                .unwrap()
                .expect_err("refused at once");
            returns.next();
            assert!(firing.outcome().is_none(), "{case}: no call has looked");
            g.net.catch_up().unwrap();

            let failed = failure(&firing);
            let kind = match limit {
                Limit::RealTime => FailureKind::TimedOut,
                Limit::Deadline => FailureKind::DeadlinePassed,
            };
            assert_eq!(failed.kind, kind, "{case}");
            let own = if passes_on {
                refused.clone()
            } else {
                "the barrier stuck".to_owned()
            };
            let later = failed.later.as_deref().expect("told after the limit");
            assert_eq!(
                (later.kind, later.error.to_string()),
                (FailureKind::TransitionFunction, own.clone()),
                "{case}"
            );
            let first = failed.error.to_string();
            assert!(first.ends_with("it failed late"), "{case}: {first}");
            assert_eq!(
                failed.error_text(),
                format!("{first}; then its transition function failed: {own}"),
                "{case}"
            );
            let garage = g.garage();
            let ends: Vec<String> = g
                .net
                .drain_events_naming(|mention| {
                    assert_eq!(mention.id, Some(garage), "{mention:?}");
                    "the garage".to_owned()
                })
                .into_iter()
                .filter_map(|event| match event {
                    Event::Launched { .. } => Some("launched".to_owned()),
                    Event::Failed { error, .. } => Some(error),
                    Event::Nested { .. } => None,
                    other => Some(format!("{other:?}")),
                })
                .collect();
            let library = format!("net \"{garage:?}\"");
            assert_eq!(
                own.contains(&library),
                passes_on,
                "{case}: the refusal names the garage: {own}"
            );
            assert_eq!(
                ends,
                [
                    "launched".to_owned(),
                    failed.error_text().replace(&library, "the garage")
                ],
                "{case}"
            );
            assert_eq!(g.cars(), 0, "{case}: nothing landed");
        }
    }
}

/// The limit a write finds passed first is the one its firing fails by. On
/// a clock that stands still, its deadline is reached at the advance to it;
/// the function's write then finds the deadline passed, and its real-time
/// limit passes after: the firing fails by its deadline. Where no write
/// looked between, the call that finds both tells the real-time limit.
#[test]
fn the_limit_a_write_finds_first_is_the_one_its_firing_fails_by() {
    for writes in [true, false] {
        let hand = ManualTime::new(start());
        let (at_write, at_return) = (Gate::new(), Gate::new());
        let (wrote, returned) = (at_write.clone(), at_return.clone());
        let (told, heard) = mpsc::channel();
        let mut g = garages(
            Clock::simulated(start()).source(hand.clone()),
            secs(10),
            move |garage| {
                wrote.pass();
                if writes {
                    put_car(garage, &told).expect_err("past its deadline");
                }
                returned.pass();
                Ok::<(), Stuck>(())
            },
            |_| {},
        );
        let returns = Returns::of(&mut g.net);
        let firing = g.net.fire(g.park).unwrap().expect("named");
        at_write.arrivals(1);
        g.net.advance_to(start() + secs(60)).unwrap();
        at_write.open();
        if writes {
            let refused = heard.recv_timeout(PATIENCE).unwrap().unwrap_err();
            assert!(refused.contains("passed its deadline"), "{refused}");
        }
        at_return.arrivals(1);
        hand.move_on(secs(10));
        at_return.open();
        returns.next();
        g.net.catch_up().unwrap();
        let expected = if writes {
            FailureKind::DeadlinePassed
        } else {
            FailureKind::TimedOut
        };
        assert_eq!(failure(&firing).kind, expected, "writes {writes}");
    }
}

// ----- a thread held back before it calls its function ------------------------

type Work = Box<dyn FnOnce() + Send>;

/// The thread [`held_back`] keeps: the one test that holds a thread back
/// has it.
static KEPT: Mutex<Vec<Work>> = Mutex::new(Vec::new());

/// A thread starter that starts nothing, keeping each thread's work, as a
/// thread the system has not yet run.
fn held_back(work: Work) -> std::io::Result<()> {
    KEPT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(work);
    Ok(())
}

/// Runs here, to its end, the one thread kept, which reaches the function
/// and calls it or lets go of it.
fn let_the_thread_through() {
    let work = {
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(kept.len(), 1, "one thread kept");
        kept.remove(0)
    };
    work();
}

/// The limit a function's start finds passed first is the one its firing
/// fails by. Its thread is held back before it calls the function while the
/// deadline passes, on a clock that stands still; let through, its start
/// finds the deadline passed and never calls the function; the real-time
/// limit passes after, and the call that looks fails the firing by its
/// deadline. Let through only once both have passed, the start finds the
/// real-time limit.
#[test]
fn the_limit_a_function_s_start_finds_first_is_the_one_its_firing_fails_by() {
    for (through_between, expected) in [
        (true, FailureKind::DeadlinePassed),
        (false, FailureKind::TimedOut),
    ] {
        let hand = ManualTime::new(start());
        let mut g = garages(
            Clock::simulated(start()).source(hand.clone()),
            secs(10),
            |_| -> Result<(), Stuck> { panic!("its start found it late: never called") },
            |_| {},
        );
        g.net.set_thread_starter(held_back);
        let returns = Returns::of(&mut g.net);
        let firing = g.net.fire(g.park).unwrap().expect("named");
        g.net.advance_to(start() + secs(60)).unwrap();
        if through_between {
            let_the_thread_through();
            returns.next();
        }
        hand.move_on(secs(10));
        if !through_between {
            let_the_thread_through();
            returns.next();
        }
        g.net.catch_up().unwrap();
        assert_eq!(
            failure(&firing).kind,
            expected,
            "let through between {through_between}"
        );
    }
}

/// A later try is not refused for the limit an earlier try ran out of. The
/// first try writes past its real-time limit, before any call has noticed,
/// is refused and goes on; its try fails by the limit alone. The second
/// try's write, in time, lands with it, once.
#[test]
fn a_later_try_is_not_refused_for_the_limit_an_earlier_try_ran_out_of() {
    let hand = ManualTime::new(start());
    let gate = Gate::new();
    let held = gate.clone();
    let (told, heard) = mpsc::channel();
    let mut g = garages(
        Clock::simulated(start()).source(hand.clone()),
        secs(5),
        move |garage| {
            held.pass();
            // A refusal is gone on from.
            let _ = put_car(garage, &told);
            Ok::<(), Stuck>(())
        },
        |park| {
            park.tries(2);
        },
    );
    let returns = Returns::of(&mut g.net);
    let firing = g.net.fire(g.park).unwrap().expect("named");
    gate.arrivals(1);
    hand.move_on(secs(5));
    gate.open();
    let first = heard.recv_timeout(PATIENCE).unwrap();
    assert!(
        first
            .as_ref()
            .is_err_and(|refused| refused.contains("ran out of time")),
        "{first:?}"
    );
    returns.next();
    g.net.catch_up().unwrap();
    assert!(firing.is_between_tries(), "its first try failed");
    let tried: Vec<(FailureKind, String)> = g
        .net
        .drain_events()
        .filter_map(|event| match event {
            Event::TryFailed { kind, error, .. } => Some((kind, error)),
            _ => None,
        })
        .collect();
    assert_eq!(tried.len(), 1, "{tried:?}");
    assert_eq!(tried[0].0, FailureKind::TimedOut);
    assert_eq!(
        tried[0].1,
        format!(
            "firing {} of transition \"Park\" ran out of its real_time_limit of 5 s: it ended \
             late, and its result is refused",
            firing.id()
        ),
        "the limit alone"
    );

    g.net.advance().unwrap();
    g.net.catch_up().unwrap();
    assert_eq!(
        heard.recv_timeout(PATIENCE).unwrap(),
        Ok(()),
        "the second try's write is taken"
    );
    returns.next();
    g.net.catch_up().unwrap();
    assert!(firing.outcome().is_some_and(Outcome::landed));
    assert_eq!(g.cars(), 1, "its write landed, once");
}
