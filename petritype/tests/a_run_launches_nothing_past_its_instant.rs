//! A run given an instant launches nothing once that instant has passed, a
//! due try included, and names what was due by then and did not launch, in
//! both modes (`rules/time.md` 21). `Mix` is in flight from nine until 15
//! seconds past; the instant is 10; `Bake` has been due since 5. The round
//! that begins as the clock reads the instant is the run's last, and
//! launches what was due by it; where a firing held the run past it there is
//! no such round. No test sleeps or polls: the clock reads a source moved by
//! hand, by the functions and guards the run calls, and a function that must
//! still run waits at a gate.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode, RunSummary};
use petritype::{
    Clock, DueKind, Event, ExternalState, Firing, Guard, InhibitorArc, Lent, Loan, ManualTime, Net,
    NetBuilder, Outcome, TakeArc, Timing, TransitionBuilder, Waiting,
};

use crate::support;
use support::executors::{Pool, Signal};
use support::gate::{Gate, Returns, patiently};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + secs(1_797_066_000)
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// Moves `hand` on to `seconds` past nine, if it reads earlier.
fn move_to(hand: &ManualTime, seconds: u64) {
    if let Ok(left) = (nine() + secs(seconds)).duration_since(hand.time_of_day()) {
        hand.move_on(left);
    }
}

/// `name`, which takes the one token of its own place, `act` its function.
fn doing<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    act: impl Fn() -> std::io::Result<()> + Send + Sync + 'static,
) -> TransitionBuilder<'b> {
    let from = b.place::<u32>(format!("In {name}"));
    b.seed(from, [1]);
    b.transition(
        name,
        (TakeArc::new(from).named("x"),),
        (),
        move |_: Lent<u32>| act(),
    )
}

fn nothing() -> std::io::Result<()> {
    Ok(())
}

/// `name`, inline, due `seconds` past nine.
fn timed(b: &mut NetBuilder, name: &str, seconds: u64) {
    doing(b, name, nothing)
        .inline()
        .timing(Timing::after(secs(seconds)));
}

/// `name`, on a thread, due `seconds` past nine.
fn timed_on_a_thread(b: &mut NetBuilder, name: &str, seconds: u64) {
    doing(b, name, nothing).timing(Timing::after(secs(seconds)));
}

/// `name`, of two tries, whose first declines and whose next is due `wait`
/// seconds on, its second doing `then`.
fn tried<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    wait: u64,
    then: impl Fn() + Send + Sync + 'static,
) -> TransitionBuilder<'b> {
    let calls = AtomicUsize::new(0);
    let mut built = doing(b, name, move || {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(std::io::Error::other("declined"));
        }
        then();
        Ok(())
    });
    built
        .tries(2)
        .wait_between_tries(Timing::after(secs(wait)))
        .real_time_limit(secs(600));
    built
}

/// `Mix`, whose function takes until 15 seconds past nine.
fn mix(b: &mut NetBuilder, hand: &ManualTime) {
    let moves = hand.clone();
    doing(b, "Mix", move || {
        move_to(&moves, 15);
        nothing()
    })
    .real_time_limit(secs(600));
}

/// `Mix`, whose function moves the time to `at` seconds past nine and waits
/// at `gate`.
fn mix_waiting(b: &mut NetBuilder, hand: &ManualTime, at: u64, gate: &Gate) {
    let (moves, held) = (hand.clone(), gate.clone());
    doing(b, "Mix", move || {
        move_to(&moves, at);
        held.pass();
        nothing()
    })
    .real_time_limit(secs(600));
}

/// `Look`, whose guard, asked in each round that chooses, always says no,
/// and does `then` the first time.
fn looks(b: &mut NetBuilder, then: impl Fn() + Send + Sync + 'static) {
    let looked = AtomicUsize::new(0);
    doing(b, "Look", nothing)
        .inline()
        .guard(Guard::function("clear", ("x",), move |_: &u32| {
            if looked.fetch_add(1, Ordering::SeqCst) == 0 {
                then();
            }
            false
        }))
        .reads_external_state(ExternalState::new().what("the sky"));
}

/// The net `make` declares, going by a clock that moves with `hand`, or a
/// net with that as its subnet `Shop`.
fn built(hand: &ManualTime, inside: bool, make: impl FnOnce(&mut NetBuilder)) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    if inside {
        let mut shop = NetBuilder::new();
        shop.exposed();
        make(&mut shop);
        b.subnet_place("Shop", shop.build().unwrap());
    } else {
        make(&mut b);
    }
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    b.build().unwrap()
}

