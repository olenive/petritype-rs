//! A net waits for the clock when something timed is enabled and not yet
//! due, nothing is firable and nothing is in flight: it says so, and it is
//! neither dead nor quiescent. `next_due` tells the earliest instant
//! anything is due across the tree. On a clock that stands still such a net
//! is at rest: a run ends there, or idles, and keeps nothing running. On a
//! clock that moves, a run sleeps until the next due instant and goes on. A
//! run may be given `until`, and `advance` counts timed transitions among
//! what is due.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal};
use petritype::{
    Clock, Event, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, NetError, PathStep,
    ReadArc, Stepping, TakeArc, Timing, TransitionBuilder, TransitionId, Waiting,
};

use crate::support;
use support::gate::{Deadline, Gate, PATIENCE, within_patience};

/// 2027-01-15T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// What a net that waits for the clock says, `what` due first.
fn clock_due(what: &str) -> String {
    format!("waits for the clock: {what}")
}

/// What a net waits for, in words.
fn said(waiting: &Option<Waiting>) -> Option<String> {
    waiting.as_ref().map(Waiting::to_string)
}

/// A builder going by `clock`, its places open to the test.
fn going_by(clock: Clock) -> NetBuilder {
    let mut b = NetBuilder::new();
    b.clock(clock);
    b.exposed();
    b
}

/// A builder whose clock stands still at nine.
fn still() -> NetBuilder {
    going_by(Clock::simulated(nine()))
}

/// `name`, which takes from a place of its own, `{name} in`, seeded with
/// one token, inline.
fn with_token<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let place = b.place::<u32>(format!("{name} in"));
    b.seed(place, [1]);
    let mut transition = b.transition(
        name,
        (TakeArc::new(place).named("in"),),
        (),
        |_: Lent<u32>| {},
    );
    transition.inline();
    transition
}

/// A net of one transition, `name`, due `after` its start.
fn timed_net(name: &str, after: Duration) -> Net {
    let mut b = NetBuilder::new();
    with_token(&mut b, name).timing(Timing::after(after));
    b.build().unwrap()
}

/// The launch instant and due instant of each `Launched` of this net's
/// own in `events`.
fn launches(events: impl IntoIterator<Item = Event>) -> Vec<(SystemTime, Option<SystemTime>)> {
    events
        .into_iter()
        .filter_map(|event| match event {
            Event::Launched {
                launched_at,
                due_at,
                ..
            } => Some((launched_at, due_at)),
            _ => None,
        })
        .collect()
}

// ----- waiting for the clock ---------------------------------------------------------

/// A net with a timed transition enabled and not yet due, nothing firable
/// and nothing in flight, waits for the clock: it is not at a dead marking
/// and not quiescent. Something in flight, it does not say so; a firing
/// reserved as well, it waits for the launch first.
#[test]
fn a_net_that_waits_for_the_clock_says_so() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = still();
    let send = with_token(&mut b, "Send")
        .timing(Timing::after(secs(10)))
        .id();
    let work = b.place::<u32>("Work");
    b.seed(work, [1]);
    let toil = b
        .transition(
            "Toil",
            (TakeArc::new(work).named("work"),),
            (),
            move |_: Lent<u32>| {
                held.pass();
            },
        )
        .id();
    let hold = with_token(&mut b, "Hold").waits_for_launch().id();
    let mut net = b.build().unwrap();
    net.switch_off(hold).unwrap();
    assert_eq!(net.waiting(), None, "Toil can launch");
    let firing = net.fire(toil).unwrap().unwrap();
    assert_eq!(net.waiting(), None, "Toil is in flight");
    gate.open();
    net.wait(&[firing]).unwrap();
    let words = clock_due("transition \"Send\" is due to fire at 2027-01-15T09:00:10.000Z");
    let Some(Waiting::Clock(clock)) = net.waiting() else {
        panic!("Send waits for the clock")
    };
    assert_eq!(
        (clock.words, clock.transition, clock.at),
        (words, send, nine() + secs(10))
    );
    assert!(!net.is_quiescent_deep());
    assert_eq!(net.enabled(), [send], "not a dead marking");
    assert!(net.firable().unwrap().is_empty());

    net.switch_on(hold).unwrap();
    assert!(net.fire(hold).unwrap().unwrap().is_reserved());
    let Some(Waiting::Launch(launch)) = net.waiting() else {
        panic!("a reservation and the clock both wait: the launch is told")
    };
    assert_eq!(launch.transition, hold);
    assert_eq!(launch.clock.map(|clock| clock.transition), Some(send));
}

