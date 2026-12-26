//! A later try is its firing carrying on, not a new launch, so it does not
//! count against a run's limit on launches: a run at that limit lands what is
//! in flight and launches each try that is due in its tree, until none is due
//! that can launch, one firing at a time and concurrently alike
//! (`rules/firing.md` 27). A try due later is left, and so is one that cannot
//! launch now. No test sleeps or polls: the clocks stand still or read a
//! source moved by hand, and a function waits at a gate.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSummary};
use petritype::{
    Clock, DueKind, Event, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, TakeArc,
    Timing, Waiting,
};

use crate::support;
use support::gate::{Gate, Returns, patiently};
use support::held::{MINUTE, nine};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// Each mode, `Work` in the net run and in a net inside it.
fn cases() -> impl Iterator<Item = (Mode, bool, String)> {
    MODES.into_iter().flat_map(|mode| {
        [false, true].map(|inside| (mode, inside, format!("{mode:?}, inside {inside}")))
    })
}

/// What `Work` does as it is on a try of that number.
type OnTry = Arc<Mutex<BTreeMap<u32, Arc<dyn Fn() + Send + Sync>>>>;

struct Making {
    /// The try on which `Work` lands a job.
    lands_on: u32,
    inside: bool,
    jobs: u32,
    /// How many of its firings go at a time.
    at_once: u32,
    rate: f64,
    wait: Duration,
    inline: bool,
}

impl Default for Making {
    fn default() -> Making {
        Making {
            lands_on: 2,
            inside: false,
            jobs: 1,
            at_once: 1,
            rate: 0.0,
            wait: Duration::ZERO,
            inline: false,
        }
    }
}

/// A net whose `Work`, of three tries, lands each job on its `lands_on`th,
/// the next due `wait` after one failed: the net run, or its subnet `Shop`.
struct Bench {
    net: Net,
    inside: bool,
    hand: ManualTime,
    on_try: OnTry,
    /// How many tries each job has had.
    tried: Arc<Mutex<BTreeMap<u32, u32>>>,
}

impl Bench {
    fn new(making: Making) -> Bench {
        Bench::with(making, |_| {})
    }