/// What launches in `net`, and in the nets inside it, from now on, each
/// later try with a mark.
fn launches(net: &mut Net) -> Arc<Mutex<Vec<String>>> {
    let told = Arc::new(Mutex::new(Vec::new()));
    let tells = Arc::clone(&told);
    net.observe(move |event, _, net| {
        let said = match event {
            Event::Launched { transition, .. } => (transition, ""),
            Event::TryLaunched { transition, .. } => (transition, " again"),
            _ => return,
        };
        let name = net
            .transitions()
            .find(|(id, _)| id == said.0)
            .map(|(_, info)| info.name.to_owned());
        tells
            .lock()
            .unwrap()
            .push(format!("{}{}", name.unwrap_or_default(), said.1));
    });
    told
}

/// `name` fired by the program, left between its tries.
fn declined(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).unwrap();
    let returns = Returns::of(net);
    let firing: Firing = net.fire(transition).unwrap().expect("named");
    if !firing.is_between_tries() {
        returns.next();
        net.catch_up().unwrap();
    }
    assert!(firing.is_between_tries());
}

fn until_ten(threads: usize) -> (NonZeroUsize, Limits) {
    let limits = Limits {
        until: Some(nine() + secs(10)),
        ..Limits::default()
    };
    (NonZeroUsize::new(threads).unwrap(), limits)
}

/// A run of `net` in `mode` until 10 seconds past nine, `threads` its limit.
fn run(net: &mut Net, mode: Mode, threads: usize) -> RunSummary {
    let (threads, limits) = until_ten(threads);
    net.set_thread_limit(threads);
    patiently("the run", net, move |net| drivers::run(net, mode, limits)).unwrap()
}

/// Whether the run quiesced, and the transition and instant, in seconds past
/// nine, its clock names.
fn ended(summary: &RunSummary) -> (bool, Option<(String, u64)>) {
    let named = summary.waiting.as_ref().map(|waiting| {
        let Waiting::Clock(clock) = waiting else {
            panic!("{waiting:?}")
        };
        let at = clock.at.duration_since(nine()).unwrap().as_secs();
        (clock.name.clone(), at)
    });
    (summary.quiesced, named)
}

fn names(name: &str, at: u64) -> (bool, Option<(String, u64)>) {
    (false, Some((name.to_owned(), at)))
}

/// `Bake` and `Cake` wait for the one thread `Mix`, the run's own, has: the
/// run names `Bake`, due first, and launches neither, where it launched
/// `Bake`, late.
#[test]
fn a_run_whose_own_firing_passes_its_instant_names_what_was_due_and_launches_nothing() {
    for mode in MODES {
        for inside in [false, true] {
            let case = format!("{mode:?}, inside {inside}");
            let hand = ManualTime::new(nine());
            let mut net = built(&hand, inside, |b| {
                mix(b, &hand);
                timed_on_a_thread(b, "Bake", 5);
                timed_on_a_thread(b, "Cake", 6);
            });
            let told = launches(&mut net);
            let summary = run(&mut net, mode, 1);
            assert_eq!(*told.lock().unwrap(), ["Mix"], "{case}");
            assert_eq!(summary.counts.landed, 1, "{case}");
            assert_eq!(ended(&summary), names("Bake", 5), "{case}");
        }
    }
}

/// A concurrent run makes a round as the clock reads the instant, `Mix` in
/// flight, which launches `Tick`, due then. Nothing launches after it:
/// `Charge`'s try, due before, for which `Mix`'s landing gives a thread
/// back, is named, and `Late`, inline, due before that landing, is not.
#[test]
fn a_concurrent_run_launches_what_is_due_at_the_instant_with_a_firing_in_flight() {
    let (hand, gate) = (ManualTime::new(nine()), Gate::new());
    let mut net = built(&hand, false, |b| {
        mix_waiting(b, &hand, 10, &gate);
        tried(b, "Charge", 5, || {});
        let (moves, opens) = (hand.clone(), gate.clone());
        doing(b, "Tick", move || {
            move_to(&moves, 15);
            opens.open();
            nothing()
        })
        .inline()
        .timing(Timing::after(secs(10)));
        timed(b, "Late", 12);
    });
    declined(&mut net, "Charge");
    let told = launches(&mut net);
    let summary = run(&mut net, Mode::Concurrent, 1);
    assert_eq!(*told.lock().unwrap(), ["Mix", "Tick"]);
    assert_eq!(ended(&summary), names("Charge", 5));
}