/// Where more than one reason holds, a net tells one, in this order: a
/// launch waited for, the clock, tokens in use, a net held still. Here a
/// net a reader holds still comes first in the walk, and the tokens in use
/// in the subnet after it are told; once they are free, the net held
/// still; and with a reservation, the launch.
#[test]
fn the_reasons_a_net_waits_are_told_in_order() {
    let (peeking, looking) = (Gate::new(), Gate::new());
    let (peek_gate, look_gate) = (peeking.clone(), looking.clone());
    let mut toy = NetBuilder::new();
    toy.transition("Tick", (), (), || ()).inline();
    let mut tower = NetBuilder::new();
    let lamp = tower.place::<u32>("Lamp");
    tower.seed(lamp, [1]);
    let look = tower
        .transition(
            "Look",
            (ReadArc::new(lamp).named("lamp"),),
            (),
            move |_: &u32| looking.pass(),
        )
        .id();
    let change = tower
        .transition(
            "Change",
            (TakeArc::new(lamp).named("lamp"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    let mut b = still();
    let shelf = b.place_nested::<Net>("Shelf");
    b.seed(shelf, [toy.build().unwrap()]);
    let peek = b
        .transition(
            "Peek",
            (ReadArc::new(shelf).named("shelf"),),
            (),
            move |_: &Net| peeking.pass(),
        )
        .id();
    let bay = b.subnet_place("Bay", tower.build().unwrap()).id();
    let hold = with_token(&mut b, "Hold").waits_for_launch().id();
    let mut net = b.build().unwrap();
    net.switch_off(hold).unwrap();
    let peeked = net.fire(peek).unwrap().unwrap();
    let looked = net
        .subnet_scope(bay, |tower| tower.fire(look))
        .unwrap()
        .unwrap()
        .unwrap();

    let Some(Waiting::FreeToken(free)) = net.waiting() else {
        panic!("tokens in use before a net held still")
    };
    assert_eq!(free.transition, change);
    assert_eq!(free.path, [PathStep::Subnet { place: bay }]);
    assert_eq!(free.holder.map(|holder| holder.transition), Some(look));
    look_gate.open();
    net.subnet_scope(bay, |tower| {
        tower.wait(&[looked]).unwrap();
        tower.switch_off(look).unwrap();
        tower.switch_off(change).unwrap();
    })
    .unwrap();
    let Some(Waiting::Held(held)) = net.waiting() else {
        panic!("the shelf's net is held still")
    };
    assert_eq!(held.token.expect("the shelf's token").place, shelf.id());
    assert_eq!(held.holder.transition, peek);
    net.switch_on(hold).unwrap();
    assert!(net.fire(hold).unwrap().unwrap().is_reserved());
    assert!(matches!(net.waiting(), Some(Waiting::Launch(launch)) if launch.transition == hold));
    peek_gate.open();
    net.wait(&[peeked]).unwrap();
}

/// `next_due` is the earliest instant anything is due across the tree: a
/// timed transition here, in a subnet, in a net a token carries in a place
/// no step enters, and the recheck of a transition that reads external
/// state. It may be before the clock's reading: what is due then is late,
/// or held up.
#[test]
fn next_due_looks_across_the_tree() {
    let hand = ManualTime::new(nine());
    let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    with_token(&mut b, "Send").timing(Timing::after(secs(40)));
    b.subnet_place("Bay", timed_net("Inner", secs(30)));
    let shelf = b.place_nested::<Net>("Shelf");
    b.stepping(shelf, Stepping::Passive);
    let lamp = b.place::<u32>("Lamp");
    b.seed(lamp, [1]);
    b.transition(
        "Look",
        (TakeArc::new(lamp).named("lamp"),),
        (),
        |_: Lent<u32>| {},
    )
    .guard(Guard::function("dark", ("lamp",), |_: &u32| false))
    .reads_external_state(ExternalState::new().recheck_every(secs(5)));
    let mut net = b.build().unwrap();
    assert_eq!(net.next_due(), Some(nine() + secs(30)), "the subnet's");
    net.put(shelf, timed_net("Carried", secs(20)));
    assert_eq!(
        net.next_due(),
        Some(nine() + secs(20)),
        "where no step enters"
    );
    assert_eq!(net.fire(None).unwrap(), None, "Look is asked");
    assert_eq!(net.next_due(), Some(nine() + secs(5)), "its recheck");

    let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let send = with_token(&mut b, "Send")
        .timing(Timing::after(secs(10)))
        .id();
    let mut net = b.build().unwrap();
    hand.move_on(secs(15));
    assert_eq!(net.next_due(), Some(nine() + secs(10)), "late");
    assert!(net.next_due() < Some(net.now()));
    net.fire(send).unwrap().unwrap();
    assert_eq!(net.next_due(), None, "fired for it");
}

/// On a clock that stands still, a net that waits for the clock is at
/// rest: a run ends there, saying why, the next due instant can be read,
/// and nothing is left running. Where a reservation waits as well, the run
/// says the launch.
#[test]
fn on_a_still_clock_a_run_ends_waiting_for_the_clock() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let mut b = going_by(Clock::simulated(nine()).source(hand.clone()));
        with_token(&mut b, "Send").timing(Timing::after(secs(10)));
        with_token(&mut b, "Post");
        let mut net = b.build().unwrap();
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert_eq!(summary.counts.launched, 1, "{mode:?}: Post");
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(
            said(&summary.waiting),
            Some(clock_due(
                "transition \"Send\" is due to fire at 2027-01-15T09:00:10.000Z"
            )),
            "{mode:?}"
        );
        assert_eq!(net.next_due(), Some(nine() + secs(10)), "{mode:?}");
        assert!(
            format!("{hand:?}").contains("listeners: 0"),
            "{mode:?}: nothing waits on the source: {hand:?}"
        );
        net.advance().unwrap();
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(summary.waiting, None, "{mode:?}");

        let mut b = still();
        with_token(&mut b, "Send").timing(Timing::after(secs(10)));
        with_token(&mut b, "Hold").waits_for_launch();
        let mut net = b.build().unwrap();
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert_eq!(summary.counts.reserved, 1, "{mode:?}");
        assert!(
            matches!(&summary.waiting, Some(Waiting::Launch(_))),
            "{mode:?}: {summary:?}"
        );
    }
}

/// On a clock that stands still, a run that goes on idles while the net
/// waits for the clock, until its signal wakes it: here the program then
/// advances the clock, and the run fires what came due.
#[test]
fn on_a_still_clock_a_run_that_goes_on_idles_until_its_signal() {
    for mode in MODES {
        let mut b = still();
        with_token(&mut b, "Send").timing(Timing::after(secs(10)));
        let mut net = b.build().unwrap();
        net.record_events(true);
        let (told, heard) = mpsc::channel::<String>();
        let woken = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let signal = RunSignal::new();
        let run_signal = signal.clone();
        let (seen, counted) = (Arc::clone(&woken), Arc::clone(&calls));
        let running = thread::spawn(move || {
            let _deadline = Deadline::on(&run_signal);
            let summary = drivers::run_indefinitely(&mut net, mode, None, &run_signal, |net| {
                let call = counted.fetch_add(1, Ordering::SeqCst) + 1;
                if net.counts().landed == 1 {
                    let _ = told.send("landed".to_owned());
                } else if seen.swap(false, Ordering::SeqCst) {
                    net.advance().unwrap();
                } else if call == 2 {
                    let _ = told.send(said(&net.waiting()).unwrap_or_default());
                }
            });
            (summary, net)
        });
        let next = || heard.recv_timeout(PATIENCE).expect("the run goes on");
        assert_eq!(
            next(),
            clock_due("transition \"Send\" is due to fire at 2027-01-15T09:00:10.000Z"),
            "{mode:?}"
        );
        woken.store(true, Ordering::SeqCst);
        signal.wake();
        assert_eq!(next(), "landed", "{mode:?}");
        signal.stop();
        let (summary, mut net) = running.join().unwrap();
        assert_eq!(summary.unwrap().counts.launched, 1, "{mode:?}");
        assert!(
            calls.load(Ordering::SeqCst) <= 8,
            "{mode:?}: idle, not round after round"
        );
        assert_eq!(
            launches(net.drain_events()),
            [(nine() + secs(10), Some(nine() + secs(10)))],
            "{mode:?}"
        );
    }
}

/// On a clock that moves, a run that goes on sleeps until the next due
/// instant, woken by a move of its source of real time, and fires what came
/// due. The test moves the source once a round has changed nothing and the
/// net says it waits for `Ring`, which its program tells: the run then
/// sleeps until `Ring` is due, or, where the move comes first, finds it due
/// as it works out its wake. `Look`, inside, reads external state and is
/// never enabled.
#[test]
fn on_a_moving_clock_a_run_that_goes_on_sleeps_until_the_next_due() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let (go, ready) = mpsc::channel::<()>();
        let mut inner = NetBuilder::new();
        let lamp = inner.place::<u32>("Lamp");
        inner.seed(lamp, [1]);
        inner
            .transition(
                "Look",
                (TakeArc::new(lamp).named("lamp"),),
                (),
                |_: Lent<u32>| {},
            )
            .guard(Guard::function("dark", ("lamp",), |_: &u32| false))
            .reads_external_state(ExternalState::new());
        let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        b.subnet_place("Tower", inner.build().unwrap());
        with_token(&mut b, "Ring").timing(Timing::after(secs(10)));
        let mut net = b.build().unwrap();
        net.record_events(true);
        let signal = RunSignal::new();
        let run_signal = signal.clone();
        let running = thread::spawn(move || {
            let _deadline = Deadline::on(&run_signal);
            let mut last = None;
            let summary = drivers::run_indefinitely(&mut net, mode, None, &run_signal, |net| {
                let counter = net.state_counter();
                if net.counts().landed == 1 {
                    run_signal.stop();
                } else if last == Some(counter)
                    && said(&net.waiting())
                        == Some(clock_due(
                            "transition \"Ring\" is due to fire at 2027-01-15T09:00:10.000Z",
                        ))
                {
                    let _ = go.send(());
                }
                last = Some(counter);
            });
            (summary, net)
        });
        ready
            .recv_timeout(PATIENCE)
            .expect("the run works out its wake");
        hand.move_on(secs(10));
        let (summary, mut net) = running.join().unwrap();
        assert_eq!(summary.unwrap().counts.launched, 1, "{mode:?}");
        let own: Vec<Event> = net
            .drain_events()
            .filter(|event| !matches!(event, Event::Subnet { .. }))
            .collect();
        assert_eq!(
            launches(own),
            [(nine() + secs(10), Some(nine() + secs(10)))],
            "{mode:?}: fired once due, on time"
        );
    }
}