    /// With what `more` adds beside `Work`.
    fn with(making: Making, more: impl FnOnce(&mut NetBuilder)) -> Bench {
        let on_try = OnTry::default();
        let tried: Arc<Mutex<BTreeMap<u32, u32>>> = Arc::default();
        let mut b = NetBuilder::new();
        b.exposed();
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, 0..making.jobs);
        let done = b.place::<u32>("Done");
        let (does, counts) = (Arc::clone(&on_try), Arc::clone(&tried));
        let mut work = b.transition(
            "Work",
            (TakeArc::new(jobs).named("job"),),
            (done.named("done"),),
            move |job: Lent<u32>| {
                let number = {
                    let mut counts = counts.lock().unwrap();
                    let count = counts.entry(*job).or_insert(0);
                    *count += 1;
                    *count
                };
                let does = does.lock().unwrap().get(&number).cloned();
                if let Some(does) = does {
                    does();
                }
                match number < making.lands_on {
                    true => Err(std::io::Error::other(format!("try {number} declined"))),
                    false => Ok((*job,)),
                }
            },
        );
        work.tries(3)
            .wait_between_tries(Timing::after(making.wait))
            .auto_concurrency(making.at_once);
        if making.inline {
            work.inline();
        }
        more(&mut b);
        if making.inside {
            let shop = b.build().unwrap();
            b = NetBuilder::new();
            b.exposed();
            b.subnet_place("Shop", shop);
        }
        let hand = ManualTime::new(nine());
        let clock = Clock::simulated(nine()).rate(making.rate);
        b.clock(clock.source(hand.clone()));
        Bench {
            net: b.build().unwrap(),
            inside: making.inside,
            hand,
            on_try,
            tried,
        }
    }

    /// `act` on the net `Work` is in.
    fn at<R>(&mut self, act: impl FnOnce(&mut Net) -> R) -> R {
        match self.inside {
            true => {
                let shop = self.net.place_named("Shop").unwrap();
                self.net.subnet_scope(shop, act).unwrap()
            }
            false => act(&mut self.net),
        }
    }

    fn fire(&mut self, name: &str) {
        self.at(|net| {
            let transition = net.transition_named(name).unwrap();
            net.fire(transition).unwrap().expect("named");
        });
    }

    /// `Work` fired by the program, its first try declined.
    fn declined(&mut self) {
        let returns = Returns::of(&mut self.net);
        self.fire("Work");
        if self.net.in_flight_summary().in_flight > 0 {
            returns.next();
            self.net.catch_up_deep().unwrap();
        }
    }

    fn switch(&mut self, on: bool) {
        self.at(|net| {
            let work = net.transition_named("Work").unwrap();
            match on {
                true => net.switch_on(work).unwrap(),
                false => net.switch_off(work).unwrap(),
            }
        });
    }

    fn does_on(&self, number: u32, does: impl Fn() + Send + Sync + 'static) {
        self.on_try.lock().unwrap().insert(number, Arc::new(does));
    }

    fn moves_on_at(&self, number: u32, by: Duration) {
        let hand = self.hand.clone();
        self.does_on(number, move || hand.move_on(by));
    }

    fn try_run(
        &mut self,
        mode: Mode,
        limit: u64,
        until: Option<SystemTime>,
    ) -> Result<RunSummary, DriverError> {
        let limits = Limits {
            stop_after_n_firings: Some(limit),
            until,
            ..Limits::default()
        };
        patiently("the run", &mut self.net, move |net| {
            drivers::run(net, mode, limits)
        })
    }

    fn run(&mut self, mode: Mode, limit: u64, until: Option<SystemTime>) -> RunSummary {
        self.try_run(mode, limit, until).unwrap()
    }

    /// The jobs landed, those left between tries, and those not begun.
    fn ended(&mut self) -> (usize, usize, usize) {
        self.at(|net| {
            assert_eq!(net.firings_in_flight(), []);
            let count = |name| net.count(net.place_named(name).unwrap());
            (
                count("Done"),
                net.firings_between_tries().len(),
                count("Jobs"),
            )
        })
    }

    /// The most tries any job has had.
    fn most_tried(&self) -> u32 {
        *self.tried.lock().unwrap().values().max().unwrap()
    }
}

/// `name`, which takes the one token of its own place.
fn doing(b: &mut NetBuilder, name: &str, act: impl Fn() + Send + Sync + 'static) {
    let from = b.place::<u32>(format!("In {name}"));
    b.seed(from, [1]);
    let take = (TakeArc::new(from).named("x"),);
    b.transition(name, take, (), move |_: Lent<u32>| act());
}

/// A job more than the limit is not begun.
#[test]
fn each_try_due_at_once_launches_though_the_limit_is_spent() {
    for (mode, inside, case) in cases() {
        for lands_on in [2, 3] {
            for jobs in [1, 2] {
                for inline in [false, true] {
                    let case = format!("{case}, try {lands_on}, {jobs} jobs, inline {inline}");
                    let mut bench = Bench::new(Making {
                        lands_on,
                        inside,
                        inline,
                        jobs: jobs + 1,
                        at_once: jobs,
                        ..Making::default()
                    });
                    let summary = bench.run(mode, jobs.into(), None);
                    assert_eq!(bench.ended(), (jobs as usize, 0, 1), "{case}");
                    let counts = (summary.counts.launched, summary.counts.landed);
                    assert_eq!(counts, (jobs.into(), jobs.into()), "{case}");
                    assert_eq!((summary.quiesced, summary.waiting), (false, None), "{case}");
                }
            }
        }
    }
}