/// `Mix`, launched by the program, is in flight as the instant passes: the
/// time is moved there, and `Mix` let go, as the run's first round lands
/// `Brief`, of a net inside. The run launches nothing on the thread `Mix`
/// gives back, whether or not it returns in that same round; a concurrent
/// run looks at the instant meanwhile, so that there it is made to.
#[test]
fn a_run_past_its_instant_with_a_firing_of_the_program_in_flight_names_what_was_due() {
    let cases = [
        (Mode::Sequential, false),
        (Mode::Sequential, true),
        (Mode::Concurrent, true),
    ];
    for (mode, in_the_round) in cases {
        let case = format!("{mode:?}, returned in the round {in_the_round}");
        let (hand, gate) = (ManualTime::new(nine()), Gate::new());
        let mut shed = NetBuilder::new();
        shed.exposed();
        doing(&mut shed, "Brief", nothing);
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let place = b.subnet_place("Shed", shed.build().unwrap());
        mix_waiting(&mut b, &hand, 0, &gate);
        timed_on_a_thread(&mut b, "Bake", 5);
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let mix = net.transition_named("Mix").unwrap();
        let mixing = net.fire(mix).unwrap().expect("named");
        net.subnet_scope(place.id(), |shed| shed.fire(None).unwrap())
            .unwrap()
            .expect("Brief");
        returns.next();
        let told = launches(&mut net);
        let returns = Mutex::new(returns);
        net.observe(move |event, way, _| {
            if !way.is_empty() && matches!(event, Event::Landed { .. }) {
                move_to(&hand, 15);
                gate.open();
                if in_the_round {
                    returns.lock().unwrap().next();
                }
            }
        });
        let summary = run(&mut net, mode, 1);
        assert!(mixing.outcome().is_some_and(Outcome::landed), "{case}");
        assert_eq!(told.lock().unwrap().len(), 0, "{case}: {told:?}");
        assert_eq!(ended(&summary), names("Bake", 5), "{case}");
    }
}

/// The run's limit on launches is spent on `Mix`: it names `Bake` all the
/// same. A run that ends at its limit before its instant names nothing.
#[test]
fn a_run_past_its_instant_names_what_was_due_though_its_limit_on_launches_is_spent() {
    for mode in MODES {
        for (takes, expected) in [(15, names("Bake", 5)), (8, (false, None))] {
            let hand = ManualTime::new(nine());
            let mut net = built(&hand, false, |b| {
                mix_waiting(b, &hand, takes, &Gate::opened());
                timed_on_a_thread(b, "Bake", 5);
            });
            let (_, limits) = until_ten(1);
            net.set_thread_limit(NonZeroUsize::MIN);
            let limits = Limits {
                stop_after_n_firings: Some(1),
                ..limits
            };
            let summary = patiently("the run", &mut net, move |net| {
                drivers::run(net, mode, limits)
            })
            .unwrap();
            assert_eq!(summary.counts.launched, 1, "{mode:?}, {takes}");
            assert_eq!(ended(&summary), expected, "{mode:?}, {takes}");
        }
    }
}

/// What is due as a run whose limit is spent lands what is in flight.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Due {
    /// `Bake`, at 5.
    Timed,
    /// `Charge`'s second try, at 5.
    Try,
    /// `Late`, at 12, past the instant.
    Later,
    Nothing,
}