/// A run keeps one wake for the earliest instant due where its steps go,
/// however many transitions wait: the real time until it, the time on the
/// clock divided by its rate.
#[test]
fn a_run_wakes_for_the_earliest_due() {
    let hand = ManualTime::new(nine());
    let mut b = going_by(Clock::simulated(nine()).rate(2.0).source(hand.clone()));
    with_token(&mut b, "Send").timing(Timing::after(secs(60)));
    with_token(&mut b, "Post").timing(Timing::after(secs(40)));
    b.subnet_place("Bay", timed_net("Inner", secs(20)));
    let net = b.build().unwrap();
    assert_eq!(net.recheck_in(), Some(secs(10)));
    hand.move_on(secs(4));
    assert_eq!(net.recheck_in(), Some(secs(6)));
}

/// On a clock that moves, a run that ends does not end while the net waits
/// for the clock: given `until`, it sleeps until then, the next thing due
/// being later, and ends as the clock reads it, the net still waiting.
#[test]
fn on_a_moving_clock_a_run_that_ends_sleeps_until_until() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let (kicked, heard) = mpsc::channel::<()>();
        let kicked = Mutex::new(kicked);
        let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        with_token(&mut b, "Ring").timing(Timing::after(secs(60)));
        let start = b.place::<u32>("Start");
        b.seed(start, [1]);
        b.transition(
            "Kick",
            (TakeArc::new(start).named("start"),),
            (),
            move |_: Lent<u32>| {
                let _ = kicked.lock().unwrap().send(());
            },
        )
        .inline();
        let mut net = b.build().unwrap();
        let (done, ended) = mpsc::channel::<()>();
        let running = thread::spawn(move || {
            let until = Limits {
                until: Some(nine() + secs(30)),
                ..Limits::default()
            };
            let summary = drivers::run(&mut net, mode, until);
            let _ = done.send(());
            (summary, net.now())
        });
        heard.recv_timeout(PATIENCE).expect("the run kicks off");
        hand.move_on(secs(30));
        if ended.recv_timeout(PATIENCE).is_err() {
            // Released, to fail rather than hang.
            hand.move_on(secs(3_600));
        }
        let (summary, ended_at) = within_patience("the run", move || running.join()).unwrap();
        let summary = summary.unwrap();
        assert_eq!(ended_at, nine() + secs(30), "{mode:?}: it slept until then");
        assert_eq!(summary.counts.launched, 1, "{mode:?}: Kick");
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(
            said(&summary.waiting),
            Some(clock_due(
                "transition \"Ring\" is due to fire at 2027-01-15T09:01:00.000Z"
            )),
            "{mode:?}"
        );
    }
}

/// On a clock that moves, a run given `until` ends when the clock reads
/// it, and not before for want of anything to do: its net quiescent, it
/// sleeps until then.
#[test]
fn on_a_moving_clock_a_run_with_until_sleeps_at_rest_until_then() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let (kicked, heard) = mpsc::channel::<()>();
        let kicked = Mutex::new(kicked);
        let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let start = b.place::<u32>("Start");
        b.seed(start, [1]);
        b.transition(
            "Kick",
            (TakeArc::new(start).named("start"),),
            (),
            move |_: Lent<u32>| {
                let _ = kicked.lock().unwrap().send(());
            },
        )
        .inline();
        let mut net = b.build().unwrap();
        let (done, ended) = mpsc::channel::<()>();
        let running = thread::spawn(move || {
            let until = Limits {
                until: Some(nine() + secs(30)),
                ..Limits::default()
            };
            let summary = drivers::run(&mut net, mode, until);
            let _ = done.send(());
            (summary, net.now())
        });
        heard.recv_timeout(PATIENCE).expect("the run kicks off");
        hand.move_on(secs(30));
        if ended.recv_timeout(PATIENCE).is_err() {
            // Released, to fail rather than hang.
            hand.move_on(secs(3_600));
        }
        let (summary, ended_at) = within_patience("the run", move || running.join()).unwrap();
        let summary = summary.unwrap();
        assert_eq!(ended_at, nine() + secs(30), "{mode:?}: it slept until then");
        assert_eq!(summary.counts.launched, 1, "{mode:?}: Kick");
        assert!(summary.quiesced, "{mode:?}");
    }
}

