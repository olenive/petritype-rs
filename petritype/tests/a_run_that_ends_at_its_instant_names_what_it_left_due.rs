//! A run on a clock that moves, given an instant to run until, ends there
//! though a function abandoned in its tree holds up every launch, waiting
//! for no return, and names what was due by then and not launched
//! (`time.md` 20, 21; `firing.md` 19). No test sleeps or polls: the clock
//! reads a source moved by hand, and transition functions wait at gates.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode, RunSummary};
use petritype::{
    Clock, ClockWaiting, DueKind, Event, ExternalState, FailureKind, Guard, Lent, ManualTime, Net,
    NetBuilder, Outcome, Stepping, TakeArc, Timing, Waiting,
};

use crate::support;
use support::gate::{Gate, Returns, patiently};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + secs(1_797_066_000)
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// A clock at nine that runs at the speed of `hand`.
fn moving(hand: &ManualTime) -> Clock {
    Clock::simulated(nine()).rate(1.0).source(hand.clone())
}

/// What is due while `Work`'s abandoned function runs.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Due {
    /// `Charge`'s second try, on a thread, its first declined.
    Try,
    /// `Ring`, inline and timed.
    Timed,
    Nothing,
}

/// Where the net the test acts on is: the net run, the subnet of its place
/// `Till`, or the net of the one token of its passive place `Tills`, beside
/// `Hold`, which waits for its launch.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Where {
    Own,
    Subnet,
    Passive,
}

/// `Work`, on a thread, whose function waits at `gate` past its real-time
/// limit of 5 seconds, switched off when its firing fails; and `due`, due
/// 10 seconds after nine.
fn desk(gate: &Gate, due: Due) -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    match due {
        Due::Try => {
            let orders = b.place::<u32>("Orders");
            let paid = b.place::<u32>("Paid");
            b.seed(orders, [7]);
            let tried = AtomicBool::new(false);
            b.transition(
                "Charge",
                (TakeArc::new(orders).named("order"),),
                (paid.named("paid").passing_on("order"),),
                move |order: Lent<u32>| {
                    if tried.swap(true, Ordering::SeqCst) {
                        Ok((order.pass_on(),))
                    } else {
                        Err(std::io::Error::other("declined"))
                    }
                },
            )
            .tries(2)
            .wait_between_tries(Timing::after(secs(10)));
        }
        Due::Timed => {
            let bells = b.place::<u32>("Bells");
            let paid = b.place::<u32>("Paid");
            b.seed(bells, [7]);
            b.transition(
                "Ring",
                (TakeArc::new(bells).named("bell"),),
                (paid.named("paid").passing_on("bell"),),
                |bell: Lent<u32>| (bell.pass_on(),),
            )
            .inline()
            .timing(Timing::after(secs(10)));
        }
        Due::Nothing => {}
    }
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(jobs, [1]);
    let held = gate.clone();
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (done.named("done").passing_on("job"),),
        move |job: Lent<u32>| {
            held.pass();
            (job.pass_on(),)
        },
    )
    .real_time_limit(secs(5))
    .switched_off_when_failed(true);
    b
}

/// `Note`, inline, with a note to take, which launches wherever nothing
/// holds the net up.
fn noting(b: &mut NetBuilder) {
    let from = b.place::<u32>("Notes");
    let to = b.place::<u32>("Noted");
    b.seed(from, [1]);
    b.transition(
        "Note",
        (TakeArc::new(from).named("note"),),
        (to.named("noted").passing_on("note"),),
        |note: Lent<u32>| (note.pass_on(),),
    )
    .inline();
}