/// So does one whose limit is spent on `Tick`, at nine, before its instant,
/// and which lands `Mix`, of a net no run fires in, once that has passed; a
/// try as a timed transition, in both modes: `Tick` holds the run until `Mix`
/// has returned, so that it makes no last round. It names nothing where nothing
/// was due by the instant, nor where `Mix` lands before it: `Charge`'s try,
/// due then, launches, no launch of a new firing.
#[test]
fn a_run_whose_limit_is_spent_names_what_came_due_as_it_landed_what_was_in_flight() {
    for mode in MODES {
        for lands in [15, 8] {
            for due in [Due::Timed, Due::Try, Due::Later, Due::Nothing] {
                let case = format!("{mode:?}, Mix lands at {lands}, {due:?}");
                let (hand, gate) = (ManualTime::new(nine()), Gate::new());
                let mut lot = NetBuilder::new();
                lot.exposed();
                let (moves, held) = (hand.clone(), gate.clone());
                doing(&mut lot, "Mix", move || {
                    held.pass();
                    move_to(&moves, lands);
                    nothing()
                })
                .real_time_limit(secs(600));
                let mut b = NetBuilder::new();
                b.exposed();
                b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
                let place = b.subnet_place("Lot", lot.build().unwrap());
                b.autonomous(place, false);
                let returns: Arc<Mutex<Option<Returns>>> = Arc::default();
                let hears = Arc::clone(&returns);
                doing(&mut b, "Tick", move || {
                    gate.open();
                    hears.lock().unwrap().as_ref().unwrap().next();
                    nothing()
                })
                .inline();
                match due {
                    Due::Timed => timed(&mut b, "Bake", 5),
                    Due::Try => {
                        tried(&mut b, "Charge", 5, || {}).inline();
                    }
                    Due::Later => timed(&mut b, "Late", 12),
                    Due::Nothing => {}
                }
                let mut net = b.build().unwrap();
                if due == Due::Try {
                    declined(&mut net, "Charge");
                }
                net.subnet_scope(place.id(), |lot| lot.fire(None).unwrap())
                    .unwrap()
                    .expect("Mix");
                *returns.lock().unwrap() = Some(Returns::of(&mut net));
                let (_, limits) = until_ten(1);
                let limits = Limits {
                    stop_after_n_firings: Some(1),
                    ..limits
                };
                let summary = patiently("the run", &mut net, move |net| {
                    drivers::run(net, mode, limits)
                })
                .unwrap();
                assert_eq!(summary.counts.launched, 1, "{case}");
                let tried_too = u64::from(lands == 8 && due == Due::Try);
                assert_eq!(summary.counts.landed, 2 + tried_too, "{case}");
                let expected = match due {
                    Due::Timed if lands == 15 => names("Bake", 5),
                    Due::Try if lands == 15 => names("Charge", 5),
                    _ => (false, None),
                };
                assert_eq!(ended(&summary), expected, "{case}");
            }
        }
    }
}

/// `Charge`'s second try, due 5 or 12 seconds past nine, does not launch once
/// the instant has passed, a thread free for it or not, and is named where
/// it was due by then.
#[test]
fn a_due_try_does_not_launch_past_the_instant_and_is_named_where_it_was_due_by_then() {
    for mode in MODES {
        for (due, threads) in [(5, 1), (12, 1), (12, 2)] {
            let case = format!("{mode:?}, due {due}, {threads} threads");
            let hand = ManualTime::new(nine());
            let mut net = built(&hand, false, |b| {
                mix(b, &hand);
                tried(b, "Charge", due, || {});
            });
            declined(&mut net, "Charge");
            let told = launches(&mut net);
            let summary = run(&mut net, mode, threads);
            assert_eq!(*told.lock().unwrap(), ["Mix"], "{case}");
            assert_eq!(net.in_flight_summary().between_tries, 1, "{case}");
            if due == 5 {
                assert_eq!(ended(&summary), names("Charge", 5), "{case}");
                let Some(Waiting::Clock(clock)) = &summary.waiting else {
                    unreachable!()
                };
                assert!(matches!(clock.what, DueKind::Try(_)), "{case}");
            } else {
                assert_eq!(ended(&summary), (false, None), "{case}");
            }
        }
    }
}

/// `Mix`, inline, takes until 15: `Note`, offered in the step it launches in,
/// does not follow it, and `Bake`, inline too, is named.
#[test]
fn an_inline_firing_that_passes_the_instant_is_the_last_of_its_round() {
    for mode in MODES {
        for inside in [false, true] {
            let case = format!("{mode:?}, inside {inside}");
            let hand = ManualTime::new(nine());
            let mut net = built(&hand, inside, |b| {
                let moves = hand.clone();
                doing(b, "Mix", move || {
                    move_to(&moves, 15);
                    nothing()
                })
                .inline()
                .real_time_limit(secs(600));
                doing(b, "Note", nothing).inline();
                timed(b, "Bake", 5);
            });
            let told = launches(&mut net);
            let summary = run(&mut net, mode, 16);
            assert_eq!(*told.lock().unwrap(), ["Mix"], "{case}");
            assert_eq!(ended(&summary), names("Bake", 5), "{case}");
        }
    }
}