/// A run that ends, on a clock that moves and with no `until`, sleeps only
/// while a timed transition is due later in a net its step enters: one due
/// in a passive place's net keeps it no longer.
#[test]
fn a_run_that_ends_does_not_sleep_for_a_net_no_step_enters() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let shelf = b.place_nested::<Net>("Shelf");
        b.stepping(shelf, Stepping::Passive);
        b.seed(shelf, [timed_net("Carried", secs(20))]);
        let mut net = b.build().unwrap();
        assert_eq!(net.next_due(), Some(nine() + secs(20)));
        let (done, ended) = mpsc::channel::<()>();
        let running = thread::spawn(move || {
            let summary = drivers::run(&mut net, mode, Limits::default());
            let _ = done.send(());
            (summary, net)
        });
        if ended.recv_timeout(PATIENCE).is_err() {
            // Released, to fail rather than hang.
            hand.move_on(secs(3_600));
        }
        let (summary, net) = within_patience("the run", move || running.join()).unwrap();
        assert_eq!(net.now(), nine(), "{mode:?}: it did not sleep");
        assert!(summary.unwrap().quiesced, "{mode:?}");
    }
}

/// `Look`, inline, which takes the one token of `Lamp`, reads external
/// state, is asked again every 10 seconds, and is enabled while `open`
/// says so; its transition function tells `launched` the instant it was
/// launched at.
fn look(
    b: &mut NetBuilder,
    open: impl Fn() -> bool + Send + Sync + 'static,
    launched: mpsc::Sender<SystemTime>,
) {
    let lamp = b.place::<u32>("Lamp");
    b.seed(lamp, [1]);
    let launched = Mutex::new(launched);
    b.transition(
        "Look",
        (TakeArc::new(lamp).named("lamp"), petritype::AskFiring),
        (),
        move |_: Lent<u32>, firing: petritype::FiringInfo| {
            let _ = launched.lock().unwrap().send(firing.launched_at());
        },
    )
    .inline()
    .guard(Guard::function("open", ("lamp",), move |_: &u32| open()))
    .reads_external_state(ExternalState::new().recheck_every(secs(10)));
}

/// A run that ends, asleep for a timed transition due later, wakes for a
/// recheck that falls sooner in a net its step enters, and goes on: here
/// `Look` opens once the clock's source reads ten seconds on, which the
/// test moves it to once the run has asked it, and `Look` launches then.
#[test]
fn a_run_asleep_for_a_timed_transition_wakes_for_a_sooner_recheck() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let (asked, heard) = mpsc::channel::<()>();
        let asked = Mutex::new(asked);
        let (launched, launches) = mpsc::channel::<SystemTime>();
        let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        with_token(&mut b, "Ring").timing(Timing::after(secs(60)));
        let clock = hand.clone();
        look(
            &mut b,
            move || {
                let _ = asked.lock().unwrap().send(());
                clock.time_of_day() >= nine() + secs(10)
            },
            launched,
        );
        let mut net = b.build().unwrap();
        let running = thread::spawn(move || {
            let summary = drivers::run(&mut net, mode, Limits::default());
            (summary, net.now())
        });
        heard.recv_timeout(PATIENCE).expect("the run asks Look");
        hand.move_on(secs(10));
        let at = launches.recv_timeout(PATIENCE);
        // Then to Ring, after which the run ends; far on, should Look not
        // have launched, to fail rather than hang.
        hand.move_on(if at.is_ok() { secs(50) } else { secs(3_600) });
        let (summary, ended_at) = within_patience("the run", move || running.join()).unwrap();
        assert_eq!(at, Ok(nine() + secs(10)), "{mode:?}: Look, at its recheck");
        assert_eq!(summary.unwrap().counts.launched, 2, "{mode:?}");
        assert_eq!(ended_at, nine() + secs(60), "{mode:?}: after Ring");
    }
}