/// The run's one fire, of a net inside, launches the first job's third try
/// before it chooses the second job: `Pause`, inline, holds the run until that
/// job's second try has returned. The third is in flight still as the fire
/// ends, the limit then spent, until the second job's third try: the run lands
/// and counts it.
#[test]
fn a_later_try_that_the_run_s_last_fire_launched_is_the_run_s_to_land() {
    let returns: Arc<Mutex<Option<Returns>>> = Arc::default();
    let hears = Arc::clone(&returns);
    let mut bench = Bench::with(
        Making {
            lands_on: 3,
            inside: true,
            jobs: 2,
            at_once: 2,
            rate: 1.0,
            ..Making::default()
        },
        |b| {
            let from = b.place::<u32>("In Pause");
            b.seed(from, [1]);
            let take = (TakeArc::new(from).named("x"),);
            let paused = AtomicBool::new(false);
            let pause = move |_: Lent<u32>| {
                if !paused.swap(true, Ordering::SeqCst) {
                    return Err(std::io::Error::other("declined"));
                }
                hears.lock().unwrap().as_ref().unwrap().next();
                Ok(())
            };
            b.transition("Pause", take, (), pause)
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(MINUTE));
        },
    );
    // The first job's first try returns once `Pause` waits, and the run finds
    // it failed: its second and `Pause`'s are then due at one instant, and its
    // own goes first.
    let begun = Gate::new();
    let waits = begun.clone();
    bench.does_on(1, move || waits.pass());
    bench.fire("Work");
    bench.fire("Pause");
    bench.hand.move_on(MINUTE);
    let heard = Returns::of(&mut bench.net);
    begun.open();
    heard.next();
    *returns.lock().unwrap() = Some(heard);
    let (gate, thirds) = (Gate::new(), AtomicU32::new(0));
    bench.does_on(3, move || {
        match thirds.fetch_add(1, Ordering::SeqCst) {
            0 => gate.pass(),
            // The second job's.
            _ => gate.open(),
        }
    });
    let summary = bench.run(Mode::Sequential, 1, None);
    assert_eq!(bench.ended(), (2, 0, 0));
    // `Pause` landed too.
    assert_eq!((summary.counts.launched, summary.counts.landed), (1, 3));
}

#[test]
fn one_the_program_launched_is_carried_on_by_a_run_that_may_launch_nothing() {
    for (mode, inside, case) in cases() {
        for lands_on in [2, 3] {
            for declined in [false, true] {
                let case = format!("{case}, try {lands_on}, between tries {declined}");
                let mut bench = Bench::new(Making {
                    lands_on,
                    inside,
                    jobs: 2,
                    ..Making::default()
                });
                match declined {
                    true => bench.declined(),
                    false => bench.fire("Work"),
                }
                let summary = bench.run(mode, 0, None);
                assert_eq!(bench.ended(), (1, 0, 1), "{case}");
                let counts = (summary.counts.launched, summary.counts.landed);
                assert_eq!(counts, (0, 1), "{case}");
            }
        }
    }
}

#[test]
fn a_try_due_later_is_left_and_one_whose_transition_is_switched_off() {
    for (mode, inside, case) in cases() {
        let making = |rate| Making {
            inside,
            rate,
            wait: MINUTE,
            ..Making::default()
        };
        for rate in [0.0, 1.0] {
            let mut bench = Bench::new(making(rate));
            let summary = bench.run(mode, 1, None);
            assert_eq!(
                (summary.counts.launched, summary.waiting),
                (1, None),
                "{case}"
            );
            assert_eq!(bench.ended(), (0, 1, 0), "{case}");
        }
        let mut bench = Bench::new(making(0.0));
        bench.run(mode, 1, None);
        bench.switch(false);
        bench.net.advance_by(MINUTE).unwrap();
        bench.run(mode, 0, None);
        assert_eq!(bench.ended(), (0, 1, 0), "{case}");
        bench.switch(true);
        bench.run(mode, 0, None);
        assert_eq!(bench.ended(), (1, 0, 0), "{case}: due since");
    }
}

