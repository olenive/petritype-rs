//! Every reading of real time the engine makes for a net goes through the
//! source of that net's clock: the real-time limit and the time a
//! transition function has left of it, the waits of `wait` and of the
//! drivers for a limit, and the pace of an endless run. With a
//! `ManualTime`, a wait for a time wakes when the source is moved and
//! sleeps for no real time of its own: a limit of an hour runs out the
//! moment the test moves the source an hour on. A test that read the
//! machine's clock instead would wait an hour, and fail after `PATIENCE`.

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal};
use petritype::{
    AskFiring, Clock, FailureKind, FiringInfo, Launch, Lent, ManualTime, Net, NetBuilder, Outcome,
    TakeArc, TransitionId,
};

use crate::support;
use support::gate::{Deadline, Gate, PATIENCE};

const HOUR: Duration = Duration::from_secs(3_600);

const ROOM: Launch = Launch {
    threads: std::num::NonZeroUsize::new(4),
    wait: false,
};

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// `Job -Work-> Done`, one job, `Work`'s transition function waiting at
/// `gate` and handing its firing out on `told`, limited to an hour; the
/// net's clock reads `hand`.
fn workshop(hand: &ManualTime, gate: &Gate, told: mpsc::Sender<FiringInfo>) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let job = b.place::<u32>("Job");
    let done = b.place::<u32>("Done");
    b.seed(job, [1]);
    let gate = gate.clone();
    let work = b
        .transition(
            "Work",
            (TakeArc::new(job).named("job"), AskFiring),
            (done.named("done").passing_on("job"),),
            move |n: Lent<u32>, firing: FiringInfo| {
                let _ = told.send(firing);
                gate.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(HOUR)
        .id();
    (b.build().unwrap(), work)
}

/// The limit counts on the source: the firing has its time until the
/// source has moved past it, whatever the machine's clock did, and then
/// fails as timed out at the net's next look.
#[test]
fn a_limit_counts_on_the_source() {
    let (hand, gate) = (ManualTime::new(start()), Gate::new());
    let (told, _heard) = mpsc::channel();
    let (mut net, work) = workshop(&hand, &gate, told);
    let firing = net.fire_with(work, ROOM).unwrap().expect("named");
    gate.arrivals(1);
    hand.move_on(HOUR - Duration::from_millis(1));
    assert!(net.catch_up().unwrap().is_empty(), "a millisecond left");
    hand.move_on(Duration::from_millis(1));
    let ended = net.catch_up().unwrap();
    assert_eq!(ended.len(), 1);
    assert!(matches!(
        firing.outcome(),
        Some(Outcome::Failed(failed)) if failed.kind == FailureKind::TimedOut
    ));
    gate.open();
}

/// A transition function reads the time it has left on the source, and the
/// instant of its launch on the clock.
#[test]
fn a_transition_function_reads_its_time_left_on_the_source() {
    let (hand, gate) = (ManualTime::new(start()), Gate::new());
    let (told, heard) = mpsc::channel();
    let (mut net, work) = workshop(&hand, &gate, told);
    let firing = net.fire_with(work, ROOM).unwrap().expect("named");
    let info = heard.recv_timeout(PATIENCE).expect("the function starts");
    assert_eq!(info.real_time_left(), HOUR);
    assert_eq!(Some(info.launched_at()), firing.launched_at());
    assert_eq!(info.launched_at(), start());
    hand.move_on(Duration::from_secs(600));
    assert_eq!(info.real_time_left(), HOUR - Duration::from_secs(600));
    assert!(!info.abandoned());
    hand.move_on(HOUR);
    assert_eq!(info.real_time_left(), Duration::ZERO);
    assert!(info.abandoned(), "its time is up by the source");
    gate.open();
    let _ = net.wait(&[firing]);
}

/// `wait` for a firing whose transition function is out waits for its limit
/// on the source: moving the source past it wakes the wait, which fails the
/// firing as timed out.
#[test]
fn a_wait_wakes_when_its_source_is_moved() {
    let (hand, gate) = (ManualTime::new(start()), Gate::new());
    let (told, _heard) = mpsc::channel();
    let (mut net, work) = workshop(&hand, &gate, told);
    let firing = net.fire_with(work, ROOM).unwrap().expect("named");
    gate.arrivals(1);
    let (ended, came) = mpsc::channel();
    let waiting = thread::spawn(move || {
        let waited = net.wait(&[firing]);
        let _ = ended.send(waited.map(|waited| waited[0].clone()));
    });
    hand.move_on(HOUR);
    let waited = came
        .recv_timeout(PATIENCE)
        .expect("the wait woke as the source moved")
        .unwrap();
    assert!(matches!(
        waited.into_outcome(),
        Some(Outcome::Failed(failed)) if failed.kind == FailureKind::TimedOut
    ));
    gate.open();
    waiting.join().unwrap();
}

/// A run, in either mode, waits for its firings' limits on the source:
/// moving the source past one wakes it, and the firing fails.
#[test]
fn a_run_wakes_when_its_source_is_moved() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (hand, gate) = (ManualTime::new(start()), Gate::new());
        let (told, _heard) = mpsc::channel();
        let (mut net, _) = workshop(&hand, &gate, told);
        let (ended, came) = mpsc::channel();
        let running = thread::spawn(move || {
            let _ = ended.send(drivers::run(&mut net, mode, Limits::default()));
        });
        gate.arrivals(1);
        hand.move_on(HOUR);
        let ran = came
            .recv_timeout(PATIENCE)
            .expect("the run woke as the source moved");
        assert!(
            matches!(&ran, Err(DriverError::FiringFailed { error, .. }) if error.kind == FailureKind::TimedOut),
            "{mode:?}: {ran:?}"
        );
        gate.open();
        running.join().unwrap();
    }
}

/// The pace of an endless run counts on the source: a round woken by input
/// during the pace comes once the source has moved the pace on.
#[test]
fn a_pace_counts_on_the_source() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let hand = ManualTime::new(start());
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let mut net = b.build().unwrap();
        let signal = RunSignal::new();
        let (each, rounds) = mpsc::channel();
        let run_signal = signal.clone();
        let running = thread::spawn(move || {
            let _deadline = Deadline::on(&run_signal);
            drivers::run_indefinitely(&mut net, mode, Some(HOUR), &run_signal, |_| {
                let _ = each.send(());
            })
        });
        let round = || rounds.recv_timeout(PATIENCE).expect("a round");
        round();
        // Input: a round takes it, and its pace of an hour follows.
        signal.wake();
        round();
        // Input again, while the pace runs: taken once the pace is out.
        signal.wake();
        hand.move_on(HOUR);
        round();
        signal.stop();
        running.join().unwrap().unwrap();
    }
}