/// `Probe`, declared after `Look`, inline, reads external state and is never
/// enabled: as it is asked it opens `Look`, and says so on `asked`.
fn probe(b: &mut NetBuilder, open: Arc<AtomicBool>, asked: mpsc::Sender<()>) {
    let probe = b.place::<u32>("Probe in");
    b.seed(probe, [1]);
    let asked = Mutex::new(asked);
    b.transition(
        "Probe",
        (TakeArc::new(probe).named("in"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .guard(Guard::function("opens Look", ("in",), move |_: &u32| {
        open.store(true, Ordering::SeqCst);
        let _ = asked.lock().unwrap().send(());
        false
    }))
    .reads_external_state(ExternalState::new().recheck_every(secs(10)));
}

/// A run about to sleep asks nothing again: it sleeps on what its round
/// found, and asks what reads external state again in its next round.
/// Here `Probe`, declared after `Look`, opens `Look` as it is asked, so
/// `Look` is closed when the round asks it; the run sleeps until their
/// recheck ten seconds on, which the test moves the clock's source to once
/// `Probe` is asked, and `Look` launches then. Both a run that ends and one
/// that goes on.
#[test]
fn a_run_about_to_sleep_asks_again_in_its_next_round() {
    for (mode, endless) in [
        (Mode::Sequential, false),
        (Mode::Concurrent, false),
        (Mode::Sequential, true),
        (Mode::Concurrent, true),
    ] {
        let hand = ManualTime::new(nine());
        let open = Arc::new(AtomicBool::new(false));
        let (launched, launches) = mpsc::channel::<SystemTime>();
        let (asked, heard) = mpsc::channel::<()>();
        let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        with_token(&mut b, "Ring").timing(Timing::after(secs(60)));
        let is_open = Arc::clone(&open);
        look(&mut b, move || is_open.load(Ordering::SeqCst), launched);
        probe(&mut b, open, asked);
        let mut net = b.build().unwrap();
        let signal = RunSignal::new();
        let run_signal = signal.clone();
        let running = thread::spawn(move || {
            let _deadline = Deadline::on(&run_signal);
            if endless {
                let summary = drivers::run_indefinitely(&mut net, mode, None, &run_signal, |_| {});
                summary.map(|summary| summary.counts.launched)
            } else {
                let summary = drivers::run(&mut net, mode, Limits::default());
                summary.map(|summary| summary.counts.launched)
            }
        });
        heard.recv_timeout(PATIENCE).expect("the round asks Probe");
        hand.move_on(secs(10));
        let at = launches.recv_timeout(PATIENCE);
        if endless {
            signal.stop();
        } else {
            // On to Ring, after which the run ends; far on, should Look not
            // have launched, to fail rather than hang.
            hand.move_on(if at.is_ok() { secs(50) } else { secs(3_600) });
        }
        // A run that ends takes no signal, so the deadline cannot end it:
        // should it miss that move, it sleeps for good.
        let launched = within_patience("the run", move || running.join()).unwrap();
        assert_eq!(
            at,
            Ok(nine() + secs(10)),
            "{mode:?}, endless {endless}: at the recheck"
        );
        assert_eq!(
            launched.unwrap(),
            if endless { 1 } else { 2 },
            "{mode:?}, endless {endless}"
        );
    }
}

/// A run about to end ends on what its round found: it asks nothing again.
/// Here, with nothing timed to sleep for, `Probe` opens `Look` as it is
/// asked, so `Look` is closed when the round asks it; the run ends at rest
/// without launching it, on a clock that moves and on one that stands
/// still.
#[test]
fn a_run_about_to_end_ends_on_what_its_round_found() {
    for mode in MODES {
        for moves in [false, true] {
            let clock = Clock::simulated(nine());
            let clock = if moves {
                clock.rate(1.0).source(ManualTime::new(nine()))
            } else {
                clock
            };
            let open = Arc::new(AtomicBool::new(false));
            let (launched, launches) = mpsc::channel::<SystemTime>();
            let (asked, heard) = mpsc::channel::<()>();
            let mut b = going_by(clock);
            let is_open = Arc::clone(&open);
            look(&mut b, move || is_open.load(Ordering::SeqCst), launched);
            probe(&mut b, open, asked);
            let mut net = b.build().unwrap();
            // On the source moved by hand, a run that slept would sleep for
            // good.
            let run = move || drivers::run(&mut net, mode, Limits::default());
            let summary = within_patience("the run", run).unwrap();
            assert_eq!(
                heard.try_iter().count(),
                1,
                "{mode:?}, moves {moves}: Probe, once"
            );
            assert!(
                launches.try_recv().is_err(),
                "{mode:?}, moves {moves}: no Look"
            );
            assert_eq!(summary.counts.launched, 0, "{mode:?}, moves {moves}");
            assert!(summary.quiesced, "{mode:?}, moves {moves}");
        }
    }
}

/// What is due in a net no step enters counts for `next_due` and
/// `advance`, and not for whether the net waits for the clock. A run given
/// `until` on a clock that stands still cannot advance past it: it ends
/// there, saying it waits for the clock; without `until` it ends at once.
#[test]
fn what_is_due_where_no_step_goes_holds_a_run_given_until() {
    for mode in MODES {
        let build = || {
            let mut b = still();
            let shelf = b.place_nested::<Net>("Shelf");
            b.stepping(shelf, Stepping::Passive);
            b.seed(shelf, [timed_net("Carried", secs(20))]);
            with_token(&mut b, "Post");
            b.build().unwrap()
        };
        let mut net = build();
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert!(summary.quiesced && summary.waiting.is_none(), "{mode:?}");
        assert_eq!(net.now(), nine(), "{mode:?}");

        let mut net = build();
        let until = Limits {
            until: Some(nine() + secs(60)),
            ..Limits::default()
        };
        let summary = drivers::run(&mut net, mode, until).unwrap();
        assert_eq!(summary.counts.launched, 1, "{mode:?}: Post");
        assert_eq!(net.now(), nine() + secs(20), "{mode:?}: as far as it");
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(
            said(&summary.waiting),
            Some(clock_due(
                "transition \"Carried\" has been due to fire since 2027-01-15T09:00:20.000Z \
                 (in the net of token 0 of place \"Shelf\")"
            )),
            "{mode:?}: what the advance is refused for"
        );
        assert_eq!(net.next_due(), Some(nine() + secs(20)), "{mode:?}");
        assert!(
            matches!(net.advance(), Err(NetError::DueFirst(_))),
            "{mode:?}"
        );
        assert_eq!(net.waiting(), None, "{mode:?}: no step enters it");
        assert!(net.is_quiescent_deep(), "{mode:?}");
    }
}

// ----- until ---------------------------------------------------------------------------

/// On a clock that stands still, a run given `until` advances the clock to
/// each thing due at or before it, firing each, and then to `until`, and
/// ends; one that ends for another reason leaves the clock where it got to.
#[test]
fn on_a_still_clock_a_run_advances_to_each_due_and_ends_at_until() {
    for mode in MODES {
        let mut b = still();
        b.transition("Ping", (), (), || ())
            .inline()
            .timing(Timing::every(secs(10)));
        let mut net = b.build().unwrap();
        net.record_events(true);
        let until = |at: u64, stop: Option<u64>| Limits {
            until: Some(nine() + secs(at)),
            stop_after_n_firings: stop,
            ..Limits::default()
        };
        let summary = drivers::run(&mut net, mode, until(35, None)).unwrap();
        assert_eq!(summary.counts.launched, 3, "{mode:?}");
        assert_eq!(net.now(), nine() + secs(35), "{mode:?}");
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(
            said(&summary.waiting),
            Some(clock_due(
                "transition \"Ping\" is due to fire at 2027-01-15T09:00:40.000Z"
            )),
            "{mode:?}"
        );
        let on_time: Vec<(SystemTime, Option<SystemTime>)> = [10, 20, 30]
            .into_iter()
            .map(|at| (nine() + secs(at), Some(nine() + secs(at))))
            .collect();
        assert_eq!(launches(net.drain_events()), on_time, "{mode:?}");

        let summary = drivers::run(&mut net, mode, until(100, Some(2))).unwrap();
        assert_eq!(summary.counts.launched, 2, "{mode:?}");
        assert_eq!(net.now(), nine() + secs(50), "{mode:?}: where it got to");
    }
}

/// On a clock that moves, a run whose clock reads `until` already makes
/// the one round it makes at any wake, firing what is due, and ends; an
/// `until` before the clock's reading is refused as the run starts.
#[test]
fn until_on_a_moving_clock_before_now_and_after_the_last_instant() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        with_token(&mut b, "Ring").timing(Timing::after(secs(10)));
        let mut net = b.build().unwrap();
        hand.move_on(secs(15));
        let at_once = Limits {
            until: Some(nine() + secs(15)),
            ..Limits::default()
        };
        let summary = drivers::run(&mut net, mode, at_once).unwrap();
        assert_eq!(summary.counts.launched, 1, "{mode:?}: Ring, due");
        assert!(summary.quiesced, "{mode:?}");

        let mut net = still().build().unwrap();
        let before = Limits {
            until: Some(nine() - secs(1)),
            ..Limits::default()
        };
        match drivers::run(&mut net, mode, before) {
            Err(DriverError::BeforeNow {
                until,
                now,
                summary,
            }) => {
                assert_eq!((until, now), (nine() - secs(1), nine()), "{mode:?}");
                assert_eq!(summary.counts.launched, 0, "{mode:?}");
            }
            other => panic!("{mode:?}: refused, not {other:?}"),
        }

        // After the last instant a clock keeps, 9999-12-31T23:59:59.999Z:
        // refused as it starts, and nothing launched.
        let mut b = still();
        with_token(&mut b, "Ring");
        let mut net = b.build().unwrap();
        let after_the_last = SystemTime::UNIX_EPOCH + Duration::from_millis(253_402_300_800_000);
        let past = Limits {
            until: Some(after_the_last),
            ..Limits::default()
        };
        match drivers::run(&mut net, mode, past) {
            Err(error @ DriverError::PastLastInstant { .. }) => {
                let words = error.to_string();
                assert!(
                    words.contains("9999-12-31T23:59:59.999Z at the latest"),
                    "{words}"
                );
                let DriverError::PastLastInstant { until, summary } = error else {
                    unreachable!()
                };
                assert_eq!(until, after_the_last, "{mode:?}");
                assert_eq!(summary.counts.launched, 0, "{mode:?}");
            }
            other => panic!("{mode:?}: refused, not {other:?}"),
        }
        assert_eq!(net.counts().launched, 0, "{mode:?}");
    }
}

/// `Glance`, inline, which takes the one token of `Window`, reads external
/// state and is never enabled: its guard says, the first time a run's
/// round asks it, that the run has looked, having first moved the source
/// given on by the length given, if any.
fn glance(b: &mut NetBuilder, moves: Option<(ManualTime, Duration)>) -> mpsc::Receiver<()> {
    let (asked, looked) = mpsc::channel::<()>();
    let first = Mutex::new(Some((asked, moves)));
    let window = b.place::<u32>("Window");
    b.seed(window, [1]);
    b.transition(
        "Glance",
        (TakeArc::new(window).named("window"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .guard(Guard::function("shut", ("window",), move |_: &u32| {
        if let Some((asked, moves)) = first.lock().unwrap().take() {
            if let Some((hand, on)) = moves {
                hand.move_on(on);
            }
            let _ = asked.send(());
        }
        false
    }))
    .reads_external_state(ExternalState::new());
    looked
}

/// The event inside every `Nested` and `Subnet` that wraps it.
fn innermost(event: &Event) -> &Event {
    match event {
        Event::Nested { event, .. } | Event::Subnet { event, .. } => innermost(event),
        other => other,
    }
}

/// Runs `net` until `until` on its clock, whose source stands at nine, in
/// `mode`, on a thread of its own: once the run's round has asked `Glance`
/// ([`glance`]), the source, `hand` where given, else moved by `Glance`
/// itself, has moved on to `until` in one step, so that the run next looks
/// there. With the net, as the run left it.
fn run_moved_to_until(
    mut net: Net,
    looked: mpsc::Receiver<()>,
    hand: Option<&ManualTime>,
    mode: Mode,
    until: Duration,
) -> (Result<drivers::RunSummary, DriverError>, Net) {
    let running = thread::spawn(move || {
        let limits = Limits {
            until: Some(nine() + until),
            ..Limits::default()
        };
        (drivers::run(&mut net, mode, limits), net)
    });
    looked.recv_timeout(PATIENCE).expect("the run asks Glance");
    if let Some(hand) = hand {
        hand.move_on(until);
    }
    // At `until` the run ends, whatever it does there.
    within_patience("the run", move || running.join()).unwrap()
}

/// On a clock that moves, a run given `until` fires a timed transition due
/// at `until`, or before it, as a run on a clock that stands still does,
/// rather than end with it due: `Ring`, due a second on, in the net run
/// or in a subnet, `until` at its due instant or past it, the run's next
/// look at `until`. The clock gets there while the run sleeps, or, moved
/// by `Glance` as the round asks it, while the round goes on, which then
/// finds nothing to do as of the reading it began at. `Ring` launches
/// once, at `until`, and the run ends at rest.
#[test]
fn on_a_moving_clock_a_run_fires_at_until_what_is_due_by_then() {
    for subnet in [false, true] {
        for mode in MODES {
            for (until, in_the_round) in [secs(1), secs(5)]
                .into_iter()
                .flat_map(|until| [(until, false), (until, true)])
            {
                let case = format!(
                    "subnet {subnet}, {mode:?}, until +{until:?}, in the round {in_the_round}"
                );
                let build = |clock: Clock, moves: Option<(ManualTime, Duration)>| {
                    let mut b = going_by(clock);
                    let looked = glance(&mut b, moves);
                    if subnet {
                        b.subnet_place("Bay", timed_net("Ring", secs(1)));
                    } else {
                        with_token(&mut b, "Ring").timing(Timing::after(secs(1)));
                    }
                    let mut net = b.build().unwrap();
                    let (tell, rang) = mpsc::channel::<SystemTime>();
                    let tell = Mutex::new(tell);
                    net.observe(move |event, _, net| {
                        if let Event::Launched { .. } = innermost(event) {
                            let _ = tell.lock().unwrap().send(net.now());
                        }
                    });
                    (net, looked, rang)
                };
                let (mut net, _, rang) = build(Clock::simulated(nine()), None);
                let limits = Limits {
                    until: Some(nine() + until),
                    ..Limits::default()
                };
                let summary = drivers::run(&mut net, mode, limits).unwrap();
                assert_eq!(
                    rang.try_iter().collect::<Vec<_>>(),
                    [nine() + secs(1)],
                    "{case}"
                );
                assert!(summary.quiesced, "{case}: still");

                let hand = ManualTime::new(nine());
                let (net, looked, rang) = build(
                    Clock::simulated(nine()).rate(1.0).source(hand.clone()),
                    in_the_round.then(|| (hand.clone(), until)),
                );
                let by_test = (!in_the_round).then_some(&hand);
                let (summary, net) = run_moved_to_until(net, looked, by_test, mode, until);
                let summary = summary.unwrap();
                assert_eq!(
                    rang.try_iter().collect::<Vec<_>>(),
                    [nine() + until],
                    "{case}: at until"
                );
                assert_eq!(
                    (summary.quiesced, summary.waiting, summary.counts.launched),
                    (true, None, 1),
                    "{case}"
                );
                assert_eq!(net.now(), nine() + until, "{case}");
            }
        }
    }
}

/// On a clock that moves, a run given `until` that is never at rest
/// launches nothing once `until` has passed while a firing held it, and
/// ends as a limit ends it, nothing having come due by then: `Tick`,
/// inline, can always fire, and moves the clock's source on ten seconds
/// each time it does, so it launches at nine, at 10 and at 20 seconds on,
/// and the third passes `until`, 25. The fuse is there should the run not
/// end.
#[test]
fn on_a_moving_clock_a_busy_run_ends_as_the_firing_that_passes_until_lands() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let p = b.place::<u32>("P");
        b.seed(p, [1]);
        let ticks = hand.clone();
        b.transition(
            "Tick",
            (TakeArc::new(p).named("x"),),
            (p.named("y").passing_on("x"),),
            move |x: Lent<u32>| {
                ticks.move_on(secs(10));
                (x.pass_on(),)
            },
        )
        .inline();
        let mut net = b.build().unwrap();
        net.record_events(true);
        let limits = Limits {
            until: Some(nine() + secs(25)),
            stop_after_n_firings: Some(10),
            ..Limits::default()
        };
        let summary = within_patience("the run", move || {
            let summary = drivers::run(&mut net, mode, limits);
            (summary, net)
        });
        let (summary, mut net) = summary;
        let summary = summary.unwrap();
        let at: Vec<SystemTime> = launches(net.drain_events())
            .into_iter()
            .map(|(launched_at, _)| launched_at)
            .collect();
        assert_eq!(at, [0, 10, 20].map(|at| nine() + secs(at)), "{mode:?}");
        assert_eq!(
            (summary.counts.launched, summary.quiesced, summary.waiting),
            (3, false, None),
            "{mode:?}"
        );
        assert_eq!(net.now(), nine() + secs(30), "{mode:?}");
    }
}

/// On a clock that moves, a run given `until` lands what is in flight as
/// the clock reads `until` and ends at rest when nothing more can launch,
/// as a run on a clock that stands still ends: `Dry`, on a thread, waits at
/// a gate, which the test opens once the clock's source has moved on to
/// `until`.
#[test]
fn on_a_moving_clock_a_run_lands_what_is_in_flight_at_until_and_ends_at_rest() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let gate = Gate::new();
        let held = gate.clone();
        let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let rack = b.place::<u32>("Rack");
        b.seed(rack, [1]);
        b.transition(
            "Dry",
            (TakeArc::new(rack).named("pot"),),
            (),
            move |_: Lent<u32>| held.pass(),
        );
        let mut net = b.build().unwrap();
        let running = thread::spawn(move || {
            let limits = Limits {
                until: Some(nine() + secs(1)),
                ..Limits::default()
            };
            drivers::run(&mut net, mode, limits)
        });
        gate.arrivals(1);
        hand.move_on(secs(1));
        gate.open();
        let summary = within_patience("the run", move || running.join())
            .unwrap()
            .unwrap();
        assert_eq!(
            (summary.quiesced, summary.waiting, summary.counts.landed),
            (true, None, 1),
            "{mode:?}"
        );
    }
}