#[test]
fn one_that_fails_its_last_try_there_ends_the_run_with_its_error() {
    for (mode, inside, case) in cases() {
        for launched in [false, true] {
            let case = format!("{case}, launched by the program {launched}");
            let mut bench = Bench::new(Making {
                lands_on: 4,
                inside,
                ..Making::default()
            });
            if launched {
                bench.declined();
            }
            let failed = bench.try_run(mode, u64::from(!launched), None);
            let Err(DriverError::FiringFailed { error, summary }) = failed else {
                panic!("{case}: {failed:?}");
            };
            assert_eq!(error.error.to_string(), "try 3 declined", "{case}");
            assert_eq!(summary.counts.failed, 1, "{case}");
            assert_eq!(
                (bench.most_tried(), bench.ended()),
                (3, (0, 0, 1)),
                "{case}"
            );
        }
    }
}

/// `Break`, abandoned at its limit, still runs: no try launches meanwhile,
/// and a run that launches nothing new ends, naming no error.
#[test]
fn one_an_abandoned_function_holds_up_is_left() {
    for (mode, inside, case) in cases() {
        let gate = Gate::new();
        let held = gate.clone();
        let mut bench = Bench::with(
            Making {
                inside,
                rate: 1.0,
                wait: MINUTE,
                ..Making::default()
            },
            |b| {
                let from = b.place::<u32>("In Break");
                b.seed(from, [1]);
                let take = (TakeArc::new(from).named("x"),);
                b.transition("Break", take, (), move |_: Lent<u32>| held.pass())
                    .real_time_limit(MINUTE);
            },
        );
        bench.declined();
        bench.fire("Break");
        gate.arrivals(1);
        bench.hand.move_on(MINUTE);
        bench.net.catch_up_deep().unwrap();
        let summary = bench.run(mode, 0, None);
        assert_eq!((summary.quiesced, summary.waiting), (false, None), "{case}");
        assert_eq!(bench.ended(), (0, 1, 0), "{case}");
        gate.open();
    }
}

/// `Look`'s guard, which reads external state and so is asked in each round
/// that chooses, is asked nothing by a run that may launch nothing new.
#[test]
fn a_run_at_its_limit_chooses_nothing() {
    for (mode, inside, case) in cases() {
        let asked = Arc::new(AtomicU32::new(0));
        let asks = Arc::clone(&asked);
        let mut bench = Bench::with(
            Making {
                inside,
                ..Making::default()
            },
            |b| {
                let skies = b.place::<u32>("Skies");
                b.seed(skies, [1]);
                let take = (TakeArc::new(skies).named("sky"),);
                b.transition("Look", take, (), |_: Lent<u32>| {})
                    .guard(Guard::function("clear", ("sky",), move |_: &u32| {
                        asks.fetch_add(1, Ordering::SeqCst);
                        true
                    }))
                    .reads_external_state(ExternalState::new());
            },
        );
        bench.declined();
        asked.store(0, Ordering::SeqCst);
        bench.run(mode, 0, None);
        assert_eq!(asked.load(Ordering::SeqCst), 0, "{case}");
        assert_eq!(bench.ended(), (1, 0, 0), "{case}");
    }
}

/// Two are due as the run begins; the clock passes its instant as the first
/// try runs. A look that finds two due on threads launches both.
#[test]
fn none_launches_once_the_run_s_instant_has_passed() {
    for (mode, inside, case) in cases() {
        for inline in [false, true] {
            let case = format!("{case}, inline {inline}");
            let mut bench = Bench::new(Making {
                lands_on: if inline { 2 } else { 3 },
                inside,
                inline,
                rate: 1.0,
                wait: MINUTE,
                jobs: 2,
                at_once: 2,
            });
            bench.declined();
            bench.declined();
            bench.hand.move_on(MINUTE);
            bench.moves_on_at(2, 3 * MINUTE);
            let summary = bench.run(mode, 0, Some(nine() + 2 * MINUTE));
            let ended = if inline { (1, 1, 0) } else { (0, 2, 0) };
            assert_eq!(bench.ended(), ended, "{case}");
            assert!(!summary.quiesced, "{case}");
            assert_eq!(bench.most_tried(), 2, "{case}: no third try");
        }
    }
}

