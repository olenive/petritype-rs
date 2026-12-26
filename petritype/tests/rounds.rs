//! A run goes by rounds: launch, land what has come home in the order
//! launched, then the program's own `each_round`. An inline transition
//! function runs as it launches and lands with the others, so a net that
//! can always fire makes one move a round; a round that changes nothing is
//! followed by a wait on events, never on a fixed time; and `pace` slows
//! the rounds without changing their order.

use std::sync::Mutex;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use petritype::drivers::{self, Mode, RunSignal};
use petritype::{Command, Lent, Net, NetBuilder, PlaceRef, TakeArc};

use crate::support;
use support::gate::{Deadline, PATIENCE, within_patience};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// `Turn`, inline, takes the counter in `Counter` and puts back one more:
/// it can always fire.
fn counter() -> (Net, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let counter = b.place::<u32>("Counter");
    b.seed(counter, [0]);
    b.transition(
        "Turn",
        (TakeArc::new(counter).named("counter"),),
        (counter.named("counter"),),
        |n: Lent<u32>| (*n + 1,),
    )
    .inline();
    (b.build().expect("a counter"), counter)
}

/// The counter's value, none while its token is taken.
fn value(net: &Net, counter: PlaceRef<u32>) -> Option<u32> {
    let (token, _) = net.tokens(counter.id()).next()?;
    net.token::<u32>(counter.id(), token).copied()
}

/// What `each_round` saw of the counter in a run of `rounds` rounds.
fn counted(mode: Mode, pace: Option<Duration>, rounds: usize) -> Vec<Option<u32>> {
    let (mut net, counter) = counter();
    let signal = RunSignal::new();
    let mut seen = Vec::new();
    drivers::run_indefinitely(&mut net, mode, pace, &signal, |net| {
        seen.push(value(net, counter));
        if seen.len() > rounds {
            signal.stop();
        }
    })
    .expect("nothing fails");
    seen
}

#[test]
fn a_net_that_can_always_fire_makes_one_move_a_round() {
    for mode in MODES {
        assert_eq!(
            counted(mode, None, 4),
            [Some(0), Some(1), Some(2), Some(3), Some(4)],
            "{mode:?}: once before the first round, then once a round"
        );
    }
}