/// `Mix`, inline, takes until 15 and fails, its next try due at once, past
/// the instant: the run neither launches nor names it.
#[test]
fn an_inline_firing_that_fails_past_the_instant_is_not_tried_again_by_the_run() {
    for mode in MODES {
        for inside in [false, true] {
            let case = format!("{mode:?}, inside {inside}");
            let hand = ManualTime::new(nine());
            let mut net = built(&hand, inside, |b| {
                let moves = hand.clone();
                doing(b, "Mix", move || {
                    move_to(&moves, 15);
                    Err(std::io::Error::other("declined"))
                })
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(Duration::ZERO))
                .real_time_limit(secs(600));
            });
            let told = launches(&mut net);
            let summary = run(&mut net, mode, 16);
            assert_eq!(*told.lock().unwrap(), ["Mix"], "{case}");
            assert_eq!(ended(&summary), (false, None), "{case}");
            assert_eq!(net.in_flight_summary().between_tries, 1, "{case}");
        }
    }
}

/// `Charge`'s second try, inline, due at 5, takes until 15: `Later`'s, due at
/// 6, and `Bake`, due at 7, wait for the next run. The clock reads 8 as the
/// run's first round begins.
#[test]
fn an_inline_try_that_passes_the_instant_is_the_last_thing_the_run_launches() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let mut net = built(&hand, false, |b| {
            let moves = hand.clone();
            tried(b, "Charge", 5, move || move_to(&moves, 15)).inline();
            tried(b, "Later", 6, || {}).inline();
            timed(b, "Bake", 7);
        });
        declined(&mut net, "Charge");
        declined(&mut net, "Later");
        hand.move_on(secs(8));
        let told = launches(&mut net);
        let summary = run(&mut net, mode, 16);
        assert_eq!(*told.lock().unwrap(), ["Charge again"], "{mode:?}");
        assert_eq!(ended(&summary), names("Later", 6), "{mode:?}");
    }
}

/// With nothing in flight as the clock goes from before the instant to 15
/// seconds past nine, the round the run wakes for is its last. It launches
/// what was due by the instant, `Bake`, and `Charge`'s try, and nothing that
/// came due after it: neither `Late`, which would outrank `Bake`, nor
/// `Later`'s try, nor does it name them.
#[test]
fn the_last_round_launches_only_what_was_due_by_the_instant() {
    for mode in MODES {
        for inside in [false, true] {
            for late in [false, true] {
                let case = format!("{mode:?}, inside {inside}, late {late}");
                let hand = ManualTime::new(nine());
                let mut net = built(&hand, inside, |b| {
                    timed(b, "Bake", 10);
                    if late {
                        doing(b, "Late", nothing)
                            .inline()
                            .timing(Timing::after(secs(12)))
                            .priority(petritype::Priority::number(1.0));
                    }
                    let moves = hand.clone();
                    looks(b, move || move_to(&moves, 15));
                });
                let told = launches(&mut net);
                let summary = run(&mut net, mode, 16);
                assert_eq!(*told.lock().unwrap(), ["Bake"], "{case}");
                assert_eq!(ended(&summary), (!late, None), "{case}");
            }
        }
    }
}

/// The last round goes as any: a concurrent one launches both `Bake` and
/// `Cake`, due by the instant, though `Bake`, inline, takes longer still;
/// a sequential one makes one firing, and names the other.
#[test]
fn the_last_round_launches_all_that_a_round_launches() {
    for (mode, expected, left) in [
        (Mode::Sequential, &["Bake"][..], names("Cake", 6)),
        (Mode::Concurrent, &["Bake", "Cake"], (true, None)),
    ] {
        let hand = ManualTime::new(nine());
        let mut net = built(&hand, false, |b| {
            let moves = hand.clone();
            doing(b, "Bake", move || {
                move_to(&moves, 20);
                nothing()
            })
            .inline()
            .timing(Timing::after(secs(5)));
            timed(b, "Cake", 6);
            let moves = hand.clone();
            looks(b, move || move_to(&moves, 15));
        });
        let told = launches(&mut net);
        let summary = run(&mut net, mode, 16);
        assert_eq!(*told.lock().unwrap(), expected, "{mode:?}");
        assert_eq!(ended(&summary), left, "{mode:?}");
    }
}