/// The run begins at its instant, or a minute past it, its limit spent and a
/// try due a minute before that.
#[test]
fn the_last_round_launches_what_was_due_by_the_run_s_instant() {
    for (mode, inside, case) in cases() {
        let mut bench = Bench::new(Making {
            inside,
            rate: 1.0,
            wait: MINUTE,
            ..Making::default()
        });
        bench.declined();
        bench.hand.move_on(2 * MINUTE);
        let summary = bench.run(mode, 0, Some(nine() + 2 * MINUTE));
        assert_eq!(bench.ended(), (1, 0, 0), "{case}");
        assert_eq!((summary.quiesced, summary.waiting), (false, None), "{case}");
    }
}

/// The clock moves on past the instant as the round lands `Mix`, which had
/// returned before it, at the run's limit on launches and short of it.
#[test]
fn the_last_round_launches_it_however_late_the_round_looks() {
    for ((mode, inside, case), limit) in cases().flat_map(|case| [(case.clone(), 5), (case, 0)]) {
        let case = format!("{case}, limit {limit}");
        let mut bench = Bench::with(
            Making {
                inside,
                rate: 1.0,
                wait: MINUTE,
                ..Making::default()
            },
            |b| doing(b, "Mix", || {}),
        );
        bench.declined();
        let returns = Returns::of(&mut bench.net);
        bench.fire("Mix");
        returns.next();
        bench.hand.move_on(MINUTE);
        let (hand, moved) = (bench.hand.clone(), AtomicBool::new(false));
        bench.net.observe(move |event, _, _| {
            if matches!(event, Event::Landed { .. }) && !moved.swap(true, Ordering::SeqCst) {
                hand.move_on(MINUTE);
            }
        });
        bench.run(mode, limit, Some(nine() + MINUTE));
        assert_eq!(bench.ended(), (1, 0, 0), "{case}");
        assert_eq!(bench.net.now(), nine() + 2 * MINUTE, "{case}");
    }
}

/// The round that begins as the clock reads the instant is the last whatever
/// is in flight (`rules/time.md` 21): as the run lands `Prep`, which had
/// returned before it began, `Mix` moves the clock past the instant, and then
/// waits for `Work`'s second try, due before. A sequential run's own firing holds it, so
/// `Mix` is there in a net inside alone.
#[test]
fn the_last_round_launches_it_with_a_firing_in_flight() {
    for (mode, inside, case) in cases().filter(|case| case.0 == Mode::Concurrent || case.1) {
        let (begun, tried) = (Gate::new(), Gate::new());
        let hand: Arc<Mutex<Option<ManualTime>>> = Arc::default();
        let (moves, begins, waits) = (Arc::clone(&hand), begun.clone(), tried.clone());
        let mut bench = Bench::with(
            Making {
                inside,
                rate: 1.0,
                wait: MINUTE,
                ..Making::default()
            },
            |b| {
                doing(b, "Mix", move || {
                    begins.pass();
                    moves.lock().unwrap().as_ref().unwrap().move_on(2 * MINUTE);
                    waits.pass();
                });
                doing(b, "Prep", || {});
            },
        );
        *hand.lock().unwrap() = Some(bench.hand.clone());
        bench.declined();
        bench.fire("Mix");
        let returns = Returns::of(&mut bench.net);
        bench.fire("Prep");
        returns.next();
        bench.net.observe(move |event, _, _| {
            if matches!(event, Event::Landed { .. }) {
                begun.open();
            }
        });
        bench.does_on(2, move || tried.open());
        let summary = bench.run(mode, 0, Some(nine() + 3 * MINUTE / 2));
        assert_eq!(bench.ended(), (1, 0, 0), "{case}");
        assert_eq!(
            (summary.counts.landed, summary.waiting),
            (3, None),
            "{case}"
        );
    }
}