/// Where `Dry` is, for [`a_function_past_its_limit_at_until_fails_on_either_clock`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drying {
    /// In the net run.
    Here,
    /// In the subnet of `Desk`.
    Subnet,
    /// In the net of a token at rest in the passive place `Kilns`,
    /// launched there before the run.
    Passive,
}

/// A transition function still running once its real-time limit has passed
/// when a run reaches `until` fails its firing, timed out, on a clock that moves
/// as on one that stands still: `Dry`, on a thread, of a limit of 10 ms,
/// waits at a gate; the test moves the source of real time, the clock's,
/// on a second, to `until`. In the net run, in a subnet and in a passive
/// place's net, in either mode.
#[test]
fn a_function_past_its_limit_at_until_fails_on_either_clock() {
    for drying in [Drying::Here, Drying::Subnet, Drying::Passive] {
        for mode in MODES {
            for moves in [false, true] {
                let case = format!("{drying:?}, {mode:?}, moves {moves}");
                let hand = ManualTime::new(nine());
                let gate = Gate::new();
                let clock = Clock::simulated(nine()).source(hand.clone());
                let clock = if moves { clock.rate(1.0) } else { clock };
                let dry = |b: &mut NetBuilder| {
                    let rack = b.place::<u32>("Rack");
                    b.seed(rack, [1]);
                    let held = gate.clone();
                    b.transition(
                        "Dry",
                        (TakeArc::new(rack).named("pot"),),
                        (),
                        move |_: Lent<u32>| held.pass(),
                    )
                    .real_time_limit(Duration::from_millis(10))
                    .id()
                };
                let mut b = going_by(clock);
                let mut net = match drying {
                    Drying::Here => {
                        dry(&mut b);
                        b.build().unwrap()
                    }
                    Drying::Subnet => {
                        let mut kiln = NetBuilder::new();
                        dry(&mut kiln);
                        b.subnet_place("Desk", kiln.build().unwrap());
                        b.build().unwrap()
                    }
                    Drying::Passive => {
                        let mut kiln = NetBuilder::new();
                        let id = dry(&mut kiln);
                        let kilns = b.place_nested::<Net>("Kilns");
                        b.stepping(kilns, Stepping::Passive);
                        b.seed(kilns, [kiln.build().unwrap()]);
                        let mut net = b.build().unwrap();
                        let token = net.tokens(kilns.id()).next().unwrap().0;
                        net.nested_scope(kilns.id(), token, |nets| {
                            nets[0].1.fire(id).unwrap();
                        })
                        .unwrap();
                        net
                    }
                };
                let running = thread::spawn(move || {
                    let limits = Limits {
                        until: Some(nine() + secs(1)),
                        ..Limits::default()
                    };
                    drivers::run(&mut net, mode, limits)
                });
                gate.arrivals(1);
                hand.move_on(secs(1));
                let ended = within_patience("the run", move || running.join()).unwrap();
                gate.open();
                match ended {
                    Err(DriverError::FiringFailed { error, .. }) => {
                        assert_eq!(
                            (error.kind, &*error.name),
                            (petritype::FailureKind::TimedOut, "Dry"),
                            "{case}"
                        );
                    }
                    other => panic!("{case}: {other:?}"),
                }
            }
        }
    }
}