/// `Mix`, async, never returns: its real-time limit of 12 seconds, passed as
/// the time goes to 15, ends it, which switches it off and ends no run, and
/// nothing of it runs on. It held a sequential run past its instant all the
/// same, whether the run's fire launched it or a round its second try:
/// `Bake` is left.
#[test]
fn a_firing_that_runs_out_of_its_limit_past_the_instant_held_the_run() {
    for tries in [1, 2] {
        let hand = ManualTime::new(nine());
        let (pool, never) = (Pool::new(1), Signal::new());
        let mut net = built(&hand, false, |b| {
            let jobs = b.place::<u32>("Jobs");
            b.seed(jobs, [1]);
            let (waits, moves, calls) = (never.clone(), hand.clone(), AtomicUsize::new(1));
            let mut mix = b.transition_async(
                "Mix",
                (TakeArc::new(jobs).named("job"),),
                (),
                move |_: Loan<u32>| {
                    let last = calls.fetch_add(1, Ordering::SeqCst) == tries;
                    let (waits, moves) = (waits.clone(), moves.clone());
                    async move {
                        if !last {
                            return Err(std::io::Error::other("declined"));
                        }
                        move_to(&moves, 15);
                        waits.wait().await;
                        Ok(())
                    }
                },
            );
            mix.real_time_limit(secs(12)).switched_off_when_failed(true);
            if tries == 2 {
                mix.tries(2).wait_between_tries(Timing::after(secs(2)));
            }
            timed(b, "Bake", 5);
        });
        net.set_spawner(pool.spawner()).unwrap();
        if tries == 2 {
            declined(&mut net, "Mix");
            hand.move_on(secs(2));
        }
        let summary = run(&mut net, Mode::Sequential, 16);
        assert_eq!(summary.counts.failed, 1, "{tries}");
        assert_eq!(ended(&summary), names("Bake", 5), "{tries}");
    }
}

/// The same of tries: `Charge`'s, due at 10, launches in the last round, and
/// `Later`'s, due at 12, does not.
#[test]
fn the_last_round_launches_only_a_try_that_was_due_by_the_instant() {
    for mode in MODES {
        for passive in [false, true] {
            let case = format!("{mode:?}, passive {passive}");
            let hand = ManualTime::new(nine());
            let mut till = NetBuilder::new();
            till.exposed();
            tried(&mut till, "Charge", 10, || {}).inline();
            tried(&mut till, "Later", 12, || {}).inline();
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
            let place = b.subnet_place("Till", till.build().unwrap());
            if passive {
                b.autonomous(place, false);
            }
            let moves = hand.clone();
            looks(&mut b, move || move_to(&moves, 15));
            let mut net = b.build().unwrap();
            for name in ["Charge", "Later"] {
                net.subnet_scope(place.id(), |till| declined(till, name))
                    .unwrap();
            }
            let told = launches(&mut net);
            let summary = run(&mut net, mode, 16);
            assert_eq!(*told.lock().unwrap(), ["Charge again"], "{case}");
            assert_eq!(ended(&summary), (false, None), "{case}");
        }
    }
}

/// `Mix`, of the subnet `Shed`, launched by the program, returns once the
/// clock is past the instant, before the run's next round begins: what was
/// in flight as the instant passed leaves the run no last round, a thread
/// free or not.
#[test]
fn a_function_that_returned_past_the_instant_leaves_the_run_no_last_round() {
    for mode in MODES {
        let (hand, gate) = (ManualTime::new(nine()), Gate::new());
        let mut shed = NetBuilder::new();
        shed.exposed();
        mix_waiting(&mut shed, &hand, 0, &gate);
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let place = b.subnet_place("Shed", shed.build().unwrap());
        timed(&mut b, "Bake", 5);
        let returned: Arc<Mutex<Option<Returns>>> = Arc::default();
        let (moves, opens, heard) = (hand.clone(), gate.clone(), Arc::clone(&returned));
        looks(&mut b, move || {
            move_to(&moves, 15);
            opens.open();
            let heard = heard.lock().unwrap();
            heard.as_ref().expect("set before the run").next();
        });
        let mut net = b.build().unwrap();
        *returned.lock().unwrap() = Some(Returns::of(&mut net));
        net.subnet_scope(place.id(), |shed| {
            let mix = shed.transition_named("Mix").unwrap();
            shed.fire(mix).unwrap().expect("named");
        })
        .unwrap();
        gate.arrivals(1);
        let told = launches(&mut net);
        let summary = run(&mut net, mode, 16);
        assert_eq!(told.lock().unwrap().len(), 0, "{mode:?}: {told:?}");
        assert_eq!(summary.counts.landed, 1, "{mode:?}");
        assert_eq!(ended(&summary), names("Bake", 5), "{mode:?}");
    }
}