/// What an inline transition function puts out is not seen by later steps
/// of its round: `Pass` launches in the round after `Make` lands.
#[test]
fn what_an_inline_transition_function_puts_out_is_seen_in_the_next_round() {
    for mode in MODES {
        let mut b = NetBuilder::new();
        let raw = b.place::<u32>("Raw");
        let made = b.place::<u32>("Made");
        let out = b.place::<u32>("Out");
        b.seed(raw, [1]);
        b.transition(
            "Make",
            (TakeArc::new(raw).named("raw"),),
            (made.named("made").passing_on("raw"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline();
        b.transition(
            "Pass",
            (TakeArc::new(made).named("made"),),
            (out.named("out").passing_on("made"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline();
        let mut net = b.build().expect("a chain");

        let signal = RunSignal::new();
        let mut seen = Vec::new();
        let summary = drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
            seen.push([raw, made, out].map(|place| net.count(place.id())));
            if net.count(out.id()) == 1 {
                signal.stop();
            }
        })
        .expect("nothing fails");

        assert_eq!(seen, [[1, 0, 0], [0, 1, 0], [0, 0, 1]], "{mode:?}");
        assert_eq!(summary.counts.landed, 2);
    }
}

/// A round lands only what has come home by its land phase: `each_round`
/// of the round that launched `Slow` sees it in flight, and lets it go.
#[test]
fn a_round_does_not_wait_for_the_firings_it_launched() {
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>| {
                let _ = wait.lock().unwrap().recv_timeout(PATIENCE);
                (n.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().expect("a slow net");

    let signal = RunSignal::new();
    let mut in_flight = Vec::new();
    drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &signal, |net| {
        in_flight.push(net.in_flight().to_vec());
        if in_flight.len() == 2 {
            go.send(()).expect("Slow waits");
        }
        if net.count(out.id()) == 1 {
            signal.stop();
        }
    })
    .expect("nothing fails");

    assert_eq!(in_flight[1], [slow], "the first round ended with Slow out");
    assert_eq!(net.count(out.id()), 1);
}

/// A run that waits is woken by its signal's wake, and the round after the
/// one whose `each_round` took the input comes at once and fires on it,
/// however the wake and the rounds fall.
#[test]
fn a_wake_wakes_a_run_that_waits() {
    for mode in MODES {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.port(inbox);
        b.transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .inline();
        let mut net = b.build().expect("a doubler");

        let (to_net, commands) = mpsc::channel();
        let signal = RunSignal::new();
        let wakes = signal.clone();
        let (round_over, heard) = mpsc::channel();
        let sender = thread::spawn(move || {
            // Once the first round is over, the run waits, or is about to.
            heard.recv_timeout(PATIENCE).expect("the first round ends");
            to_net
                .send(Command::put(inbox, 21))
                .expect("the run listens");
            wakes.wake();
        });

        // Should the wake be lost, the run would wait for good.
        let (applied_in, fired_by) = within_patience("the run", move || {
            let mut rounds = 0;
            let mut applied_in = None;
            let mut fired_by = None;
            drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
                rounds += 1;
                if rounds == 2 {
                    round_over.send(()).expect("the sender listens");
                }
                for command in commands.try_iter() {
                    net.apply(command).expect("a place of u32");
                    applied_in = Some(rounds);
                }
                if net.count(out.id()) == 1 {
                    fired_by = Some(rounds);
                    signal.stop();
                }
            })
            .expect("nothing fails");
            (applied_in, fired_by)
        });
        sender.join().expect("sent");

        let applied_in = applied_in.expect("the command was taken");
        assert_eq!(fired_by, Some(applied_in + 1), "{mode:?}");
        assert!(applied_in <= 3, "{mode:?}: no round but for the wake");
    }
}

/// A wake heard after `each_round` drained its channel is for input it has
/// not taken: the next round takes it, and the one after fires on it. Here
/// `each_round` sends and wakes the run itself just after draining, as
/// another thread might.
#[test]
fn a_wake_after_each_round_drained_is_for_the_next_round() {
    for mode in MODES {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.port(inbox);
        b.transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .inline();
        let mut net = b.build().expect("a doubler");

        let (to_net, commands) = mpsc::channel();
        let signal = RunSignal::new();
        // Should the input be lost, the run would wait for good.
        let deadline = Deadline::on(&signal);
        let mut rounds = 0;
        drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
            rounds += 1;
            for command in commands.try_iter() {
                net.apply(command).expect("a place of u32");
            }
            if rounds == 2 {
                to_net
                    .send(Command::put(inbox, 21))
                    .expect("the run listens");
                signal.wake();
            }
            if net.count(out.id()) == 1 {
                signal.stop();
            }
        })
        .expect("nothing fails");
        drop(deadline);

        assert_eq!(net.count(out.id()), 1, "{mode:?}: the input was not lost");
        assert_eq!(
            rounds, 4,
            "{mode:?}: taken in the third, fired in the fourth"
        );
    }
}

/// A pace is a least time from the start of one round to the start of the
/// next: it slows the rounds and never changes their order.
#[test]
fn a_pace_slows_the_rounds_and_never_changes_their_order() {
    let pace = Duration::from_millis(5);
    for mode in MODES {
        let started = Instant::now();
        let seen = counted(mode, Some(pace), 4);
        let took = started.elapsed();
        assert_eq!(seen, counted(mode, None, 4), "{mode:?}: the same rounds");
        assert!(took >= 3 * pace, "{mode:?}: four rounds in {took:?}");
    }
}

/// A stop is seen while a pace is waited out: here a pace of an hour. The
/// stop comes after the first round's `each_round`, and a while after it,
/// so that the run is waiting out the pace by then.
#[test]
fn a_stop_ends_the_wait_for_a_pace() {
    for mode in MODES {
        let (mut net, _) = counter();
        let signal = RunSignal::new();
        let stops = signal.clone();
        let (tell, heard) = mpsc::channel();
        let stopper = thread::spawn(move || {
            heard.recv_timeout(PATIENCE).expect("the first round ends");
            thread::sleep(Duration::from_millis(30));
            stops.stop();
        });
        let started = Instant::now();
        // Should the stop be lost, the run would wait out its pace.
        let summary = within_patience("the run", move || {
            let mut calls = 0;
            drivers::run_indefinitely(
                &mut net,
                mode,
                Some(Duration::from_secs(3600)),
                &signal,
                |_| {
                    calls += 1;
                    if calls == 2 {
                        tell.send(()).expect("the stopper listens");
                    }
                },
            )
        })
        .expect("nothing fails");
        stopper.join().expect("stopped");
        assert!(started.elapsed() < PATIENCE, "{mode:?}");
        assert_eq!(
            summary.counts.landed, 1,
            "{mode:?}: one round, then the pace"
        );
    }
}