// ----- advance -----------------------------------------------------------------------

/// On a clock that stands still, `advance` counts a timed transition among
/// what is due: it goes to its due instant and no further, and is refused
/// while the transition is due and has not been chosen, whatever holds it
/// up. It has happened once the transition is chosen to fire, or stops
/// being enabled.
#[test]
fn advance_is_refused_while_a_timed_transition_is_due_and_not_chosen() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = still();
    let ring = with_token(&mut b, "Ring")
        .timing(Timing::after(secs(10)))
        .id();
    let rush = b.place::<u32>("Rush");
    b.seed(rush, [1]);
    let urgent = b
        .transition(
            "Urgent",
            (TakeArc::new(rush).named("rush"),),
            (),
            move |_: Lent<u32>| {
                held.pass();
            },
        )
        .priority(2.0)
        .timing(Timing::after(secs(10)))
        .id();
    let mut net = b.build().unwrap();
    let refused = |net: &mut Net, by: Duration| match net.advance_by(by) {
        Err(NetError::DueFirst(due)) => due,
        other => panic!("due first, not {other:?}"),
    };
    let due = refused(&mut net, secs(11));
    assert_eq!(
        (due.net, due.transition, due.due),
        (net.id(), ring, nine() + secs(10))
    );
    let said = due.to_string();
    assert!(
        said.contains(
            "\"Ring\" is due to fire at 2027-01-15T09:00:10.000Z, before the instant asked"
        ),
        "{said}"
    );
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    let said = refused(&mut net, Duration::from_millis(1)).to_string();
    assert!(
        said.contains("the clock's reading, and has not been chosen"),
        "{said}"
    );
    assert!(matches!(net.advance(), Err(NetError::DueFirst(_))));
    let urging = net.fire(urgent).unwrap().unwrap();
    assert_eq!(
        refused(&mut net, Duration::from_millis(1)).transition,
        ring,
        "held up by Urgent in flight, Ring is due all the same"
    );
    gate.open();
    net.wait(&[urging]).unwrap();
    net.fire(ring).unwrap().unwrap();
    assert!(
        matches!(net.advance(), Err(NetError::NothingDue)),
        "it happened"
    );
    assert_eq!(net.advance_by(secs(5)).unwrap(), nine() + secs(15));

    // Stopping being enabled, it happened too.
    let mut b = still();
    let send = with_token(&mut b, "Send")
        .timing(Timing::after(secs(10)))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    net.switch_off(send).unwrap();
    assert_eq!(net.advance_by(secs(5)).unwrap(), nine() + secs(15));
}