/// `Look`, in the passive net, was to be asked again at 4, before `Bake`
/// came due: a recheck launches nothing, and the run names `Bake`.
#[test]
fn a_recheck_that_passed_meanwhile_does_not_stand_in_for_what_was_due() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let mut lot = NetBuilder::new();
        lot.exposed();
        doing(&mut lot, "Look", nothing)
            .inline()
            .guard(Guard::function("clear", ("x",), |_: &u32| false))
            .reads_external_state(ExternalState::new().recheck_every(secs(4)));
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let place = b.subnet_place("Lot", lot.build().unwrap());
        b.autonomous(place, false);
        mix(&mut b, &hand);
        timed_on_a_thread(&mut b, "Bake", 5);
        let mut net = b.build().unwrap();
        // Asks `Look`, whose answer holds until 4.
        assert_eq!(
            net.subnet_scope(place.id(), |lot| lot.fire(None).unwrap())
                .unwrap(),
            None
        );
        let summary = run(&mut net, mode, 1);
        assert_eq!(ended(&summary), names("Bake", 5), "{mode:?}");
    }
}

/// Between its tries a firing holds a sequential run no more than one
/// reserved does (`rules/firing.md` 26): `Bake`, due before `Charge`'s next
/// try, launches when it is due. The run waited through the tries. Given an
/// instant before that try is due, it ends there, the try not launched.
#[test]
fn a_firing_between_tries_does_not_hold_a_sequential_run() {
    for (wait, expected) in [
        (3, &["Charge", "Bake", "Charge again"][..]),
        (60, &["Charge", "Bake"]),
    ] {
        let hand = ManualTime::new(nine());
        let mut net = built(&hand, false, |b| {
            let (moves, calls) = (hand.clone(), AtomicUsize::new(0));
            doing(b, "Charge", move || {
                let call = calls.fetch_add(1, Ordering::SeqCst);
                move_to(&moves, 5);
                if call == 0 {
                    return Err(std::io::Error::other("declined"));
                }
                Ok(())
            })
            .tries(2)
            .wait_between_tries(Timing::after(secs(wait)))
            .real_time_limit(secs(600));
            let moves = hand.clone();
            doing(b, "Bake", move || {
                move_to(&moves, 10);
                nothing()
            })
            .inline()
            .timing(Timing::after(secs(5)));
        });
        let told = launches(&mut net);
        let summary = run(&mut net, Mode::Sequential, 16);
        assert_eq!(*told.lock().unwrap(), expected);
        let next = (wait == 60).then(|| ("Charge".to_owned(), 65));
        assert_eq!(ended(&summary), (next.is_none(), next));
    }
}

/// Where the net with what is due is, for a last round that begins late.
#[derive(Debug, Clone, Copy, PartialEq)]
enum At {
    TheNetRun,
    /// A subnet, whose turn comes before the net run's.
    InsideFirst,
    /// A subnet, whose turn comes after it.
    InsideLast,
}

const WHERE: [At; 3] = [At::TheNetRun, At::InsideFirst, At::InsideLast];

/// The net `make` declares, or one with that as its subnet, as `at` says; the
/// clock goes from nine to 15 seconds past as its first round looks, nothing in
/// flight, so that the next is its last and begins late.
fn slept_past(hand: &ManualTime, at: At, make: impl FnOnce(&mut NetBuilder)) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    if at != At::TheNetRun {
        let mut shop = NetBuilder::new();
        shop.exposed();
        make(&mut shop);
        b.subnet_place("Shop", shop.build().unwrap());
    } else {
        make(&mut b);
    }
    let moves = hand.clone();
    looks(&mut b, move || move_to(&moves, 15));
    let mut net = b.build().unwrap();
    if at == At::InsideFirst {
        net.had_its_turn();
    }
    net
}

/// What came due at 11 or 12 waits for the next run, and is not named,
/// inline or on a thread, here or in a subnet, and with nothing due by the
/// instant either.
#[test]
fn a_late_last_round_leaves_what_came_due_after_the_instant_and_does_not_name_it() {
    for mode in MODES {
        for at in WHERE {
            for inline in [false, true] {
                for (due, launched) in [
                    (&[("Bake", 12)][..], &[][..]),
                    (&[("Bake", 5), ("Cake", 12)], &["Bake"]),
                    (&[("Cake", 11), ("Bake", 10)], &["Bake"]),
                ] {
                    let case = format!("{mode:?}, {at:?}, inline {inline}, {due:?}");
                    let hand = ManualTime::new(nine());
                    let mut net = slept_past(&hand, at, |b| {
                        for &(name, seconds) in due {
                            if inline {
                                timed(b, name, seconds);
                            } else {
                                timed_on_a_thread(b, name, seconds);
                            }
                        }
                    });
                    let told = launches(&mut net);
                    let summary = run(&mut net, mode, 16);
                    assert_eq!(*told.lock().unwrap(), launched, "{case}");
                    assert_eq!(ended(&summary), (false, None), "{case}");
                }
            }
        }
    }
}