/// `Work` has two firings between tries, the one due a minute after the
/// other, which its second try moves the clock by.
#[test]
fn one_that_comes_due_while_another_try_runs_launches_too() {
    for (mode, inside, case) in cases() {
        let mut bench = Bench::new(Making {
            inside,
            inline: true,
            rate: 1.0,
            wait: 2 * MINUTE,
            jobs: 2,
            at_once: 2,
            ..Making::default()
        });
        bench.declined();
        bench.hand.move_on(MINUTE);
        bench.declined();
        bench.hand.move_on(MINUTE);
        bench.moves_on_at(2, MINUTE);
        bench.run(mode, 0, None);
        assert_eq!(bench.ended(), (2, 0, 0), "{case}");
    }
}

/// `Mix` is in flight as the run begins, and `Work`'s try comes due before it
/// returns: it launches then, whoever is in flight.
#[test]
fn one_that_comes_due_while_a_firing_is_in_flight_launches_then() {
    for (mode, inside, case) in cases() {
        let gate = Gate::new();
        let held = gate.clone();
        let mut bench = Bench::with(
            Making {
                inside,
                rate: 1.0,
                wait: MINUTE,
                ..Making::default()
            },
            |b| doing(b, "Mix", move || held.pass()),
        );
        bench.declined();
        bench.fire("Mix");
        gate.arrivals(1);
        let opens = gate.clone();
        bench.does_on(2, move || opens.open());
        let hand = bench.hand.clone();
        let mover = std::thread::spawn(move || {
            hand.move_on(MINUTE);
        });
        bench.run(mode, 0, None);
        mover.join().unwrap();
        assert_eq!(bench.ended(), (1, 0, 0), "{case}");
    }
}

/// The third try moves the clock to the instant, by which `Ring` was due.
#[test]
fn one_that_ends_at_its_instant_names_what_was_due_by_then() {
    for (mode, inside, case) in cases() {
        let mut bench = Bench::with(
            Making {
                lands_on: 3,
                inside,
                rate: 1.0,
                ..Making::default()
            },
            |b| {
                let bells = b.place::<u32>("Bells");
                b.seed(bells, [1]);
                let take = (TakeArc::new(bells).named("x"),);
                b.transition("Ring", take, (), |_: Lent<u32>| {})
                    .timing(Timing::after(MINUTE));
            },
        );
        bench.moves_on_at(3, MINUTE);
        let summary = bench.run(mode, 1, Some(nine() + MINUTE));
        assert_eq!(bench.ended(), (1, 0, 0), "{case}");
        let Some(Waiting::Clock(clock)) = summary.waiting else {
            panic!("{case}: {:?}", summary.waiting);
        };
        let named = (clock.name.as_str(), clock.at);
        assert_eq!(named, ("Ring", nine() + MINUTE), "{case}");
    }
}

/// `Mix`, the one firing the run may launch, moves the clock past the minute
/// at which `Work`'s next try is due, and past the instant: it held the run
/// meanwhile, so there is no last round, and the try is named and does not
/// launch (`rules/time.md` 21). A concurrent run makes its last round as the
/// clock moves, whether `Mix` has returned by then or not, so it is not asked.
#[test]
fn a_firing_that_holds_the_run_past_its_instant_leaves_no_last_round() {
    for inside in [false, true] {
        let hand: Arc<Mutex<Option<ManualTime>>> = Arc::default();
        let moves = Arc::clone(&hand);
        let mut bench = Bench::with(
            Making {
                inside,
                inline: true,
                rate: 1.0,
                wait: MINUTE,
                ..Making::default()
            },
            |b| {
                doing(b, "Mix", move || {
                    moves.lock().unwrap().as_ref().unwrap().move_on(2 * MINUTE);
                });
            },
        );
        *hand.lock().unwrap() = Some(bench.hand.clone());
        bench.declined();
        let summary = bench.run(Mode::Sequential, 1, Some(nine() + 3 * MINUTE / 2));
        assert_eq!(bench.ended(), (0, 1, 0), "inside {inside}");
        let Some(Waiting::Clock(clock)) = summary.waiting else {
            panic!("inside {inside}: {:?}", summary.waiting);
        };
        assert!(matches!(clock.what, DueKind::Try(_)), "inside {inside}");
        assert_eq!(clock.at, nine() + MINUTE, "inside {inside}");
    }
}