/// What is due is looked for across the tree: a timed transition in a
/// subnet holds `advance` back, named with its net.
#[test]
fn a_timed_transition_inside_is_due_too() {
    let mut b = still();
    let bay = b.subnet_place("Bay", timed_net("Inner", secs(10))).id();
    let mut net = b.build().unwrap();
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    let inside = net.subnet(bay).unwrap().id();
    assert!(matches!(
        net.advance(),
        Err(NetError::DueFirst(due)) if due.net == inside && due.transition == TransitionId::new(0)
    ));
}

/// On a clock that moves, `advance` is never refused for what is due: what
/// it passes is late, and fires late.
#[test]
fn on_a_moving_clock_advance_passes_what_is_due() {
    let hand = ManualTime::new(nine());
    let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let ring = with_token(&mut b, "Ring")
        .timing(Timing::after(secs(10)))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.advance_by(secs(25)).unwrap(), nine() + secs(25));
    let firing = net.fire(ring).unwrap().unwrap();
    assert_eq!(firing.due_at(), Some(nine() + secs(10)));
    assert_eq!(firing.launched_at(), Some(nine() + secs(25)));
}

/// A run that goes on, on a clock that moves, whose program moves the
/// clock's source to a due instant in `each_round`, fires what came due in
/// its next round: it wakes for what came due since it last looked, not
/// only for what is due later.
#[test]
fn a_run_whose_program_moves_the_clock_to_a_due_instant_fires_it() {
    for mode in MODES {
        let hand = ManualTime::new(nine());
        let mut b = going_by(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        with_token(&mut b, "Ring").timing(Timing::after(secs(10)));
        let mut net = b.build().unwrap();
        let signal = RunSignal::new();
        let run_signal = signal.clone();
        let running = thread::spawn(move || {
            let _deadline = Deadline::on(&run_signal);
            let mut calls = 0;
            drivers::run_indefinitely(&mut net, mode, None, &run_signal, |net| {
                calls += 1;
                if net.counts().landed == 1 {
                    run_signal.stop();
                } else if calls == 2 {
                    hand.move_on(secs(10));
                }
            })
        });
        let summary = running.join().unwrap().unwrap();
        assert_eq!(summary.counts.launched, 1, "{mode:?}");
    }
}