/// A concurrent round goes by steps: `Tick`, due at 5, fires in the first
/// and takes what held `Bake` back, due at once then, as the clock reads
/// 15: after the instant.
#[test]
fn a_later_step_of_a_late_last_round_launches_nothing_due_after_the_instant() {
    let hand = ManualTime::new(nine());
    let mut net = slept_past(&hand, At::TheNetRun, |b| {
        let shut = b.place::<u32>("Shut");
        let tray = b.place::<u32>("Tray");
        b.seed(shut, [1]);
        b.seed(tray, [1]);
        b.transition(
            "Tick",
            (TakeArc::new(shut).named("shut"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .timing(Timing::after(secs(5)));
        b.transition(
            "Bake",
            (TakeArc::new(tray).named("x"),),
            (),
            |_: Lent<u32>| {},
        )
        .inhibitor(InhibitorArc::new(shut).named("shut"))
        .inline()
        .timing(Timing::after(secs(0)));
    });
    let told = launches(&mut net);
    let summary = run(&mut net, Mode::Concurrent, 16);
    assert_eq!(*told.lock().unwrap(), ["Tick"]);
    assert_eq!(ended(&summary), (false, None));
}

/// `Charge`'s second try, due at 5 or 10, launches in the late last round;
/// one due at 12 stays between tries. Where it fails there, its next, due at
/// once, is due at 15, after the instant, and is neither launched nor named.
#[test]
fn a_late_last_round_launches_a_try_only_where_it_was_due_by_the_instant() {
    for mode in MODES {
        for at in WHERE {
            for due in [5, 10, 12] {
                for fails in [false, true] {
                    let case = format!("{mode:?}, {at:?}, due {due}, fails {fails}");
                    let hand = ManualTime::new(nine());
                    let mut net = slept_past(&hand, at, |b| {
                        let calls = AtomicUsize::new(0);
                        doing(b, "Charge", move || {
                            if fails || calls.fetch_add(1, Ordering::SeqCst) == 0 {
                                return Err(std::io::Error::other("declined"));
                            }
                            Ok(())
                        })
                        .inline()
                        .tries(4)
                        .wait_between_tries(Timing::wait_function(
                            "pause",
                            (),
                            move |start: SystemTime, number: u32| {
                                start.checked_add(secs(if number == 1 { due } else { 0 }))
                            },
                        ))
                        .real_time_limit(secs(600));
                    });
                    match net.place_named("Shop") {
                        Some(shop) => net
                            .subnet_scope(shop, |shop| declined(shop, "Charge"))
                            .unwrap(),
                        None => declined(&mut net, "Charge"),
                    }
                    let told = launches(&mut net);
                    let summary = run(&mut net, mode, 16);
                    let launched = due <= 10;
                    let expected = if launched { &["Charge again"][..] } else { &[] };
                    assert_eq!(*told.lock().unwrap(), expected, "{case}");
                    let quiesced = launched && !fails;
                    assert_eq!(ended(&summary), (quiesced, None), "{case}");
                }
            }
        }
    }
}

/// The late last round goes as any: `Charge`'s try, due at 5, takes longer
/// still, and `Later`'s, due at 6, and `Bake`, due at 7, launch after it.
#[test]
fn a_try_that_takes_long_in_the_last_round_keeps_nothing_due_by_the_instant_from_it() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let mut net = slept_past(&hand, At::TheNetRun, |b| {
            let moves = hand.clone();
            tried(b, "Charge", 5, move || move_to(&moves, 20)).inline();
            tried(b, "Later", 6, || {}).inline();
            timed(b, "Bake", 7);
        });
        declined(&mut net, "Charge");
        declined(&mut net, "Later");
        let told = launches(&mut net);
        let summary = run(&mut net, mode, 16);
        assert_eq!(
            *told.lock().unwrap(),
            ["Charge again", "Later again", "Bake"],
            "{mode:?}"
        );
        assert_eq!(ended(&summary), (true, None), "{mode:?}");
    }
}