/// The net a run goes through, on `clock`: `inner` itself, or a net holding
/// it where `at` says.
fn placed(mut inner: NetBuilder, at: Where, clock: Clock) -> Net {
    if at == Where::Own {
        inner.clock(clock);
        return inner.build().unwrap();
    }
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(clock);
    if at == Where::Subnet {
        b.subnet_place("Till", inner.build().unwrap());
    } else {
        let tills = b.place_nested::<Net>("Tills");
        b.seed(tills, [inner.build().unwrap()]);
        b.stepping(tills, Stepping::Passive);
        let calls = b.place::<u32>("Calls");
        b.seed(calls, [1]);
        b.transition(
            "Hold",
            (TakeArc::new(calls).named("call"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .waits_for_launch();
    }
    b.build().unwrap()
}

/// `act` on the net `at` names, inside `net`.
fn inside<R>(net: &mut Net, at: Where, act: impl FnOnce(&mut Net) -> R) -> R {
    match at {
        Where::Own => act(net),
        Where::Subnet => {
            let till = net.place_named("Till").expect("a subnet place");
            net.subnet_scope(till, act).expect("the subnet")
        }
        Where::Passive => {
            let tills = net.place_named("Tills").expect("a passive place");
            let (token, _) = net.tokens(tills).next().expect("a net there");
            net.nested_scope(tills, token, |nets| act(&mut *nets[0].1))
                .expect("its net")
        }
    }
}

/// `Charge` left between tries, where `due` is its try, and `Work`,
/// launched after it, out of time at 6 seconds past nine: its function
/// abandoned, and running on at `gate`.
fn abandoned(net: &mut Net, at: Where, due: Due, hand: &ManualTime, gate: &Gate) {
    let returns = Returns::of(net);
    let named = |net: &mut Net, name: &str| {
        inside(net, at, |inner| {
            let transition = inner.transition_named(name).expect("a transition");
            inner.fire(transition).unwrap().expect("named")
        })
    };
    if due == Due::Try {
        let charge = named(net, "Charge");
        returns.next();
        drop(net.catch_up().unwrap());
        assert!(charge.is_between_tries());
    }
    let work = named(net, "Work");
    gate.arrivals(1);
    hand.move_on(secs(6));
    drop(net.catch_up().unwrap());
    let kind = work.outcome().and_then(Outcome::failure).map(|it| it.kind);
    assert_eq!(kind, Some(FailureKind::TimedOut));
    assert!(net.function_still_running().is_some());
}

/// A run of `net` in `mode` until `until` seconds past nine.
fn run_to(net: &mut Net, mode: Mode, until: u64) -> RunSummary {
    let limits = Limits {
        until: Some(nine() + secs(until)),
        ..Limits::default()
    };
    patiently("the run", net, move |net| drivers::run(net, mode, limits)).unwrap()
}

fn clock_of(waiting: Option<Waiting>) -> ClockWaiting {
    match waiting {
        Some(Waiting::Clock(clock)) => clock,
        other => panic!("waits for the clock, not {other:?}"),
    }
}

/// `Work`'s abandoned function holds up every launch in the tree, whether
/// or not it holds the only thread: the run ends at its instant, the
/// function running still, and names what has been due since 10 seconds
/// past nine. It ended as a limit ends it, naming nothing.
#[test]
fn a_run_an_abandoned_function_holds_up_ends_at_until_naming_what_is_due() {
    for mode in MODES {
        for at in [Where::Own, Where::Subnet] {
            for due in [Due::Try, Due::Timed] {
                for threads in [1, 4] {
                    let case = format!("{mode:?}, {at:?}, {due:?}, {threads}");
                    let (hand, gate) = (ManualTime::new(nine()), Gate::new());
                    let mut net = placed(desk(&gate, due), at, moving(&hand));
                    net.set_thread_limit(std::num::NonZeroUsize::new(threads).unwrap());
                    abandoned(&mut net, at, due, &hand, &gate);
                    hand.move_on(secs(4));

                    let summary = run_to(&mut net, mode, 10);
                    assert!(net.function_still_running().is_some(), "{case}");
                    assert!(!summary.quiesced, "{case}");
                    let clock = clock_of(summary.waiting);
                    assert_eq!(clock.at, nine() + secs(10), "{case}");
                    let (name, said) = match due {
                        Due::Try => {
                            assert!(matches!(clock.what, DueKind::Try(_)), "{case}");
                            let said =
                                "the next try of firing 1 of transition \"Charge\" has been due";
                            ("Charge", said)
                        }
                        _ => {
                            assert_eq!(clock.what, DueKind::Fire, "{case}");
                            ("Ring", "transition \"Ring\" has been due to fire")
                        }
                    };
                    assert_eq!(clock.name, name, "{case}");
                    let within = if at == Where::Own {
                        ""
                    } else {
                        " (in the net of the subnet place \"Till\")"
                    };
                    assert_eq!(
                        clock.words,
                        format!(
                            "waits for the clock: {said} since 2026-12-12T09:00:10.000Z{within}"
                        ),
                        "{case}"
                    );
                    let paid = inside(&mut net, at, |inner| {
                        inner.count(inner.place_named("Paid").unwrap())
                    });
                    assert_eq!(paid, 0, "{case}");
                    gate.open();
                }
            }
        }
    }
}

/// A try in the net of a passive place, held up by a function abandoned
/// there, is the clock beside the reservation the run names.
#[test]
fn a_try_held_up_in_a_passive_net_is_named_beside_a_reservation() {
    for mode in MODES {
        let (hand, gate) = (ManualTime::new(nine()), Gate::new());
        let mut net = placed(desk(&gate, Due::Try), Where::Passive, moving(&hand));
        let hold = net.transition_named("Hold").unwrap();
        assert!(net.fire(hold).unwrap().expect("named").is_reserved());
        abandoned(&mut net, Where::Passive, Due::Try, &hand, &gate);
        hand.move_on(secs(4));

        let summary = run_to(&mut net, mode, 10);
        let Some(Waiting::Launch(launch)) = summary.waiting else {
            panic!("{mode:?}: waits for a launch, not {:?}", summary.waiting);
        };
        assert_eq!(launch.transition, hold, "{mode:?}");
        let clock = launch.clock.expect("the try beside it");
        assert!(matches!(clock.what, DueKind::Try(_)), "{mode:?}");
        assert_eq!(
            (clock.name.as_str(), clock.at),
            ("Charge", nine() + secs(10)),
            "{mode:?}"
        );
        gate.open();
    }
}

/// A run that waits for an abandoned function's return wakes at its
/// instant. `Brief`'s function, abandoned too, has returned as the run
/// starts, short of its instant: its return is told in the run's first
/// round, and what hears it moves the source to the instant, before the
/// round takes what the source told it, so that nothing is left to wake
/// the run but its instant. It waited on for `Work`'s return. With nothing
/// due it ends as a limit ends it, since `Note` launches once the function
/// has returned.
#[test]
fn a_run_waiting_for_a_return_wakes_at_until() {
    for mode in MODES {
        for due in [Due::Nothing, Due::Try, Due::Timed] {
            let case = format!("{mode:?}, {due:?}");
            let (hand, gate, brief) = (ManualTime::new(nine()), Gate::new(), Gate::new());
            let mut b = desk(&gate, due);
            noting(&mut b);
            let quick = b.place::<u32>("Quick");
            b.seed(quick, [1]);
            let held = brief.clone();
            b.transition(
                "Brief",
                (TakeArc::new(quick).named("one"),),
                (),
                move |_: Lent<u32>| held.pass(),
            )
            .real_time_limit(secs(5))
            .switched_off_when_failed(true);
            let mut net = placed(b, Where::Own, moving(&hand));
            let one = net.transition_named("Brief").unwrap();
            net.fire(one).unwrap();
            // Begun before its limit passes: one never begun returns at
            // once, before the test listens for it.
            brief.arrivals(1);
            abandoned(&mut net, Where::Own, due, &hand, &gate);
            assert_eq!(net.abandoned().len(), 2, "{case}");

            let returns = Returns::of(&mut net);
            brief.open();
            returns.next();
            let source = hand.clone();
            net.observe(move |event, _, _| {
                if matches!(event, Event::FunctionReturned { .. }) {
                    source.move_on(secs(9));
                }
            });
            let summary = run_to(&mut net, mode, 15);
            assert_eq!(net.abandoned().len(), 1, "{case}: Work's runs on");
            assert_eq!(net.now(), nine() + secs(15), "{case}");
            assert!(!summary.quiesced, "{case}");
            assert_eq!(net.count(net.place_named("Noted").unwrap()), 0, "{case}");
            if due == Due::Nothing {
                assert_eq!(summary.waiting, None, "{case}");
            } else {
                assert_eq!(
                    clock_of(summary.waiting).at,
                    nine() + secs(10),
                    "{case}: due since then"
                );
            }
            gate.open();
        }
    }
}

/// On a clock that stands still nothing brings the instant: the run waits
/// for the return, then goes on to the try and to its instant.
#[test]
fn on_a_clock_that_stands_still_a_run_waits_for_the_return() {
    for mode in MODES {
        let (hand, gate) = (ManualTime::new(nine()), Gate::new());
        let clock = Clock::simulated(nine()).source(hand.clone());
        let mut net = placed(desk(&gate, Due::Try), Where::Own, clock);
        abandoned(&mut net, Where::Own, Due::Try, &hand, &gate);
        let opener = std::thread::spawn(move || gate.open());
        let summary = run_to(&mut net, mode, 10);
        opener.join().unwrap();
        assert!(net.abandoned().is_empty(), "{mode:?}: its return told");
        assert_eq!(net.now(), nine() + secs(10), "{mode:?}");
        assert_eq!(net.count(net.place_named("Paid").unwrap()), 1, "{mode:?}");
        assert!(summary.quiesced, "{mode:?}: {:?}", summary.waiting);
    }
}

/// One that has returned, its return not told yet, holds nothing up: a
/// round more tells it first, and then launches the try, which is left due
/// all the same.
#[test]
fn an_abandoned_function_that_has_returned_holds_nothing_up() {
    let (hand, gate) = (ManualTime::new(nine()), Gate::new());
    let mut net = placed(desk(&gate, Due::Try), Where::Own, moving(&hand));
    abandoned(&mut net, Where::Own, Due::Try, &hand, &gate);
    hand.move_on(secs(4));
    let left = |net: &Net| {
        let waiting = net
            .waiting_left_due(net.now(), net.last_piece_of_work())
            .unwrap()
            .expect("Charge's try is left due");
        assert_eq!(clock_of(Some(waiting)).name, "Charge");
        let (_, waits_for) = net
            .why_a_run_ends_at(net.now(), net.last_piece_of_work())
            .unwrap();
        waits_for[0].held_back_by.is_empty()
    };
    assert!(!left(&net), "the function holds it back");

    let returns = Returns::of(&mut net);
    gate.open();
    returns.next();
    assert_eq!(net.abandoned().len(), 1, "not told yet");
    assert!(left(&net));
}

/// What a net leaves due is read on the answers of the piece of work it is
/// handed and of those after it: `Look`'s guard, which reads external
/// state, asked in it, is not asked again, though other pieces of work came
/// between; and it is asked again once the clock was moved since.
#[test]
fn what_is_left_due_is_read_on_the_answers_of_the_last_turn() {
    let asked = Arc::new(AtomicUsize::new(0));
    let mut b = desk(&Gate::new(), Due::Nothing);
    let sky = b.place::<u32>("Sky");
    b.seed(sky, [1]);
    let count = Arc::clone(&asked);
    let look = b
        .transition(
            "Look",
            (TakeArc::new(sky).named("sky"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .reads_external_state(ExternalState::new().what("the sky"))
        .guard(Guard::function("clear", ("sky",), move |_: &u32| {
            count.fetch_add(1, Ordering::SeqCst);
            false
        }))
        .id();
    let hand = ManualTime::new(nine());
    let mut net = placed(b, Where::Own, moving(&hand));
    let work = net.transition_named("Work").unwrap();
    net.switch_off(work).unwrap();
    let asks = || asked.swap(0, Ordering::SeqCst);

    drop(net.transition_status(look));
    let turn = net.last_piece_of_work();
    assert_eq!(asks(), 1);
    let _ = net.next_due();
    assert!(!net.is_waiting_for_thread(work));
    assert!(net.last_piece_of_work() > turn, "another since");
    assert_eq!(asks(), 0);
    assert_eq!(net.waiting_left_due(net.now(), turn).unwrap(), None);
    assert_eq!(asks(), 0, "on the answer it had");

    net.set_clock_rate(2.0).unwrap();
    assert_eq!(net.waiting_left_due(net.now(), turn).unwrap(), None);
    assert_eq!(asks(), 1, "the clock moved since");
}
