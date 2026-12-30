//! Declared tries for a firing, and what follows its failure: one test per
//! example of the rules, each on the net `Till`, a place `Orders`, a
//! transition `Charge` that takes one order, and a place `Paid`, its clock
//! simulated and standing still unless said, so that every instant is exact.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    BuildError, Clock, Event, FailureKind, Launch, Lent, ManualTime, Named, Net, NetBuilder,
    NetError, Outcome, PlaceRef, Placement, PlacementFunction, Reach, TakeArc, Timing,
    TimingRefusal, TransitionBuilder, TransitionId, Waited,
};

use crate::support;
use support::gate::{Gate, PATIENCE, Returns, meet, patiently, within_patience};

/// 2027-01-15T08:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn millis(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// What a declined charge fails with: the number of the call.
#[derive(Debug)]
struct Declined(u32);

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "declined on call {}", self.0)
    }
}

impl std::error::Error for Declined {}

/// The net `Till`, its handles, and how many times `Charge`'s function was
/// called.
struct Till {
    net: Net,
    orders: PlaceRef<u32>,
    paid: PlaceRef<u32>,
    charge: TransitionId,
    calls: Arc<AtomicU32>,
}

/// `Till` with one order, `Charge` declining the calls `plan` says, in
/// order, and charging once it runs out; `on_net` declares on the net
/// before `Charge`, `on_charge` on `Charge`.
fn till(
    plan: &[bool],
    clock: Clock,
    on_net: impl FnOnce(&mut NetBuilder),
    on_charge: impl FnOnce(&mut TransitionBuilder<'_>),
) -> Till {
    let mut b = NetBuilder::new();
    b.clock(clock);
    b.exposed();
    on_net(&mut b);
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let calls = Arc::new(AtomicU32::new(0));
    let plan = Arc::new(Mutex::new(plan.iter().copied().collect::<VecDeque<bool>>()));
    let (counted, planned) = (Arc::clone(&calls), Arc::clone(&plan));
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid"),),
        move |order: Lent<u32>| {
            let call = counted.fetch_add(1, Ordering::SeqCst) + 1;
            if planned.lock().unwrap().pop_front().unwrap_or(true) {
                Ok((*order,))
            } else {
                Err(Declined(call))
            }
        },
    );
    on_charge(&mut charge);
    let charge = charge.id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Till {
        net,
        orders,
        paid,
        charge,
        calls,
    }
}

/// `Till` on a clock that stands still.
fn still(
    plan: &[bool],
    on_net: impl FnOnce(&mut NetBuilder),
    on_charge: impl FnOnce(&mut TransitionBuilder<'_>),
) -> Till {
    till(plan, Clock::simulated(nine()), on_net, on_charge)
}

fn nothing(_: &mut NetBuilder) {}

/// Milliseconds since nine.
fn at(time: SystemTime) -> u128 {
    time.duration_since(nine()).unwrap().as_millis()
}

/// What the net told since last asked, of the firings' lives and switches,
/// in short words.
fn told(net: &mut Net) -> Vec<String> {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Launched { .. } => Some("launched".to_owned()),
            Event::TryFailed {
                try_number,
                kind,
                error,
                next_try_at,
                abandoned,
                ..
            } => Some(format!(
                "try_failed {try_number} {kind:?} ({error}) next at {}{}",
                at(next_try_at),
                if abandoned { " abandoned" } else { "" }
            )),
            Event::TryLaunched {
                try_number,
                launched_at,
                ..
            } => Some(format!("try_launched {try_number} at {}", at(launched_at))),
            Event::Landed { .. } => Some("landed".to_owned()),
            Event::Failed { kind, error, .. } => Some(format!("failed {kind:?} ({error})")),
            Event::Switched { switched_on, .. } => Some(format!(
                "switched {}",
                if switched_on { "on" } else { "off" }
            )),
            Event::FunctionReturned { .. } => Some("function_returned".to_owned()),
            _ => None,
        })
        .collect()
}

/// The firing waited for, handed back as the wait left it.
fn wait(net: &mut Net, firing: &petritype::Firing) -> Waited {
    net.wait(std::slice::from_ref(firing))
        .unwrap()
        .pop()
        .unwrap()
}

#[test]
fn a_firing_with_one_try_fails_as_before() {
    let mut till = still(&[false], nothing, |_| {});
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    let waited = wait(&mut till.net, &firing);
    assert_eq!(
        waited.failure().map(|failed| failed.kind),
        Some(FailureKind::TransitionFunction)
    );
    assert_eq!(
        told(&mut till.net),
        ["launched", "failed TransitionFunction (declined on call 1)"]
    );
    assert_eq!(till.net.count(till.orders.id()), 1, "the order is back");
    let (_, info) = till.net.transitions().next().unwrap();
    assert_eq!(info.tries, 1);
    assert_eq!(info.wait_between_tries, None);

    let mut till = still(&[false], nothing, |_| {});
    let error = drivers::run(&mut till.net, Mode::Sequential, Limits::default()).unwrap_err();
    assert!(
        matches!(&error, DriverError::FiringFailed { error, .. } if error.kind == FailureKind::TransitionFunction),
        "{error}"
    );
}

#[test]
fn a_retry_is_the_same_firing_and_lands() {
    let mut till = still(&[false, false, true], nothing, |charge| {
        charge.tries(3);
    });
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    assert!(matches!(
        wait(&mut till.net, &firing),
        Waited::BetweenTries(_)
    ));
    assert!(firing.is_between_tries());
    assert_eq!(
        told(&mut till.net),
        [
            "launched",
            "try_failed 1 TransitionFunction (declined on call 1) next at 1000"
        ]
    );
    let between = till.net.firings_between_tries();
    assert_eq!(between.len(), 1);
    assert_eq!(
        (
            between[0].firing,
            between[0].try_number,
            at(between[0].next_try_at)
        ),
        (firing.id(), 1, 1000)
    );
    assert!(till.net.firings_in_flight().is_empty());
    assert_eq!(
        till.net.count(till.orders.id()),
        0,
        "the firing keeps its order"
    );
    assert_eq!(till.net.next_due(), Some(nine() + secs(1)));

    till.net.advance().unwrap();
    assert!(matches!(
        wait(&mut till.net, &firing),
        Waited::BetweenTries(_)
    ));
    assert_eq!(
        told(&mut till.net),
        [
            "try_launched 2 at 1000",
            "try_failed 2 TransitionFunction (declined on call 2) next at 3000"
        ]
    );
    assert_eq!(
        till.net.count(till.orders.id()),
        0,
        "the firing keeps its order"
    );

    till.net.advance().unwrap();
    assert_eq!(till.net.now(), nine() + secs(3));
    assert!(wait(&mut till.net, &firing).landed());
    assert_eq!(told(&mut till.net), ["try_launched 3 at 3000", "landed"]);
    let counts = till.net.transition_counts(till.charge);
    assert_eq!(
        (
            counts.reserved,
            counts.launched,
            counts.landed,
            counts.failed
        ),
        (1, 1, 1, 0)
    );
    assert_eq!(till.net.count(till.paid.id()), 1);
    assert_eq!(till.calls.load(Ordering::SeqCst), 3);
}

#[test]
fn the_last_try_fails_the_firing_and_ends_a_run() {
    let mut till = still(&[false, false, false], nothing, |charge| {
        charge.tries(3);
    });
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    wait(&mut till.net, &firing);
    till.net.advance().unwrap();
    wait(&mut till.net, &firing);
    till.net.advance().unwrap();
    let failed = wait(&mut till.net, &firing);
    assert_eq!(
        failed
            .failure()
            .map(|failed| (failed.kind, failed.error.to_string())),
        Some((
            FailureKind::TransitionFunction,
            "declined on call 3".to_owned()
        ))
    );
    assert_eq!(
        told(&mut till.net),
        [
            "launched",
            "try_failed 1 TransitionFunction (declined on call 1) next at 1000",
            "try_launched 2 at 1000",
            "try_failed 2 TransitionFunction (declined on call 2) next at 3000",
            "try_launched 3 at 3000",
            "failed TransitionFunction (declined on call 3)"
        ]
    );
    assert_eq!(till.net.count(till.orders.id()), 1, "the order is back");
    assert_eq!(till.net.transition_counts(till.charge).failed, 1);

    // A run ends with it, given an instant to move the clock to on the way.
    let mut till = still(&[false, false, false], nothing, |charge| {
        charge.tries(3);
    });
    let limits = Limits {
        until: Some(nine() + secs(60)),
        ..Limits::default()
    };
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut till_again = still(&[false, false, false], nothing, |charge| {
            charge.tries(3);
        });
        let error = drivers::run(&mut till_again.net, mode, limits).unwrap_err();
        assert!(
            matches!(&error, DriverError::FiringFailed { error, .. }
                if error.error.to_string() == "declined on call 3"),
            "{mode:?}: {error}"
        );
        assert_eq!(till_again.net.now(), nine() + secs(3), "{mode:?}");
    }
    drop(till.net.drain_events());
}

#[test]
fn a_wait_of_nothing_tries_again_in_the_same_call() {
    let mut till = still(&[false, true], nothing, |charge| {
        charge
            .tries(3)
            .wait_between_tries(Timing::after(Duration::ZERO));
    });
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    assert!(wait(&mut till.net, &firing).landed(), "in the one wait");
    assert_eq!(
        told(&mut till.net),
        [
            "launched",
            "try_failed 1 TransitionFunction (declined on call 1) next at 0",
            "try_launched 2 at 0",
            "landed"
        ]
    );

    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut till = still(&[false, true], nothing, |charge| {
            charge
                .tries(3)
                .wait_between_tries(Timing::after(Duration::ZERO));
        });
        let summary = drivers::run(&mut till.net, mode, Limits::default()).unwrap();
        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(till.net.count(till.paid.id()), 1, "{mode:?}");
        assert_eq!(till.net.now(), nine(), "{mode:?}: the clock never moved");
    }
}

/// `Till` whose first try holds its function until the test lets it go,
/// with 2 tries, a real-time limit of 50 ms on the source `hand`,
/// `switched_off_when_failed` where `declared`, and its calls counted: the
/// net, `Charge`, the barrier the first try's start meets, the one that
/// lets it go, and the count.
type Held = (
    Net,
    TransitionId,
    Arc<Barrier>,
    Arc<Barrier>,
    Arc<AtomicU32>,
);

fn held_till(hand: &ManualTime, declared: bool) -> Held {
    held_till_with(hand, |charge| {
        charge.switched_off_when_failed(declared);
    })
}

/// [`held_till`], `declare` declaring on `Charge` in place of its switch.
fn held_till_with(hand: &ManualTime, declare: impl FnOnce(&mut TransitionBuilder<'_>)) -> Held {
    let (started, gate) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    let (starts, held) = (Arc::clone(&started), Arc::clone(&gate));
    let calls = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&calls);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).source(hand.clone()));
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid"),),
        move |order: Lent<u32>| {
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                starts.wait();
                held.wait();
            }
            (*order,)
        },
    );
    charge.tries(2).real_time_limit(millis(50));
    declare(&mut charge);
    let charge = charge.id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    (net, charge, started, gate, calls)
}

/// The words a run ends with.
fn still_running(error: &DriverError) -> &petritype::FunctionStillRunning {
    match error {
        DriverError::FunctionStillRunning { error, .. } => error,
        other => panic!("a function still running, not {other}"),
    }
}

/// Example 5, by the program's own calls: a catch-up leaves the try due
/// while the function runs; once it has returned, the try launches with
/// the whole limit.
#[test]
fn a_try_past_its_real_time_limit_has_the_whole_limit_once_its_function_returned() {
    let hand = ManualTime::new(nine());
    let (mut net, charge, started, gate, calls) = held_till(&hand, false);
    let (returned, heard) = std::sync::mpsc::channel();
    net.wake_on_return(move || {
        let _ = returned.send(());
    });
    let firing = net.fire(charge).unwrap().unwrap();
    meet("the first try's start", &started);
    hand.move_on(millis(60));
    net.catch_up().unwrap();
    assert!(firing.is_between_tries());
    let words = told(&mut net);
    assert_eq!(words.len(), 2, "{words:?}");
    assert!(
        words[1].starts_with("try_failed 1 TimedOut")
            && words[1].ends_with("next at 1000 abandoned"),
        "{words:?}"
    );
    assert_eq!(net.abandoned().len(), 1);

    // Due, the try waits for the abandoned function's return.
    net.advance().unwrap();
    net.catch_up().unwrap();
    assert!(
        firing.is_between_tries(),
        "not launched while its function runs"
    );
    assert!(told(&mut net).is_empty());

    meet("the first try's release", &gate);
    heard
        .recv_timeout(PATIENCE)
        .expect("the abandoned function returns");
    // The function's return is noticed at a call, which launches the try;
    // its limit counts from its own launch, and the source has not moved.
    let waited = patiently("the wait", &mut net, move |net| wait(net, &firing));
    assert!(matches!(waited, Waited::Ended(Outcome::Landed { .. })));
    assert_eq!(
        told(&mut net),
        ["function_returned", "try_launched 2 at 1000", "landed"]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

/// A run waits for the return of the function of a try abandoned at its
/// real-time limit, its firing between tries, rather than stop.
/// Tells `heard` each time `net` tells an event `which` picks.
fn hear(net: &mut Net, which: fn(&Event) -> bool) -> std::sync::mpsc::Receiver<()> {
    let (tell, heard) = std::sync::mpsc::channel();
    let tell = Mutex::new(tell);
    net.observe(move |event, _, _| {
        if which(event) {
            let _ = tell.lock().unwrap().send(());
        }
    });
    heard
}

/// Example 5: a run that needs to launch while the function of a try past
/// its limit runs, its transition not switched off when its firing fails,
/// ends with the function still running; the firing stays between tries,
/// and once the function has returned a new run launches the second try,
/// which has the whole limit.
#[test]
fn a_try_past_its_real_time_limit_is_tried_again_after_its_function_returns() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let hand = ManualTime::new(nine());
        let (mut net, _, started, gate, calls) = held_till(&hand, false);
        let heard = hear(&mut net, |event| matches!(event, Event::TryFailed { .. }));
        let (returned, home) = std::sync::mpsc::channel();
        net.wake_on_return(move || {
            let _ = returned.send(());
        });
        let mover = hand.clone();
        let helper = std::thread::spawn(move || {
            started.wait();
            mover.move_on(millis(60));
            heard.recv_timeout(PATIENCE).expect("the first try fails");
        });
        let limits = Limits {
            until: Some(nine() + secs(5)),
            ..Limits::default()
        };
        let run = move |net: &mut Net| drivers::run(net, mode, limits);
        let error = patiently("the run", &mut net, run).unwrap_err();
        within_patience("the helper", move || helper.join()).unwrap();
        assert_eq!(still_running(&error).name, "Charge", "{mode:?}");
        assert_eq!(net.firings_between_tries().len(), 1, "{mode:?}");
        meet("the first try's release", &gate);
        home.recv_timeout(PATIENCE)
            .expect("the abandoned function returns");
        let summary = patiently("the run", &mut net, run).unwrap();
        assert_eq!(summary.counts.landed, 1, "{mode:?}");
        assert_eq!(calls.load(Ordering::SeqCst), 2, "{mode:?}");
        let words = told(&mut net);
        assert!(
            words
                .iter()
                .any(|word| word.ends_with("next at 1000 abandoned")),
            "{mode:?}: {words:?}"
        );
        assert!(
            words.ends_with(&["try_launched 2 at 1000".to_owned(), "landed".to_owned()]),
            "{mode:?}: {words:?}"
        );
    }
}

/// Example 20: as example 5, its transition switched off when its firing
/// fails: the run waits for the function's return, then launches the
/// second try.
#[test]
fn a_run_waits_for_a_function_whose_transition_is_switched_off_when_failed() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let hand = ManualTime::new(nine());
        let (mut net, _, started, gate, calls) = held_till(&hand, true);
        let heard = hear(&mut net, |event| matches!(event, Event::TryFailed { .. }));
        let helper = std::thread::spawn(move || {
            started.wait();
            hand.move_on(millis(60));
            heard.recv_timeout(PATIENCE).expect("the first try fails");
            gate.wait();
        });
        let limits = Limits {
            until: Some(nine() + secs(5)),
            ..Limits::default()
        };
        let summary = patiently("the run", &mut net, move |net| {
            drivers::run(net, mode, limits)
        })
        .unwrap();
        within_patience("the helper", move || helper.join()).unwrap();
        assert_eq!(summary.counts.landed, 1, "{mode:?}");
        assert_eq!(summary.counts.failed, 0, "{mode:?}");
        assert_eq!(calls.load(Ordering::SeqCst), 2, "{mode:?}");
        let words = told(&mut net);
        assert!(
            words
                .iter()
                .any(|word| word.ends_with("next at 1000 abandoned")),
            "{mode:?}: {words:?}"
        );
        // The function's return is told before the try it allows.
        assert!(
            words.ends_with(&[
                "function_returned".to_owned(),
                "try_launched 2 at 1000".to_owned(),
                "landed".to_owned()
            ]),
            "{mode:?}: {words:?}"
        );
    }
}

/// A wait for a firing whose try is due and whose last try's function
/// still runs: the function still running, where its transition is not
/// switched off when its firing fails; else it waits for the return.
#[test]
fn a_wait_for_a_due_try_follows_the_declaration() {
    for declared in [false, true] {
        let hand = ManualTime::new(nine());
        let (mut net, charge, started, gate, _) = held_till(&hand, declared);
        let firing = net.fire(charge).unwrap().unwrap();
        meet("the first try's start", &started);
        hand.move_on(millis(60));
        net.catch_up().unwrap();
        net.advance().unwrap();
        net.catch_up().unwrap();
        assert!(firing.is_between_tries(), "{declared}: the try is left due");
        if declared {
            let opener = std::thread::spawn(move || gate.wait());
            let waited = patiently("the wait", &mut net, move |net| wait(net, &firing));
            assert!(waited.landed(), "waited for the return");
            within_patience("the opener", move || opener.join()).unwrap();
        } else {
            assert!(matches!(
                net.wait(std::slice::from_ref(&firing)),
                Err(NetError::FunctionStillRunning(_))
            ));
            meet("the first try's release", &gate);
        }
    }
}

/// `Charge`, whose function holds until the test lets it go, with a
/// real-time limit of 50 ms on `hand`, switched off when its firing fails
/// where `declared`, and of priority 1; and `Refund`, of priority 0,
/// enabled all along, which it holds back while in flight, and which notes
/// whether `Charge`'s function had returned when its own ran.
fn charge_and_refund(hand: &ManualTime, declared: bool) -> (Net, Arc<Barrier>, Arc<Barrier>) {
    charge_and_refund_noting(hand, declared, Arc::default())
}

/// [`charge_and_refund`], `Refund` noting in `saw` whether `Charge`'s
/// function had returned when its own ran.
fn charge_and_refund_noting(
    hand: &ManualTime,
    declared: bool,
    saw: Arc<Mutex<Option<bool>>>,
) -> (Net, Arc<Barrier>, Arc<Barrier>) {
    let (started, gate) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    let (starts, held) = (Arc::clone(&started), Arc::clone(&gate));
    let returned = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (charged, looked) = (Arc::clone(&returned), returned);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).source(hand.clone()));
    let orders = b.place::<u32>("Orders");
    let refunds = b.place::<u32>("Refunds");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    b.seed(refunds, [2]);
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid"),),
        move |order: Lent<u32>| {
            starts.wait();
            held.wait();
            charged.store(true, Ordering::SeqCst);
            (*order,)
        },
    )
    .real_time_limit(millis(50))
    .switched_off_when_failed(declared)
    .priority(1.0);
    b.transition(
        "Refund",
        (TakeArc::new(refunds).named("refund"),),
        (paid.named("paid"),),
        move |refund: Lent<u32>| {
            *saw.lock().unwrap() = Some(looked.load(Ordering::SeqCst));
            (*refund,)
        },
    );
    let mut net = b.build().unwrap();
    net.record_events(true);
    (net, started, gate)
}

/// Example 21: a function past its limit, its transition switched off when
/// its firing fails: the firing fails as timed out and its transition is
/// switched off, the run waits for the function's return, then fires
/// `Refund`, and ends without error.
#[test]
fn a_run_waits_for_a_failed_firings_function_then_fires_what_is_enabled() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let hand = ManualTime::new(nine());
        let saw: Arc<Mutex<Option<bool>>> = Arc::default();
        let (mut net, started, gate) = charge_and_refund_noting(&hand, true, Arc::clone(&saw));
        let heard = hear(&mut net, |event| matches!(event, Event::Failed { .. }));
        let helper = std::thread::spawn(move || {
            started.wait();
            hand.move_on(millis(60));
            heard.recv_timeout(PATIENCE).expect("Charge fails");
            gate.wait();
        });
        let run = move |net: &mut Net| drivers::run(net, mode, Limits::default());
        let summary = patiently("the run", &mut net, run).unwrap();
        within_patience("the helper", move || helper.join()).unwrap();
        assert!(summary.quiesced, "{mode:?}");
        let words = told(&mut net);
        let failed = words
            .iter()
            .position(|word| word.starts_with("failed TimedOut"));
        assert!(failed.is_some(), "{mode:?}: {words:?}");
        // The function's return is told before the launch it allows.
        assert_eq!(
            words[failed.unwrap() + 1..],
            ["switched off", "function_returned", "launched", "landed"],
            "{mode:?}"
        );
        assert_eq!(
            *saw.lock().unwrap(),
            Some(true),
            "{mode:?}: Refund ran once Charge's function had returned"
        );
    }
}

/// A receipt whose drop takes 20 ms: a result that comes back late keeps
/// its transition function's thread that long after its function has
/// returned.
#[derive(Clone, Debug)]
struct SlowReceipt;

impl Drop for SlowReceipt {
    fn drop(&mut self) {
        std::thread::sleep(millis(20));
    }
}

/// Example 21 in a concurrent run, `Charge`'s late receipt slow to drop on
/// its transition function's thread: `Refund` launches only once that
/// thread has let go, after `function_returned`, and never between the
/// function's return and then, nor in the pass that finds `Charge` past its
/// limit. Repeated, as where the run finds the limit passed depends on its
/// threads.
#[test]
fn a_launch_waits_for_the_thread_of_a_function_that_returned() {
    for round in 0..5 {
        let hand = ManualTime::new(nine());
        let (started, gate) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        let (starts, held) = (Arc::clone(&started), Arc::clone(&gate));
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()).source(hand.clone()));
        let orders = b.place::<u32>("Orders");
        let refunds = b.place::<u32>("Refunds");
        let receipts = b.place::<SlowReceipt>("Receipts");
        let paid = b.place::<u32>("Paid");
        b.seed(orders, [1]);
        b.seed(refunds, [2]);
        b.transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (receipts.named("receipt"),),
            move |_: Lent<u32>| {
                starts.wait();
                held.wait();
                (SlowReceipt,)
            },
        )
        .real_time_limit(millis(50))
        .switched_off_when_failed(true)
        .priority(1.0);
        b.transition(
            "Refund",
            (TakeArc::new(refunds).named("refund"),),
            (paid.named("paid"),),
            |refund: Lent<u32>| (*refund,),
        );
        let mut net = b.build().unwrap();
        net.record_events(true);
        let heard = hear(&mut net, |event| matches!(event, Event::Failed { .. }));
        let helper = std::thread::spawn(move || {
            started.wait();
            hand.move_on(millis(60));
            heard.recv_timeout(PATIENCE).expect("Charge fails");
            gate.wait();
        });
        let run = |net: &mut Net| drivers::run(net, Mode::Concurrent, Limits::default());
        let summary = patiently("the run", &mut net, run).unwrap();
        within_patience("the helper", move || helper.join()).unwrap();
        assert!(summary.quiesced, "round {round}");
        let words = told(&mut net);
        let failed = words
            .iter()
            .position(|word| word.starts_with("failed TimedOut"));
        assert!(failed.is_some(), "round {round}: {words:?}");
        assert_eq!(
            words[failed.unwrap() + 1..],
            ["switched off", "function_returned", "launched", "landed"],
            "round {round}"
        );
    }
}

/// Example 22: with nothing declared, a function the program's cancel
/// abandoned ends a run that wants to fire `Refund`, as before.
#[test]
fn a_run_ends_beside_a_cancelled_firings_function_as_before() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let hand = ManualTime::new(nine());
        let (mut net, started, gate) = charge_and_refund(&hand, false);
        let firing = net.fire(None).unwrap().unwrap();
        meet("Charge's start", &started);
        assert_eq!(net.cancel_in_flight(), [firing], "{mode:?}");
        let error = drivers::run(&mut net, mode, Limits::default()).unwrap_err();
        assert_eq!(still_running(&error).name, "Charge", "{mode:?}");
        meet("Charge's release", &gate);
    }
}

/// Example 23: `Charge` switched off when its firing fails and `Audit` and
/// `Weigh` not, each with its function abandoned and running: a run ends
/// with the error, naming `Audit`'s and `Weigh`'s functions, in the order
/// they were abandoned, and not `Charge`'s.
#[test]
fn a_run_names_only_the_functions_it_does_not_wait_for() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let hand = ManualTime::new(nine());
        let started = Arc::new(Barrier::new(4));
        let gate = Arc::new(Barrier::new(4));
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()).source(hand.clone()));
        let orders = b.place::<u32>("Orders");
        let audits = b.place::<u32>("Audits");
        let scales = b.place::<u32>("Scales");
        b.seed(orders, [1, 2]);
        b.seed(audits, [3]);
        b.seed(scales, [4]);
        for (name, place, declared) in [
            ("Charge", orders, true),
            ("Audit", audits, false),
            ("Weigh", scales, false),
        ] {
            let (starts, held) = (Arc::clone(&started), Arc::clone(&gate));
            b.transition(
                name,
                (TakeArc::new(place).named("token"),),
                (),
                move |_: Lent<u32>| {
                    starts.wait();
                    held.wait();
                },
            )
            .real_time_limit(millis(50))
            .switched_off_when_failed(declared);
        }
        let mut net = b.build().unwrap();
        // Three threads, for the three functions at once.
        let three = Launch {
            threads: std::num::NonZeroUsize::new(3),
            wait: false,
        };
        let firings = net.step_with(three).unwrap();
        assert_eq!(firings.len(), 3, "{mode:?}");
        meet("the three starts", &started);
        hand.move_on(millis(60));
        net.catch_up().unwrap();
        assert_eq!(net.abandoned().len(), 3, "{mode:?}");
        let error = drivers::run(&mut net, mode, Limits::default()).unwrap_err();
        let refused = still_running(&error);
        let named: Vec<&str> = std::iter::once(refused)
            .chain(&refused.also)
            .map(|each| each.name.as_str())
            .collect();
        assert_eq!(named, ["Audit", "Weigh"], "{mode:?}");
        let words = refused.to_string();
        assert!(
            words.contains(
                "these functions have not returned, and neither their nets, the nets around \
                 them nor the nets inside them launch anything until they return: the function \
                 of firing 2 of transition \"Audit\", abandoned when its firing ran out of time; \
                 the function of firing 3 of transition \"Weigh\", abandoned when its firing ran \
                 out of time"
            ),
            "{mode:?}: {words}"
        );
        meet("the three releases", &gate);
    }
}

#[test]
fn a_deadline_before_the_next_try_fails_the_firing() {
    let mut till = still(&[false, true], nothing, |charge| {
        charge
            .tries(3)
            .net_time_deadline(Timing::after(millis(500)));
    });
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    assert!(matches!(
        wait(&mut till.net, &firing),
        Waited::BetweenTries(_)
    ));
    assert_eq!(
        till.net.next_due(),
        Some(nine() + millis(500)),
        "the deadline first"
    );
    assert!(
        matches!(till.net.advance_by(secs(1)), Err(NetError::DueFirst(_))),
        "past the deadline"
    );
    till.net.advance().unwrap();
    till.net.catch_up().unwrap();
    assert_eq!(
        firing
            .outcome()
            .and_then(Outcome::failure)
            .map(|failed| failed.kind),
        Some(FailureKind::DeadlinePassed)
    );
    let words = told(&mut till.net);
    assert_eq!(words.len(), 3, "{words:?}");
    assert!(words[2].starts_with("failed DeadlinePassed"), "{words:?}");
    assert_eq!(till.calls.load(Ordering::SeqCst), 1, "no second try");
    assert_eq!(till.net.count(till.orders.id()), 1);
}

/// A deadline that passes while the firing waits between tries, found
/// between them or as its failed try, on a thread, lands after it, leads,
/// `deadline_passed`, and the try goes on after it as its `TryFailed` told
/// it, the error's `later`, as after a failing wait. The try is no cause of
/// the deadline: the deadline's error has no source.
#[test]
fn a_deadline_between_tries_leads_and_the_try_it_ended_is_told_after_it() {
    for inline in [true, false] {
        let mut till = still(&[false, true], nothing, |charge| {
            charge
                .tries(3)
                .wait_between_tries(Timing::after(millis(100)))
                .net_time_deadline(Timing::after(millis(1)));
            if inline {
                charge.inline();
            }
        });
        let returns = Returns::of(&mut till.net);
        let firing = till.net.fire(till.charge).unwrap().unwrap();
        // On a thread, its function has returned and its result waits.
        if !inline {
            returns.next();
        }
        assert_eq!(firing.is_between_tries(), inline);
        till.net.advance_to(nine() + millis(1)).unwrap();
        assert_eq!(till.net.catch_up().unwrap(), std::slice::from_ref(&firing));
        let failed = firing.outcome().and_then(Outcome::failure).unwrap();
        assert_eq!(failed.kind, FailureKind::DeadlinePassed, "inline {inline}");
        let deadline = "firing 1 of transition \"Charge\" had not landed by its net-time \
                        deadline, 2027-01-15T08:00:00.001Z: it was between tries, and its next \
                        try never runs";
        assert_eq!(failed.error.to_string(), deadline, "the deadline leads");
        assert!(
            std::error::Error::source(&*failed.error).is_none(),
            "inline {inline}"
        );
        let tried = failed.later.as_deref().expect("the try follows");
        assert_eq!(tried.kind, FailureKind::TransitionFunction);
        assert_eq!(tried.error.to_string(), "declined on call 1");
        assert!(tried.later.is_none(), "nothing failed after it in its try");
        let both = format!("{deadline}; its try had failed: declined on call 1");
        assert_eq!(failed.error_text(), both);
        assert_eq!(
            told(&mut till.net),
            [
                "launched".to_owned(),
                // Found failed as it lands, at the deadline, on a thread.
                format!(
                    "try_failed 1 TransitionFunction (declined on call 1) next at {}",
                    if inline { 100 } else { 101 }
                ),
                format!("failed DeadlinePassed ({both})")
            ],
            "inline {inline}"
        );
        assert_eq!(till.calls.load(Ordering::SeqCst), 1);
        assert_eq!(till.net.count(till.orders.id()), 1);
    }
}

/// A cancel by the firing's id, or of what is in flight, ends the firing
/// between tries: the cancel leads, `cancelled`, and the try goes on after
/// it as its `TryFailed` told it, of its kind, the error's `later`, as after
/// a failing wait. The cancel's error has no source.
#[test]
fn a_cancel_between_tries_leads_and_the_try_it_ended_is_told_after_it() {
    for kind in [
        FailureKind::TransitionFunction,
        FailureKind::PlacementFunction,
        FailureKind::TimedOut,
    ] {
        for by_id in [true, false] {
            let case = format!("{kind:?}, by its id {by_id}");
            let hand = ManualTime::new(nine());
            let (mut net, charge, orders) = failing_as(kind, &hand, Timing::after(secs(10)));
            let firing = net.fire(charge).unwrap().unwrap();
            assert!(firing.is_between_tries(), "{case}");
            if by_id {
                assert_eq!(net.cancel(firing.id()).unwrap(), firing, "{case}");
            } else {
                assert_eq!(
                    net.cancel_in_flight(),
                    std::slice::from_ref(&firing),
                    "{case}"
                );
            }
            let failed = firing.outcome().and_then(Outcome::failure).unwrap();
            assert_eq!(failed.kind, FailureKind::Cancelled, "{case}");
            assert!(
                std::error::Error::source(&*failed.error).is_none(),
                "{case}"
            );
            let tried = failed.later.as_deref().expect("the try follows");
            assert_eq!(tried.kind, kind, "{case}");
            assert_eq!(tried.error.to_string(), failed_alone(kind), "{case}");
            assert!(tried.later.is_none(), "{case}");
            let both = format!(
                "the firing was cancelled before it landed; its try had failed: {}",
                failed_alone(kind)
            );
            assert_eq!(failed.error_text(), both, "{case}");
            let failures: Vec<String> = told(&mut net)
                .into_iter()
                .filter(|word| word.starts_with("failed") || word.starts_with("try_failed"))
                .collect();
            assert_eq!(
                failures,
                [
                    // Found failed once its function has moved real time on.
                    format!(
                        "try_failed 1 {kind:?} ({}) next at {}",
                        failed_alone(kind),
                        if kind == FailureKind::TimedOut {
                            10_060
                        } else {
                            10_000
                        }
                    ),
                    format!("failed Cancelled ({both})")
                ],
                "{case}"
            );
            assert_eq!(net.count(orders.id()), 1, "{case}");
        }
    }
}

#[test]
fn a_result_that_cannot_be_placed_is_not_tried_again() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    // No output arc of Charge goes into Orders.
    let back = orders.named("back").arc_ref();
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            (|order: Lent<u32>| *order).placement_function("back", move |order: u32| {
                Placement::new().along(&back, order)
            }),
        )
        .tries(3)
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let firing = net.fire(charge).unwrap().unwrap();
    let waited = wait(&mut net, &firing);
    assert_eq!(
        waited.failure().map(|failed| failed.kind),
        Some(FailureKind::Unplaced)
    );
    let words = told(&mut net);
    assert_eq!(words.len(), 2, "{words:?}");
    assert!(words[1].starts_with("failed Unplaced"), "{words:?}");
    assert_eq!(net.count(orders.id()), 1);
}

/// A placement function that panics fails its try of its own kind, which
/// is tried again: the `try_failed` says so, and the next try lands.
#[test]
fn a_placement_function_that_panics_is_tried_again_as_itself() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let calls = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&calls);
    let to_paid = paid.named("paid");
    let along = to_paid.arc_ref();
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (to_paid,),
            (|order: Lent<u32>| *order).placement_function("pay", move |order: u32| {
                if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                    panic!("the till jammed");
                }
                Placement::new().along(&along, order)
            }),
        )
        .tries(2)
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let firing = net.fire(charge).unwrap().unwrap();
    assert!(matches!(wait(&mut net, &firing), Waited::BetweenTries(_)));
    assert_eq!(
        told(&mut net),
        [
            "launched",
            "try_failed 1 PlacementFunction (panicked: the till jammed) next at 1000"
        ]
    );
    net.advance().unwrap();
    assert!(wait(&mut net, &firing).landed());
    assert_eq!(told(&mut net), ["try_launched 2 at 1000", "landed"]);
    assert_eq!(net.count(paid.id()), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

/// What a till's net says, at rest at nine with `Charge`'s next try due a
/// second on.
const NEXT_TRY_AT_ONE_SECOND: &str = "waits for the clock: the next try of firing 1 of \
                                      transition \"Charge\" is due at 2027-01-15T08:00:01.000Z";

#[test]
fn a_firing_between_tries_is_cancelled_by_its_id() {
    let mut till = still(&[false, true], nothing, |charge| {
        charge.tries(3);
    });
    // A run on a clock that stands still ends at rest with it between tries.
    let summary = drivers::run(&mut till.net, Mode::Sequential, Limits::default()).unwrap();
    assert_eq!(
        said(&summary.waiting).as_deref(),
        Some(NEXT_TRY_AT_ONE_SECOND),
        "the try is due"
    );
    let between = till.net.firings_between_tries();
    assert_eq!(between.len(), 1);
    // A cancel of the oldest reservation passes it by.
    assert!(matches!(
        till.net.cancel(till.charge),
        Err(NetError::NotReserved(_))
    ));
    let cancelled = till.net.cancel(between[0].firing).unwrap();
    assert_eq!(
        cancelled
            .outcome()
            .and_then(Outcome::failure)
            .map(|failed| (failed.kind, failed.switched_off)),
        Some((FailureKind::Cancelled, false))
    );
    assert_eq!(till.net.count(till.orders.id()), 1, "the order is back");
    assert!(till.net.is_switched_on(till.charge), "nothing switched off");
    drop(till.net.drain_events());

    // A run goes on: the order is charged by a new firing.
    let summary = drivers::run(&mut till.net, Mode::Concurrent, Limits::default()).unwrap();
    assert!(summary.quiesced);
    assert_eq!(till.net.count(till.paid.id()), 1);
}

#[test]
fn the_last_failure_switches_the_transition_off_and_the_run_goes_on() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut till = still(&[false, false], nothing, |charge| {
            charge.tries(2).switched_off_when_failed(true);
        });
        let limits = Limits {
            until: Some(nine() + secs(10)),
            ..Limits::default()
        };
        let summary = drivers::run(&mut till.net, mode, limits).unwrap();
        assert_eq!(summary.counts.failed, 1, "{mode:?}");
        let words = told(&mut till.net);
        assert_eq!(
            words[words.len() - 2..],
            [
                "failed TransitionFunction (declined on call 2)",
                "switched off"
            ],
            "{mode:?}"
        );
        assert!(!till.net.is_switched_on(till.charge), "{mode:?}");
        assert_eq!(till.net.count(till.orders.id()), 1, "{mode:?}");
        till.net.switch_on(till.charge).unwrap();
        let firing = till.net.fire(till.charge).unwrap().unwrap();
        assert!(wait(&mut till.net, &firing).landed(), "{mode:?}");
    }
}

#[test]
fn switched_off_when_failed_alone_switches_off_at_the_first_failure() {
    let mut till = still(&[false], nothing, |charge| {
        charge.switched_off_when_failed(true);
    });
    let summary = drivers::run(&mut till.net, Mode::Concurrent, Limits::default()).unwrap();
    assert!(summary.quiesced, "no run ends");
    assert_eq!(summary.counts.failed, 1);
    assert_eq!(
        told(&mut till.net),
        [
            "launched",
            "failed TransitionFunction (declined on call 1)",
            "switched off"
        ]
    );

    // Declared on the net, it holds for each transition that says nothing.
    let till = still(
        &[false],
        |b| {
            b.switched_off_when_failed(true);
        },
        |_| {},
    );
    let (_, info) = till.net.transitions().next().unwrap();
    assert!(info.switched_off_when_failed);
}

#[test]
fn a_transitions_own_tries_win_over_its_nets() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    b.tries(3);
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            |order: Lent<u32>| Err::<(u32,), _>(Declined(*order)),
        )
        .tries(1)
        .id();
    b.transition(
        "Refund",
        (TakeArc::new(paid).named("paid"),),
        (orders.named("order"),),
        |paid: Lent<u32>| (*paid,),
    );
    let mut net = b.build().unwrap();
    let firing = net.fire(charge).unwrap().unwrap();
    assert!(
        wait(&mut net, &firing).failure().is_some(),
        "failed at once"
    );
    let tries: Vec<(String, u32, bool)> = net
        .transitions()
        .map(|(_, info)| {
            (
                info.name.to_owned(),
                info.tries,
                info.wait_between_tries.is_some(),
            )
        })
        .collect();
    assert_eq!(
        tries,
        [
            ("Charge".to_owned(), 1, false),
            ("Refund".to_owned(), 3, true)
        ]
    );
    let (_, refund) = net.transitions().nth(1).unwrap();
    assert_eq!(
        refund.wait_between_tries,
        Some(&Timing::doubling(secs(1))),
        "the default wait"
    );
}

#[test]
fn a_firing_between_tries_holds_its_tokens_and_its_place() {
    let mut till = still(&[false], nothing, |charge| {
        charge.tries(3);
    });
    let token = till.net.tokens(till.orders.id()).next().unwrap().0;
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    assert!(matches!(
        wait(&mut till.net, &firing),
        Waited::BetweenTries(_)
    ));
    till.net.put(till.orders, 2);
    assert!(
        !till.net.transition_status(till.charge).unwrap().enabled,
        "its auto-concurrency of 1 is reached"
    );
    assert!(matches!(
        till.net.remove(till.orders.id(), token),
        Err(NetError::NoSuchToken { .. })
    ));
    let refused = till
        .net
        .launch(firing.id(), petritype::control::Value::None)
        .unwrap_err();
    assert!(matches!(refused, NetError::NotReserved(_)));
    assert!(
        refused.to_string().ends_with(
            "is between tries, its next try due at 2027-01-15T08:00:01.000Z; it launches then, not \
             on request"
        ),
        "{refused}"
    );
}

#[test]
fn a_run_on_a_clock_that_stands_still_rests_between_tries() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut till = still(&[false, true], nothing, |charge| {
            charge.tries(3);
        });
        let summary = drivers::run(&mut till.net, mode, Limits::default()).unwrap();
        assert_eq!(
            said(&summary.waiting).as_deref(),
            Some(NEXT_TRY_AT_ONE_SECOND),
            "{mode:?}"
        );
        assert_eq!(till.net.firings_between_tries().len(), 1, "{mode:?}");
        assert_eq!(till.net.next_due(), Some(nine() + secs(1)), "{mode:?}");
        assert!(
            matches!(
                till.net.advance_to(nine() + millis(1_001)),
                Err(NetError::DueFirst(_))
            ),
            "{mode:?}: past the next try"
        );
        let limits = Limits {
            until: Some(nine() + secs(5)),
            ..Limits::default()
        };
        drivers::run(&mut till.net, mode, limits).unwrap();
        assert_eq!(
            till.net.count(till.paid.id()),
            1,
            "{mode:?}: tried on the way"
        );
        assert_eq!(till.net.now(), nine() + secs(5), "{mode:?}");
        let words = told(&mut till.net);
        assert!(
            words.contains(&"try_launched 2 at 1000".to_owned()),
            "{mode:?}: {words:?}"
        );
    }
}

#[test]
fn a_wait_on_a_clock_that_moves_sleeps_to_the_next_try() {
    let hand = ManualTime::new(nine());
    let mut till = till(
        &[false, true],
        Clock::simulated(nine()).rate(1.0).source(hand.clone()),
        nothing,
        |charge| {
            charge.tries(3);
        },
    );
    // The clock moves once the try has failed, whenever that is.
    let heard = hear(&mut till.net, |event| {
        matches!(event, Event::TryFailed { .. })
    });
    let mover = std::thread::spawn(move || {
        heard.recv_timeout(PATIENCE).expect("the first try fails");
        hand.move_on(secs(1));
    });
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    let waited = patiently("the wait", &mut till.net, move |net| wait(net, &firing));
    assert!(waited.landed());
    within_patience("the mover", move || mover.join()).unwrap();
    assert_eq!(
        told(&mut till.net),
        [
            "launched",
            "try_failed 1 TransitionFunction (declined on call 1) next at 1000",
            "try_launched 2 at 1000",
            "landed"
        ]
    );
}

/// A wait reads the clock once at each look, before its call launches the
/// tries due (`firing.md` 27): a try that comes due after that reading, as
/// the wait looks, is launched at its next look and waited for, never
/// handed back between tries. `Charge` fails its first try, its next due at
/// 1000; `Check`, whose parameter will not copy for its next try, fails its
/// first, its next due at 500. At 500 the wait's call finds `Check`'s try
/// due, which fails as it launches; told of that failure, an observer moves
/// the source by hand to 1000, so that `Charge`'s try comes due once the
/// call has launched what was due.
#[test]
fn a_try_that_comes_due_as_the_wait_looks_is_launched_and_waited_for() {
    for inline in [true, false] {
        let hand = ManualTime::new(nine());
        let breaks = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let arm = Arc::clone(&breaks);
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let orders = b.place::<u32>("Orders");
        let paid = b.place::<u32>("Paid");
        let checks = b.place::<u32>("Checks");
        b.seed(orders, [1]);
        b.seed(checks, [1]);
        b.param("recipe", Recipe { breaks });
        let check = b
            .transition(
                "Check",
                (
                    TakeArc::new(checks).named("check"),
                    petritype::Param::<Recipe>::named("recipe"),
                ),
                (),
                move |_: Lent<u32>, _: Recipe| {
                    arm.store(true, Ordering::SeqCst);
                    Err::<(), _>(Declined(1))
                },
            )
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(millis(500)))
            .id();
        let calls = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&calls);
        let mut charge = b.transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            move |order: Lent<u32>| {
                let call = counted.fetch_add(1, Ordering::SeqCst) + 1;
                if call == 1 {
                    return Err(Declined(call));
                }
                Ok((*order,))
            },
        );
        charge.tries(2);
        if inline {
            charge.inline();
        }
        let charge = charge.id();
        let mut net = b.build().unwrap();
        net.record_events(true);
        let returns = Returns::of(&mut net);
        net.fire(check).unwrap().unwrap();
        let firing = net.fire(charge).unwrap().unwrap();
        if !inline {
            returns.next();
            net.catch_up().unwrap();
        }
        let next: Vec<(TransitionId, SystemTime)> = net
            .firings_between_tries()
            .iter()
            .map(|between| (between.transition, between.next_try_at))
            .collect();
        assert_eq!(
            next,
            [(check, nine() + millis(500)), (charge, nine() + secs(1))],
            "inline {inline}"
        );
        hand.move_on(millis(500));
        net.drain_events().for_each(drop);
        let moved = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (mover, once) = (hand.clone(), Arc::clone(&moved));
        net.observe(move |event, _, _| {
            if matches!(
                event,
                Event::Failed {
                    kind: FailureKind::ParameterCopy,
                    ..
                }
            ) && !once.swap(true, Ordering::SeqCst)
            {
                // `Charge`'s try comes due once the call has launched what
                // was due.
                mover.move_on(millis(500));
            }
        });
        let waited = patiently("the wait", &mut net, move |net| wait(net, &firing));
        assert!(
            moved.load(Ordering::SeqCst),
            "inline {inline}: the wait's call failed `Check`'s try before `Charge`'s came due"
        );
        assert!(
            waited.landed(),
            "inline {inline}: the wait launched the try and waited for it, not {waited:?}"
        );
        assert_eq!(
            told(&mut net),
            [
                format!("failed ParameterCopy ({COPY_FAILED})").as_str(),
                "try_launched 2 at 1000",
                "landed"
            ],
            "inline {inline}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2, "inline {inline}");
        assert_eq!(net.count(paid.id()), 1, "inline {inline}");
    }
}

#[test]
fn a_try_waits_while_its_transition_is_switched_off() {
    let mut till = still(&[false, true], nothing, |charge| {
        charge.tries(3);
    });
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    wait(&mut till.net, &firing);
    till.net.switch_off(till.charge).unwrap();
    till.net.advance_to(nine() + secs(2)).unwrap();
    assert!(matches!(
        wait(&mut till.net, &firing),
        Waited::BetweenTries(_)
    ));
    till.net.catch_up().unwrap();
    assert!(firing.is_between_tries(), "not launched while switched off");
    till.net.switch_on(till.charge).unwrap();
    assert!(wait(&mut till.net, &firing).landed());
    let words = told(&mut till.net);
    assert!(
        words.contains(&"try_launched 2 at 2000".to_owned()),
        "{words:?}"
    );
}

#[test]
fn an_inline_try_runs_inside_the_call_that_finds_it_due() {
    let mut till = still(&[false, true], nothing, |charge| {
        charge.tries(3).inline();
    });
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    assert!(firing.is_between_tries(), "the fire answers between tries");
    till.net.advance().unwrap();
    let ended = till.net.catch_up().unwrap();
    assert_eq!(ended, std::slice::from_ref(&firing));
    assert!(firing.outcome().is_some_and(Outcome::landed));
    assert_eq!(
        told(&mut till.net),
        [
            "launched",
            "try_failed 1 TransitionFunction (declined on call 1) next at 1000",
            "try_launched 2 at 1000",
            "landed"
        ]
    );
}

#[test]
fn a_net_inside_takes_no_tries_from_the_net_around() {
    let inner = still(&[false], nothing, |_| {});
    let mut b = NetBuilder::new();
    b.tries(5);
    let tills = b.place_nested::<Net>("Tills");
    let done = b.place_nested::<Net>("Done");
    b.seed(tills, [inner.net]);
    b.transition(
        "Close",
        (TakeArc::new(tills).named("till"),),
        (done.named("till").passing_on("till"),),
        |till: Lent<Net>| (till.pass_on(),),
    );
    let mut net = b.build().unwrap();
    let (_, close) = net.transitions().next().unwrap();
    assert_eq!(close.tries, 5);
    let (token, _) = net.tokens(tills.id()).next().unwrap();
    let carried = net.nested(tills.id(), token).unwrap()[0].1;
    let (_, charge) = carried.transitions().next().unwrap();
    assert_eq!(charge.tries, 1, "its own net's");
    // It fails at once, as a firing of one try.
    let firing = net.fire_with(None, Launch::WAIT).unwrap().unwrap();
    assert_eq!(firing.path().len(), 1, "inside");
    let failed = firing.outcome().and_then(Outcome::failure);
    assert!(failed.is_some());
}

#[test]
fn declarations_that_cannot_hold_are_refused_at_build() {
    let refused = |on_net: fn(&mut NetBuilder), on_charge: fn(&mut TransitionBuilder<'_>)| {
        let mut b = NetBuilder::new();
        on_net(&mut b);
        let orders = b.place::<u32>("Orders");
        let mut charge = b.transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (),
            |_: Lent<u32>| {},
        );
        on_charge(&mut charge);
        b.build().unwrap_err()
    };
    assert!(matches!(
        refused(nothing, |charge| {
            charge.wait_between_tries(Timing::after(secs(1)));
        }),
        BuildError::WaitWithoutTries { transition: Some(name), .. } if name == "Charge"
    ));
    assert!(matches!(
        refused(
            |b| {
                b.wait_between_tries(Timing::after(secs(1)));
            },
            |_| {}
        ),
        BuildError::WaitWithoutTries {
            transition: None,
            ..
        }
    ));
    assert!(matches!(
        refused(nothing, |charge| {
            charge.tries(0);
        }),
        BuildError::InvalidTries { transition: Some(name), tries: 0, .. } if name == "Charge"
    ));
    assert!(matches!(
        refused(
            |b| {
                b.tries(0);
            },
            |_| {}
        ),
        BuildError::InvalidTries {
            transition: None,
            tries: 0,
            ..
        }
    ));
    let refusal = |error: BuildError| match error {
        BuildError::TimingRefused { refusal, .. }
        | BuildError::DeadlineRefused { refusal, .. }
        | BuildError::WaitRefused { refusal, .. } => *refusal,
        other => panic!("not a timing refused: {other}"),
    };
    assert!(matches!(
        refusal(refused(nothing, |charge| {
            charge.timing(Timing::doubling(secs(1)));
        })),
        TimingRefusal::WaitAlone { .. }
    ));
    assert!(matches!(
        refusal(refused(nothing, |charge| {
            charge.net_time_deadline(Timing::wait_function(
                "a second a try",
                (),
                |start: SystemTime, try_number: u32| start.checked_add(secs(u64::from(try_number))),
            ));
        })),
        TimingRefusal::WaitAlone { .. }
    ));
    assert!(matches!(
        refusal(refused(nothing, |charge| {
            charge.tries(2).wait_between_tries(Timing::function(
                "rested",
                (),
                |start: SystemTime| Some(start),
            ));
        })),
        TimingRefusal::NotAWait { .. }
    ));
    assert!(matches!(
        refusal(refused(nothing, |charge| {
            charge
                .tries(2)
                .wait_between_tries(Timing::doubling(Duration::ZERO));
        })),
        TimingRefusal::DoublingFromZero
    ));
}

/// A designer's wait between tries named `name`: a second a try.
fn wait_named(name: &str) -> Timing {
    Timing::wait_function(name, (), |start: SystemTime, try_number: u32| {
        start.checked_add(secs(u64::from(try_number)))
    })
}

/// [`NetBuilder::build`]'s error for `Till` with a wait between tries
/// named `name`, declared on `Charge` where `on_charge`, else on the net.
fn wait_refused(name: &str, on_charge: bool) -> BuildError {
    let mut b = NetBuilder::new();
    if !on_charge {
        b.tries(2).wait_between_tries(wait_named(name));
    }
    let orders = b.place::<u32>("Orders");
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (),
        |_: Lent<u32>| {},
    );
    if on_charge {
        charge.tries(2).wait_between_tries(wait_named(name));
    }
    b.build().unwrap_err()
}

/// A designer's wait named by the empty string is refused when the net is
/// built, a transition's and the net's, as a timing function's is.
#[test]
fn a_wait_named_by_the_empty_string_is_refused_at_build() {
    assert!(matches!(
        wait_refused("", true),
        BuildError::EmptyName { what: Named::WaitOf { transition }, .. } if transition == "Charge"
    ));
    assert!(matches!(
        wait_refused("", false),
        BuildError::EmptyName {
            what: Named::NetWait,
            ..
        }
    ));
}

/// A doubling wait goes on for as many tries as its instant is one the
/// clock keeps, up to 9999-12-31T23:59:59.999Z, and only then fails the
/// firing (`rules/time.md` 23): from a millisecond after 47 tries, from a
/// second after 37.
#[test]
fn a_doubling_wait_doubles_until_its_instant_is_past_the_clock_s_last() {
    for (length, waits) in [(millis(1), 47), (secs(1), 37)] {
        let start = SystemTime::UNIX_EPOCH + secs(1_767_225_600);
        let mut till = till(&[false; 60], Clock::simulated(start), nothing, |charge| {
            charge
                .inline()
                .tries(60)
                .wait_between_tries(Timing::doubling(length));
        });
        let firing = till.net.fire(till.charge).unwrap().unwrap();
        let mut wait = length;
        for number in 1..=waits {
            let failed_at = till.net.now();
            let due = till.net.advance().unwrap();
            assert_eq!(
                due.duration_since(failed_at).unwrap(),
                wait,
                "after try {number}"
            );
            wait *= 2;
            till.net.catch_up().unwrap();
        }
        let failed = firing.outcome().and_then(Outcome::failure).expect("failed");
        assert_eq!(failed.kind, FailureKind::NetFunction);
        assert_eq!(
            failed.error_text(),
            format!(
                "the wait_between_tries of firing 1 of transition \"Charge\" answered no instant a \
                 clock keeps; its try had failed: declined on call {}",
                waits + 1
            )
        );
    }
}

/// A designer's wait may not take the name of a standard timing, `doubling`
/// among them, nor of a standard filter or guard, a transition's nor the
/// net's: refused when the net is built, as a timing function's is.
#[test]
fn a_wait_named_as_a_standard_function_is_refused_at_build() {
    for name in [
        "after", "every", "daily_at", "doubling", "equal", "one_of", "same_key",
    ] {
        for on_charge in [true, false] {
            assert!(
                matches!(
                    wait_refused(name, on_charge),
                    BuildError::StandardFunctionName { name: said, .. } if said == name
                ),
                "{name}, on Charge: {on_charge}"
            );
        }
    }
}

#[test]
fn a_retry_is_handed_the_carried_net_as_the_first_try_was() {
    let basket = || {
        let mut b = NetBuilder::new();
        let notes = b.place::<String>("Notes");
        b.port(notes);
        b.build().unwrap()
    };
    let seen: Arc<Mutex<Vec<usize>>> = Arc::default();
    let calls = Arc::new(AtomicU32::new(0));
    let (looked, counted) = (Arc::clone(&seen), Arc::clone(&calls));
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let orders = b.place_nested::<Net>("Orders");
    let paid = b.place_nested::<Net>("Paid");
    b.seed(orders, [basket()]);
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders)
                .reaching([Reach::new("Notes")])
                .named("order"),),
            (paid.named("paid").passing_on("order"),),
            move |order: Lent<Net>| {
                let call = counted.fetch_add(1, Ordering::SeqCst) + 1;
                let notes = order.place_ref::<String>("Notes").expect("notes");
                looked.lock().unwrap().push(order.net().count(notes.id()));
                order
                    .net()
                    .put(notes, format!("written on call {call}"))
                    .unwrap();
                if call == 1 {
                    Err(Declined(call))
                } else {
                    Ok((order.pass_on(),))
                }
            },
        )
        .tries(2)
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(charge).unwrap().unwrap();
    assert!(matches!(wait(&mut net, &firing), Waited::BetweenTries(_)));
    net.advance().unwrap();
    assert!(wait(&mut net, &firing).landed());
    assert_eq!(
        *seen.lock().unwrap(),
        [0, 0],
        "each try saw the net as it was"
    );
    let (token, _) = net.tokens(paid.id()).next().unwrap();
    let landed = net.nested(paid.id(), token).unwrap()[0].1;
    let notes = landed.place_named("Notes").unwrap();
    let written: Vec<String> = landed
        .tokens(notes)
        .map(|(_, value)| value.downcast_ref::<String>().unwrap().clone())
        .collect();
    assert_eq!(
        written,
        ["written on call 2"],
        "the failed try left nothing"
    );
}

/// A changed parameter works the next try's due instant out again from
/// the same start (`rules/time.md` 12).
#[test]
fn a_changed_parameter_works_the_next_try_out_again() {
    let mut till = still(
        &[false, true],
        |b| {
            b.param("pause", secs(1));
        },
        |charge| {
            charge
                .tries(2)
                .wait_between_tries(Timing::after(petritype::Parameter::named("pause")));
        },
    );
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    wait(&mut till.net, &firing);
    assert_eq!(till.net.next_due(), Some(nine() + secs(1)));
    till.net.set_param("pause", secs(5)).unwrap();
    assert_eq!(till.net.next_due(), Some(nine() + secs(5)));
    assert_eq!(
        till.net.firings_between_tries()[0].next_try_at,
        nine() + secs(5)
    );
}

/// A wait that answers no instant fails the firing at once, as a deadline
/// that fails at a launch does: of kind `net_function`, its order back, and
/// no `try_failed` told.
#[test]
fn a_wait_that_fails_fails_the_firing_at_once() {
    let mut till = still(&[false, true], nothing, |charge| {
        charge.tries(3).wait_between_tries(never());
    });
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    let failed = wait(&mut till.net, &firing);
    let failed = failed.failure().expect("failed");
    assert_eq!(failed.kind, FailureKind::NetFunction);
    assert!(
        failed
            .error
            .downcast_ref::<petritype::WaitFailed>()
            .is_some()
    );
    let words = told(&mut till.net);
    assert_eq!(words.len(), 2, "{words:?}");
    assert!(
        words[1].starts_with("failed NetFunction (the wait_between_tries of firing 1"),
        "{words:?}"
    );
    assert_eq!(till.net.count(till.orders.id()), 1);
}

/// A wait that answers no instant.
fn never() -> Timing {
    Timing::wait_function("never", (), |_: SystemTime, _: u32| None)
}

/// A wait that panics.
fn no_wait() -> Timing {
    Timing::wait_function(
        "no_wait",
        (),
        |_: SystemTime, _: u32| -> Option<SystemTime> { panic!("no wait for you") },
    )
}

/// What a firing whose wait failed after its try tells: the wait, then the
/// try it followed, as its `TryFailed` would have told it; and that try's
/// failure, its kind and its words, as `later` keeps it.
fn after_the_wait(failed: &petritype::FiringFailed) -> (String, FailureKind, String) {
    assert_eq!(failed.kind, FailureKind::NetFunction);
    assert!(failed.error.is::<petritype::WaitFailed>(), "{failed}");
    let tried = failed.later.as_ref().expect("the try follows the wait");
    let words = tried.error.to_string();
    // The wait's words lead less one full stop that ends them.
    let wait = failed.error.to_string();
    let wait = wait.strip_suffix('.').unwrap_or(&wait);
    let told = format!("{wait}; its try had failed: {words}");
    assert_eq!(failed.error_text(), told);
    (told, tried.kind, words)
}

/// A wait that answers no instant the clock keeps, or panics, as its try
/// fails: the firing fails with the wait's error, `net_function`, and the
/// try goes on after it as its `TryFailed`, which is not told, would have
/// said, its failure the error's `later`.
#[test]
fn a_wait_that_fails_leads_and_the_try_it_followed_is_told_after_it() {
    let answers_past_every_clock = || Timing::after(Duration::MAX);
    // A panic that ends with a full stop leads the joined text less it.
    let no_wait_at_all = Timing::wait_function(
        "no_wait_at_all",
        (),
        |_: SystemTime, _: u32| -> Option<SystemTime> { panic!("no wait for you.") },
    );
    for (between, says) in [
        (never(), "answered no instant a clock keeps"),
        (
            answers_past_every_clock(),
            "answered no instant a clock keeps",
        ),
        (no_wait(), "panicked: no wait for you"),
        (no_wait_at_all, "panicked: no wait for you"),
    ] {
        let mut till = still(&[false, true], nothing, |charge| {
            charge.tries(3).wait_between_tries(between);
        });
        let firing = till.net.fire(till.charge).unwrap().unwrap();
        let waited = wait(&mut till.net, &firing);
        let failed = waited.failure().expect("failed");
        let (both, kind, words) = after_the_wait(failed);
        assert_eq!(
            (kind, words.as_str()),
            (FailureKind::TransitionFunction, "declined on call 1"),
            "{says}"
        );
        assert_eq!(
            both,
            format!(
                "the wait_between_tries of firing 1 of transition \"Charge\" {says}; its try had \
                 failed: declined on call 1"
            )
        );
        assert!(failed.later.as_ref().unwrap().later.is_none(), "{says}");
        let words = told(&mut till.net);
        assert_eq!(
            words,
            [
                "launched".to_owned(),
                format!("failed NetFunction ({both})")
            ],
            "no try_failed"
        );
        assert_eq!(till.net.count(till.orders.id()), 1);
    }
}

/// `Orders -Charge-> Paid` on a real clock read from `hand`, `Charge`
/// inline, of 2 tries waiting `between` and a real-time limit of 50 ms,
/// whose first try fails as `kind`: its transition function's `Err`, its
/// placement function's panic, or past its limit, the function moving
/// `hand` 60 ms on. With `Orders`.
fn failing_as(
    kind: FailureKind,
    hand: &ManualTime,
    between: Timing,
) -> (Net, TransitionId, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let to_paid = paid.named("paid");
    let along = to_paid.arc_ref();
    let late = hand.clone();
    let tried = Arc::new(AtomicU32::new(0));
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (to_paid,),
            (move |order: Lent<u32>| {
                if tried.fetch_add(1, Ordering::SeqCst) == 0 {
                    match kind {
                        FailureKind::TransitionFunction => return Err(Declined(1)),
                        FailureKind::TimedOut => late.move_on(millis(60)),
                        _ => {}
                    }
                }
                Ok(*order)
            })
            .placement_function("onto_the_tray", move |paid: u32| {
                assert!(kind != FailureKind::PlacementFunction, "no tray for {paid}");
                Placement::new().along(&along, paid)
            }),
        )
        .inline()
        .tries(2)
        .real_time_limit(millis(50))
        .wait_between_tries(between)
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    (net, charge, orders)
}

/// What a try of [`failing_as`] fails with, alone, of each kind.
fn failed_alone(kind: FailureKind) -> &'static str {
    match kind {
        FailureKind::TransitionFunction => "declined on call 1",
        FailureKind::PlacementFunction => "panicked: no tray for 1",
        _ => {
            "firing 1 of transition \"Charge\" ran out of its real_time_limit of 0.05 s: it ended \
             late, and its result is refused"
        }
    }
}

/// The try a failing wait followed is told by the kind its `TryFailed`
/// would have had: its transition function's, its placement function's, or
/// out of time.
#[test]
fn the_try_a_failing_wait_followed_is_told_by_the_kind_its_try_failed_would_have_had() {
    for kind in [
        FailureKind::TransitionFunction,
        FailureKind::PlacementFunction,
        FailureKind::TimedOut,
    ] {
        let hand = ManualTime::new(nine());
        let (mut net, charge, orders) = failing_as(kind, &hand, no_wait());
        let firing = net.fire(charge).unwrap().unwrap();
        let failed = firing
            .outcome()
            .and_then(Outcome::failure)
            .expect("failed as it landed");
        let (both, tried, words) = after_the_wait(failed);
        assert_eq!(tried, kind);
        assert_eq!(words, failed_alone(kind), "{kind:?}");
        let failures: Vec<String> = told(&mut net)
            .into_iter()
            .filter(|word| word.starts_with("failed") || word.starts_with("try_failed"))
            .collect();
        assert_eq!(
            failures,
            [format!("failed NetFunction ({both})")],
            "{kind:?}"
        );
        assert_eq!(net.count(orders.id()), 1, "{kind:?}");
    }
}

/// A try that ran out of its real-time limit, its wait failing as it is
/// found so, fails the firing of kind `net_function`: here an inline try
/// that returned late, found so as it lands.
#[test]
fn a_wait_that_fails_after_a_try_that_returned_late_fails_the_firing_of_a_net_function() {
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).source(hand.clone()));
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [1]);
    let late = hand.clone();
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (),
            move |_: Lent<u32>| {
                late.move_on(millis(60));
            },
        )
        .inline()
        .tries(2)
        .real_time_limit(millis(50))
        .wait_between_tries(never())
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let firing = net.fire(charge).unwrap().unwrap();
    let failed = firing
        .outcome()
        .and_then(Outcome::failure)
        .expect("failed as it landed");
    let (both, tried, words) = after_the_wait(failed);
    assert_eq!(tried, FailureKind::TimedOut, "the try that wait followed");
    assert!(
        words.ends_with(": it ended late, and its result is refused"),
        "{words}"
    );
    let words = told(&mut net);
    assert_eq!(words.len(), 2, "{words:?}");
    assert_eq!(words[1], format!("failed NetFunction ({both})"));
    assert_eq!(net.count(orders.id()), 1, "the order is back");
}

/// As [`a_wait_that_fails_after_a_try_that_returned_late_fails_the_firing_of_a_net_function`],
/// for a try on a thread that the net finds out of time while it runs: its
/// function abandoned, and listed as out of time, which is why it was let
/// go.
#[test]
fn a_wait_that_fails_after_a_try_found_out_of_time_fails_the_firing_of_a_net_function() {
    let hand = ManualTime::new(nine());
    let (mut net, charge, started, gate, _) = held_till_with(&hand, |charge| {
        charge.wait_between_tries(never());
    });
    let firing = net.fire(charge).unwrap().unwrap();
    meet("the first try's start", &started);
    hand.move_on(millis(60));
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&firing));
    let failed = firing.outcome().and_then(Outcome::failure).expect("failed");
    let (both, tried, words) = after_the_wait(failed);
    assert_eq!(tried, FailureKind::TimedOut, "the try that wait followed");
    assert!(
        words.ends_with(
            ": its function, abandoned, has not returned, and no net launches beside it until it returns"
        ),
        "{words}"
    );
    assert_eq!(
        told(&mut net).last().map(String::as_str),
        Some(&*format!("failed NetFunction ({both})"))
    );
    let abandoned = net.abandoned();
    assert_eq!(abandoned.len(), 1, "its function runs on");
    assert_eq!(abandoned[0].kind, FailureKind::TimedOut);
    meet("the first try's release", &gate);
}

/// A firing between tries is counted apart from those reserved and those
/// in flight, and holds the net its token carries as such.
#[test]
fn a_firing_between_tries_is_counted_and_holds_apart() {
    let basket = || NetBuilder::new().build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let orders = b.place_nested::<Net>("Orders");
    b.seed(orders, [basket()]);
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (),
            |_: Lent<Net>| Err::<(), _>(Declined(1)),
        )
        .tries(2)
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let token = net.tokens(orders.id()).next().unwrap().0;
    let inner = net.nested(orders.id(), token).unwrap()[0].1.id();
    let firing = net.fire(charge).unwrap().unwrap();
    assert!(firing.is_between_tries());
    let summary = net.in_flight_summary();
    assert_eq!(
        (summary.reserved, summary.in_flight, summary.between_tries),
        (0, 0, 1)
    );
    let held_by = net.net_held_by(inner);
    assert_eq!(held_by.len(), 1);
    assert!(held_by[0].between_tries && !held_by[0].reserved);
}

/// An arc that cancels what is reserved cancels a firing between tries in
/// the net its token carries (`rules/nets-inside-nets.md` 20).
#[test]
fn an_arc_that_cancels_what_is_reserved_cancels_a_firing_between_tries() {
    let inner = still(&[false, true], nothing, |charge| {
        charge.tries(3).inline();
    });
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let tills = b.place_nested::<Net>("Tills");
    let closing = b.place::<()>("Closing");
    let closed = b.place_nested::<Net>("Closed");
    b.exposed();
    b.seed(tills, [inner.net]);
    let close = b
        .transition(
            "Close",
            (
                TakeArc::new(tills).cancels_reserved().named("till"),
                TakeArc::new(closing).named("closing"),
            ),
            (closed.named("till").passing_on("till"),),
            |till: Lent<Net>, _: Lent<()>| (till.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    // The net's choice is Charge, inside the till.
    let firing = net.fire(None).unwrap().unwrap();
    assert!(firing.is_between_tries(), "{:?}", firing.outcome());
    net.put(closing, ());
    let closed_now = net.fire(close).unwrap().unwrap();
    assert!(closed_now.outcome().is_some_and(Outcome::landed));
    let token = net.tokens(closed.id()).next().unwrap().0;
    let till = net.nested(closed.id(), token).unwrap()[0].1;
    assert!(till.firings_between_tries().is_empty());
    let orders = till.place_named("Orders").unwrap();
    assert_eq!(till.count(orders), 1, "its order is back");
    let (_, charge) = till.transitions().next().unwrap();
    assert_eq!(charge.counts.failed, 1);
}

/// A deadline that fails at a firing's launch is no failure of its
/// function: the firing fails at once, its function never called, and is
/// not tried again.
#[test]
fn a_deadline_that_fails_at_the_launch_is_not_tried_again() {
    let mut till = still(&[true], nothing, |charge| {
        charge
            .tries(3)
            .net_time_deadline(Timing::function("never", (), |_: SystemTime| None));
    });
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    let failed = wait(&mut till.net, &firing);
    let failed = failed.failure().expect("failed");
    assert_eq!(failed.kind, FailureKind::NetFunction);
    assert!(
        failed
            .error
            .downcast_ref::<petritype::DeadlineFailed>()
            .is_some()
    );
    assert_eq!(
        till.calls.load(Ordering::SeqCst),
        0,
        "its function never ran"
    );
    assert!(till.net.firings_between_tries().is_empty());
}

/// A run at rest with a firing between tries whose transition is switched
/// off says it waits for the switch; a wait that fails for a changed
/// parameter makes the try due at once, and the next call fails it.
#[test]
fn a_try_held_by_its_switch_is_what_a_run_waits_for() {
    let mut till = still(&[false, true], nothing, |charge| {
        charge.tries(3);
    });
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    wait(&mut till.net, &firing);
    till.net.switch_off(till.charge).unwrap();
    assert_eq!(till.net.next_due(), None, "held by its switch, due nowhere");
    let summary = drivers::run(&mut till.net, Mode::Sequential, Limits::default()).unwrap();
    assert_eq!(
        said(&summary.waiting).as_deref(),
        Some(
            "firing 1 of transition \"Charge\" waits between tries for its transition to be \
             switched on"
        )
    );

    let mut till = still(
        &[false, true],
        |b| {
            b.param("pause", secs(1));
        },
        |charge| {
            charge
                .tries(2)
                .wait_between_tries(Timing::after(petritype::Parameter::named("pause")));
        },
    );
    let firing = till.net.fire(till.charge).unwrap().unwrap();
    wait(&mut till.net, &firing);
    till.net
        .set_param("pause", Duration::from_secs(1 << 63))
        .unwrap();
    assert_eq!(till.net.next_due(), Some(nine()), "due at once");
    assert!(firing.is_between_tries(), "a setting fails nothing");
    till.net.catch_up().unwrap();
    let failed = firing.outcome().and_then(Outcome::failure).expect("failed");
    assert_eq!(failed.kind, FailureKind::NetFunction);
    assert!(failed.error.is::<petritype::WaitFailed>(), "{failed}");
    assert!(
        failed.later.is_none(),
        "its try was told by its TryFailed: {failed}"
    );
    let words = told(&mut till.net);
    assert!(
        words
            .last()
            .is_some_and(|word| word.starts_with("failed NetFunction (the wait_between_tries")),
        "{words:?}"
    );
}

/// A sequential run counts every landing in its tree, whoever made it: a
/// try of a net inside that lands as the run's fire goes down into it is
/// counted landed, once, as the firing's launch was.
#[test]
fn a_run_counts_a_try_landed_inside_a_net_within() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let inner = still(&[false, true], nothing, |charge| {
            charge.tries(2).inline();
        });
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()));
        let tills = b.place_nested::<Net>("Tills");
        b.seed(tills, [inner.net]);
        let mut net = b.build().unwrap();
        let limits = Limits {
            until: Some(nine() + secs(5)),
            ..Limits::default()
        };
        let summary = drivers::run(&mut net, mode, limits).unwrap();
        assert_eq!(
            (
                summary.counts.launched,
                summary.counts.landed,
                summary.counts.failed
            ),
            (1, 1, 0),
            "{mode:?}"
        );
        let token = net.tokens(tills.id()).next().unwrap().0;
        let till = net.nested(tills.id(), token).unwrap()[0].1;
        let paid = till.place_named("Paid").unwrap();
        assert_eq!(till.count(paid), 1, "{mode:?}: the try landed");
    }
}

/// A function asking for its firing is told the firing's first launch at
/// every try, as every list of the firing gives it.
#[test]
fn every_try_is_told_the_firings_first_launch() {
    let seen: Arc<Mutex<Vec<SystemTime>>> = Arc::default();
    let calls = Arc::new(AtomicU32::new(0));
    let (looked, counted) = (Arc::clone(&seen), Arc::clone(&calls));
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"), petritype::AskFiring),
            (paid.named("paid"),),
            move |order: Lent<u32>, firing: petritype::FiringInfo| {
                looked.lock().unwrap().push(firing.launched_at());
                if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(Declined(1))
                } else {
                    Ok((*order,))
                }
            },
        )
        .tries(2)
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let firing = net.fire(charge).unwrap().unwrap();
    net.advance().unwrap();
    net.catch_up().unwrap();
    assert!(firing.outcome().is_some_and(Outcome::landed));
    assert_eq!(*seen.lock().unwrap(), [nine(), nine()]);
    assert!(told(&mut net).contains(&"try_launched 2 at 1000".to_owned()));
}

/// A run launches the tries due in every net of its tree, a net in a place
/// no step enters among them.
#[test]
fn a_run_launches_a_try_in_a_net_no_step_enters() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let inner = still(&[false, true], nothing, |charge| {
            charge.tries(2).inline();
        });
        let charge = inner.charge;
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()));
        let tills = b.place_nested::<Net>("Tills");
        b.stepping(tills, petritype::Stepping::Passive);
        b.seed(tills, [inner.net]);
        let mut net = b.build().unwrap();
        let token = net.tokens(tills.id()).next().unwrap().0;
        net.nested_scope(tills.id(), token, |nets| {
            let firing = nets[0].1.fire(charge).unwrap().unwrap();
            assert!(firing.is_between_tries(), "{mode:?}");
        })
        .unwrap();
        let limits = Limits {
            until: Some(nine() + secs(5)),
            ..Limits::default()
        };
        let summary = drivers::run(&mut net, mode, limits).unwrap();
        assert_eq!(summary.counts.landed, 1, "{mode:?}");
        let till = net.nested(tills.id(), token).unwrap()[0].1;
        let paid = till.place_named("Paid").unwrap();
        assert_eq!(till.count(paid), 1, "{mode:?}: the try landed");
    }
}

/// Where the till is in the net around a run on a clock that moves.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Within {
    /// The net of a token at rest in the passive place `Tills`.
    PassivePlace,
    /// The subnet of the passive subnet place `Desk`.
    PassiveSubnet,
    /// The net of a token at rest in `Tills`, a place a step enters.
    Place,
    /// The subnet of `Desk`, a subnet place a step enters.
    Subnet,
    /// The net of a token at rest in `Tills`, a place a step enters, of the
    /// net `Yard` carried by a token at rest in the passive place `Shelf`.
    InsidePassive,
}

/// How the run on a clock that moves is driven.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Driven {
    /// A run with no limit, which ends once nothing is due later.
    Ends,
    /// A run until five seconds on.
    Until,
    /// A run that goes on, stopped once the till's try has landed.
    Endless,
}

/// The event inside every `Nested` and `Subnet` that wraps it.
fn innermost(event: &Event) -> &Event {
    match event {
        Event::Nested { event, .. } | Event::Subnet { event, .. } => innermost(event),
        other => other,
    }
}

/// Declares the place `Lamp` and the inline transition `Look` on `b`: `Look`
/// reads external state and is never enabled, and its guard says, the first
/// time a run's round asks it, that the run has looked. The test then moves
/// the clock's source, the run having found nothing to do at nine.
fn look(b: &mut NetBuilder) -> std::sync::mpsc::Receiver<()> {
    let (asked, looked) = std::sync::mpsc::channel::<()>();
    let asked = Mutex::new(Some(asked));
    let lamp = b.place::<u32>("Lamp");
    b.seed(lamp, [1]);
    b.transition(
        "Look",
        (TakeArc::new(lamp).named("lamp"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .guard(petritype::Guard::function(
        "dark",
        ("lamp",),
        move |_: &u32| {
            if let Some(asked) = asked.lock().unwrap().take() {
                let _ = asked.send(());
            }
            false
        },
    ))
    .reads_external_state(petritype::ExternalState::new());
    looked
}

/// `f` with the till, `within` the net around, at `place`.
fn with_till<R>(
    net: &mut Net,
    within: Within,
    place: petritype::PlaceId,
    f: impl FnOnce(&mut Net) -> R,
) -> R {
    let first = |net: &Net, place| net.tokens(place).next().unwrap().0;
    match within {
        Within::PassiveSubnet | Within::Subnet => net.subnet_scope(place, f).unwrap(),
        Within::PassivePlace | Within::Place => {
            let token = first(net, place);
            net.nested_scope(place, token, |nets| f(&mut *nets[0].1))
                .unwrap()
        }
        Within::InsidePassive => {
            let token = first(net, place);
            net.nested_scope(place, token, |nets| {
                let yard = &mut *nets[0].1;
                let tills = yard.place_named("Tills").unwrap();
                let token = first(yard, tills);
                yard.nested_scope(tills, token, |nets| f(&mut *nets[0].1))
                    .unwrap()
            })
            .unwrap()
        }
    }
}

/// On a clock that moves, a run wakes at the instant a try is due in any
/// net of its tree it launches tries in, not only in a net its step enters,
/// and launches it then (`rules/time.md` 20, 21, `firing.md` 27,
/// `nets-inside-nets.md` 22): with nothing else due, a run that ends sleeps
/// until it rather than end, a run given `until` launches it on the way,
/// and a run that goes on wakes for it. The till's first try fails at nine;
/// its next is due a second on. `Look`, in the net around, reads external
/// state and is never enabled: as the run's round asks it, after the
/// round's tries, the test moves the clock's source to the try's instant,
/// and on to `until` once the try has launched.
#[test]
fn a_run_on_a_clock_that_moves_wakes_for_a_try_due_in_any_net_of_its_tree() {
    let places = [
        Within::PassivePlace,
        Within::PassiveSubnet,
        Within::Place,
        Within::Subnet,
        Within::InsidePassive,
    ];
    let runs = [Driven::Ends, Driven::Until, Driven::Endless];
    for (within, driven, mode) in places.into_iter().flat_map(|within| {
        runs.into_iter().flat_map(move |driven| {
            [Mode::Sequential, Mode::Concurrent].map(|mode| (within, driven, mode))
        })
    }) {
        let case = format!("{within:?}, {driven:?}, {mode:?}");
        let hand = ManualTime::new(nine());
        let till = still(&[false, true], nothing, |charge| {
            charge.tries(2).inline();
        });
        let (charge, calls) = (till.charge, Arc::clone(&till.calls));
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let looked = look(&mut b);
        let place = match within {
            Within::PassivePlace | Within::Place => {
                let tills = b.place_nested::<Net>("Tills");
                if within == Within::PassivePlace {
                    b.stepping(tills, petritype::Stepping::Passive);
                }
                b.seed(tills, [till.net]);
                tills.id()
            }
            Within::PassiveSubnet | Within::Subnet => {
                let desk = b.subnet_place("Desk", till.net);
                if within == Within::PassiveSubnet {
                    b.stepping(desk, petritype::Stepping::Passive);
                }
                desk.id()
            }
            Within::InsidePassive => {
                let mut yard = NetBuilder::new();
                let tills = yard.place_nested::<Net>("Tills");
                yard.seed(tills, [till.net]);
                let shelf = b.place_nested::<Net>("Shelf");
                b.stepping(shelf, petritype::Stepping::Passive);
                b.seed(shelf, [yard.build().unwrap()]);
                shelf.id()
            }
        };
        let mut net = b.build().unwrap();
        net.record_events(true);
        let firing = with_till(&mut net, within, place, |till| {
            till.fire(charge).unwrap().expect("named")
        });
        assert!(firing.is_between_tries(), "{case}");
        net.drain_events().for_each(drop);
        let tried = hear(&mut net, |event| {
            matches!(innermost(event), Event::TryLaunched { .. })
        });

        let signal = drivers::RunSignal::new();
        let run_signal = signal.clone();
        let landed = firing.clone();
        let running = std::thread::spawn(move || {
            let summary = match driven {
                Driven::Ends => drivers::run(&mut net, mode, Limits::default()),
                Driven::Until => {
                    let limits = Limits {
                        until: Some(nine() + secs(5)),
                        ..Limits::default()
                    };
                    drivers::run(&mut net, mode, limits)
                }
                Driven::Endless => {
                    drivers::run_indefinitely(&mut net, mode, None, &run_signal, |_| {
                        if landed.outcome().is_some() {
                            run_signal.stop();
                        }
                    })
                }
            };
            (summary, net)
        });
        looked.recv_timeout(PATIENCE).expect("the run asks Look");
        hand.move_on(secs(1));
        // A run that ends ends once the try has landed.
        if driven != Driven::Ends {
            let launched = tried.recv_timeout(PATIENCE);
            // On to `until`; far on, should the try not have launched, to
            // fail rather than hang.
            let on = if launched.is_ok() {
                secs(4)
            } else {
                secs(3_600)
            };
            hand.move_on(on);
            if launched.is_err() {
                signal.stop();
            }
        }
        let (summary, mut net) = within_patience("the run", move || running.join()).unwrap();
        let summary = summary.unwrap();
        let launches: Vec<u128> = net
            .drain_events()
            .filter_map(|event| match innermost(&event) {
                Event::TryLaunched { launched_at, .. } => Some(at(*launched_at)),
                _ => None,
            })
            .collect();
        assert_eq!(launches, [1_000], "{case}: launched at its instant");
        assert!(firing.outcome().is_some_and(Outcome::landed), "{case}");
        assert_eq!(calls.load(Ordering::SeqCst), 2, "{case}");
        assert_eq!(summary.counts.landed, 1, "{case}");
        if driven == Driven::Until {
            assert_eq!(net.now(), nine() + secs(5), "{case}: on to until");
        }
    }
}

/// What a run tells of a firing between tries as it fails it: its kind
/// and the clock's reading then; `None` once the run has returned.
type FailedAt = Option<(FailureKind, SystemTime)>;

/// Where the till of [`late_till`] is: the net run where `None`, else as
/// [`Within`] says.
const LATE_TILLS: [Option<Within>; 3] = [None, Some(Within::Subnet), Some(Within::PassivePlace)];

/// A net run on `clock`, with `Look` ([`look`]), and a till in it whose
/// `Charge` has two inline tries, its next try ten seconds after one fails
/// and its deadline a second after its launch: the net run itself where
/// `within` is `None`, else its subnet `Desk` or the net of a token in its
/// passive place `Tills`. `Charge` is fired, its first try failing at
/// nine, and then switched off where `switched_off`. With what `Look`
/// says.
struct LateTill {
    net: Net,
    /// Where the till is, for [`in_till`].
    place: Option<(Within, petritype::PlaceId)>,
    firing: petritype::Firing,
    calls: Arc<AtomicU32>,
}

fn late_till(
    within: Option<Within>,
    clock: Clock,
    switched_off: bool,
) -> (LateTill, std::sync::mpsc::Receiver<()>) {
    let on_charge = |charge: &mut TransitionBuilder<'_>| {
        charge
            .tries(2)
            .inline()
            .wait_between_tries(Timing::after(secs(10)))
            .net_time_deadline(Timing::after(secs(1)));
    };
    let mut looked = None;
    let (mut net, charge, calls, place) = match within {
        None => {
            let till = till(&[false, true], clock, |b| looked = Some(look(b)), on_charge);
            (till.net, till.charge, till.calls, None)
        }
        Some(within) => {
            let till = still(&[false, true], nothing, on_charge);
            let mut b = NetBuilder::new();
            b.clock(clock);
            looked = Some(look(&mut b));
            let place = if within == Within::Subnet {
                b.subnet_place("Desk", till.net).id()
            } else {
                let tills = b.place_nested::<Net>("Tills");
                b.stepping(tills, petritype::Stepping::Passive);
                b.seed(tills, [till.net]);
                tills.id()
            };
            let mut net = b.build().unwrap();
            net.record_events(true);
            (net, till.charge, till.calls, Some((within, place)))
        }
    };
    let firing = in_till(&mut net, place, |till| {
        let firing = till.fire(charge).unwrap().expect("named");
        if switched_off {
            till.switch_off(charge).unwrap();
        }
        firing
    });
    assert!(firing.is_between_tries());
    net.drain_events().for_each(drop);
    let looked = looked.expect("Look is declared");
    (
        LateTill {
            net,
            place,
            firing,
            calls,
        },
        looked,
    )
}

/// That a run of a [`late_till`], which `ended` so, ended with its firing
/// failed past its deadline between tries, the try it last failed after
/// that: no second try, and its order back.
fn ended_past_its_deadline(
    case: &str,
    till: &mut LateTill,
    ended: &Result<drivers::RunSummary, DriverError>,
) {
    let Err(DriverError::FiringFailed { error, .. }) = ended else {
        panic!("{case}: {ended:?}");
    };
    assert_eq!(error.kind, FailureKind::DeadlinePassed, "{case}");
    assert_eq!(error.firing, till.firing.id(), "{case}");
    assert_between_tries(&till.firing);
    assert_eq!(
        error.error_text(),
        format!("{}; its try had failed: declined on call 1", error.error),
        "{case}: the try it last failed follows"
    );
    assert_eq!(
        till.calls.load(Ordering::SeqCst),
        1,
        "{case}: no second try"
    );
    assert!(
        !till
            .net
            .drain_events()
            .any(|event| matches!(innermost(&event), Event::TryLaunched { .. })),
        "{case}: no try launched"
    );
    let orders = in_till(&mut till.net, till.place, |till| {
        let orders = till.place_named("Orders").unwrap();
        till.count(orders)
    });
    assert_eq!(orders, 1, "{case}: the order is back");
}

/// On a clock that moves, a run wakes at the net-time deadline of a firing
/// between tries in any net of its tree it launches tries in, and fails it
/// there, past its deadline (`rules/time.md` 17, 21, `firing.md` 26): a run
/// that ends, one given `until` and one that goes on, in either mode, for a
/// [`late_till`] of each kind, whose next try is due after the deadline
/// or, its transition switched off, nowhere. As the run's round asks
/// `Look`, the test moves the clock's source to the deadline and hears the
/// failure there.
#[test]
fn a_run_on_a_clock_that_moves_wakes_for_a_deadline_between_tries() {
    for within in LATE_TILLS {
        for driven in [Driven::Ends, Driven::Until, Driven::Endless] {
            for mode in [Mode::Sequential, Mode::Concurrent] {
                for switched_off in [false, true] {
                    wakes_for_a_deadline_between_tries(within, driven, mode, switched_off);
                }
            }
        }
    }
}

/// One case of [`a_run_on_a_clock_that_moves_wakes_for_a_deadline_between_tries`].
fn wakes_for_a_deadline_between_tries(
    within: Option<Within>,
    driven: Driven,
    mode: Mode,
    switched_off: bool,
) {
    let case = format!("{within:?}, {driven:?}, {mode:?}, switched off {switched_off}");
    let hand = ManualTime::new(nine());
    let moving = Clock::simulated(nine()).rate(1.0).source(hand.clone());
    let (
        LateTill {
            mut net,
            place,
            firing,
            calls,
        },
        looked,
    ) = late_till(within, moving, switched_off);
    let (tell, heard) = std::sync::mpsc::channel::<FailedAt>();
    let told = Mutex::new(tell.clone());
    net.observe(move |event, _, net| {
        if let Event::Failed { kind, .. } = innermost(event) {
            let _ = told.lock().unwrap().send(Some((*kind, net.now())));
        }
    });

    let signal = drivers::RunSignal::new();
    let run_signal = signal.clone();
    let running = std::thread::spawn(move || {
        let ended = match driven {
            Driven::Ends => drivers::run(&mut net, mode, Limits::default()),
            Driven::Until => {
                let limits = Limits {
                    until: Some(nine() + secs(5)),
                    ..Limits::default()
                };
                drivers::run(&mut net, mode, limits)
            }
            Driven::Endless => drivers::run_indefinitely(&mut net, mode, None, &run_signal, |_| {}),
        };
        let _ = tell.send(None);
        (ended, net)
    });
    looked.recv_timeout(PATIENCE).expect("the run asks Look");
    hand.move_on(secs(1));
    let first = heard.recv_timeout(PATIENCE);
    // Far on, and stopped, should the run not have failed the firing, to
    // fail rather than hang.
    if !matches!(first, Ok(Some(_))) {
        hand.move_on(secs(3_600));
        signal.stop();
    }
    let (ended, net) = within_patience("the run", move || running.join()).unwrap();
    assert_eq!(
        first,
        Ok(Some((FailureKind::DeadlinePassed, nine() + secs(1)))),
        "{case}: failed at its deadline"
    );
    let mut till = LateTill {
        net,
        place,
        firing,
        calls,
    };
    ended_past_its_deadline(&case, &mut till, &ended);
}

/// On a clock that stands still, a run given an instant to run until
/// advances the clock to the net-time deadline of a firing between tries,
/// in any net of its tree it launches tries in, and fails it there, rather
/// than end there as if it waited for the clock (`rules/time.md` 17, 20,
/// `firing.md` 2): in either mode, for a [`late_till`] of each kind, its
/// transition switched on or off.
#[test]
fn a_run_until_on_a_clock_that_stands_still_fails_a_firing_between_tries_at_its_deadline() {
    let limits = Limits {
        until: Some(nine() + secs(5)),
        ..Limits::default()
    };
    for within in LATE_TILLS {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            for switched_off in [false, true] {
                let case = format!("{within:?}, {mode:?}, switched off {switched_off}");
                let (mut till, _) = late_till(within, Clock::simulated(nine()), switched_off);
                let ended = drivers::run(&mut till.net, mode, limits);
                assert_eq!(till.net.now(), nine() + secs(1), "{case}: at its deadline");
                ended_past_its_deadline(&case, &mut till, &ended);
            }
        }
    }
}

/// What a till has due by a run's `until`, for
/// [`a_run_until_on_a_clock_that_moves_does_what_is_due_by_then`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum DueBy {
    /// The deadline of its firing between tries, a second on, its next try
    /// later ([`late_till`]).
    Deadline,
    /// As `Deadline`, its transition switched off.
    SwitchedOff,
    /// The next try of its firing between tries, a second on
    /// ([`left_till`]).
    Try,
}

/// A till of [`due_by`].
enum DueTill {
    /// A [`late_till`], its deadline due.
    Late(LateTill),
    /// The net of a [`left_till`], its next try due.
    Left(Net),
}

impl DueTill {
    fn net(&mut self) -> &mut Net {
        match self {
            DueTill::Late(till) => &mut till.net,
            DueTill::Left(net) => net,
        }
    }
}

/// A till of [`late_till`] or [`left_till`] with what `due` says on
/// `clock`, `within` the net run; with its firing and what `Look` says.
fn due_by(
    within: Option<Within>,
    clock: Clock,
    due: DueBy,
) -> (DueTill, petritype::Firing, std::sync::mpsc::Receiver<()>) {
    if due == DueBy::Try {
        let (net, firing, looked) = left_till(within, clock, Left::Try, false);
        return (DueTill::Left(net), firing, looked);
    }
    let (till, looked) = late_till(within, clock, due == DueBy::SwitchedOff);
    let firing = till.firing.clone();
    (DueTill::Late(till), firing, looked)
}

/// How a run of a [`due_by`] till ended, in short: its failure's kind, or
/// whether it quiesced, what it waits for and how many firings landed.
fn ended_so(ended: &Result<drivers::RunSummary, DriverError>) -> String {
    match ended {
        Ok(summary) => format!(
            "quiesced {}, waiting {:?}, landed {}",
            summary.quiesced, summary.waiting, summary.counts.landed
        ),
        Err(DriverError::FiringFailed { error, .. }) => format!("failed {:?}", error.kind),
        Err(other) => format!("{other}"),
    }
}

/// A run given `until` on a clock that moves does by `until` what is due
/// then, as at any wake, and ends as a run on a clock that stands still
/// does (`rules/time.md` 20, 21, `firing.md` 2): with `until` at the
/// deadline of a firing between tries, or past it, it fails the firing
/// there, past its deadline, its transition switched on or off; with
/// `until` at its next try, or past it, it launches the try, which lands,
/// and the run ends at rest. For a till in the net run, in a subnet and in
/// a passive place's net, in either mode. As the run's round asks `Look`,
/// the test moves the clock's source on to `until` in one step, so that
/// the run next looks there.
#[test]
fn a_run_until_on_a_clock_that_moves_does_what_is_due_by_then() {
    for within in LATE_TILLS {
        for due in [DueBy::Deadline, DueBy::SwitchedOff, DueBy::Try] {
            for mode in [Mode::Sequential, Mode::Concurrent] {
                for until in [secs(1), secs(5)] {
                    does_what_is_due_by_until(within, due, mode, until);
                }
            }
        }
    }
}

/// One case of [`a_run_until_on_a_clock_that_moves_does_what_is_due_by_then`].
fn does_what_is_due_by_until(within: Option<Within>, due: DueBy, mode: Mode, until: Duration) {
    let case = format!("{within:?}, {due:?}, {mode:?}, until +{until:?}");
    let limits = Limits {
        until: Some(nine() + until),
        ..Limits::default()
    };
    let (mut still, _, _) = due_by(within, Clock::simulated(nine()), due);
    let ended_still = drivers::run(still.net(), mode, limits);

    let hand = ManualTime::new(nine());
    let moving = Clock::simulated(nine()).rate(1.0).source(hand.clone());
    let (mut till, firing, looked) = due_by(within, moving, due);
    let (tell, heard) = std::sync::mpsc::channel::<(&'static str, SystemTime)>();
    let tell = Mutex::new(tell);
    till.net().observe(move |event, _, net| {
        let what = match innermost(event) {
            Event::TryLaunched { .. } => "try launched",
            Event::Failed { kind, .. } if *kind == FailureKind::DeadlinePassed => "failed",
            _ => return,
        };
        let _ = tell.lock().unwrap().send((what, net.now()));
    });
    let running = std::thread::spawn(move || {
        let ended = drivers::run(till.net(), mode, limits);
        (ended, till)
    });
    looked.recv_timeout(PATIENCE).expect("the run asks Look");
    hand.move_on(until);
    // At `until` the run ends, whatever it does there.
    let (ended, mut till) = within_patience("the run", move || running.join()).unwrap();
    assert_eq!(
        ended_so(&ended),
        ended_so(&ended_still),
        "{case}: as on a clock that stands still"
    );
    assert_eq!(till.net().now(), nine() + until, "{case}");
    let what = if due == DueBy::Try {
        "try launched"
    } else {
        "failed"
    };
    assert_eq!(
        heard.try_recv(),
        Ok((what, nine() + until)),
        "{case}: done at until"
    );
    match &mut till {
        DueTill::Late(till) => ended_past_its_deadline(&case, till, &ended),
        DueTill::Left(net) => {
            let summary = ended.unwrap();
            assert_eq!(
                (summary.quiesced, summary.waiting, summary.counts.landed),
                (true, None, 1),
                "{case}"
            );
            assert!(firing.outcome().is_some_and(Outcome::landed), "{case}");
            let place = within.map(|within| {
                let name = if within == Within::Subnet {
                    "Desk"
                } else {
                    "Tills"
                };
                (within, net.place_named(name).unwrap())
            });
            let paid = in_till(net, place, |till| {
                let paid = till.place_named("Paid").unwrap();
                till.count(paid)
            });
            assert_eq!(paid, 1, "{case}: the order is paid");
        }
    }
}

/// `f` with the till: the net run where `place` is `None`, else the net
/// `within` it at that place.
fn in_till<R>(
    net: &mut Net,
    place: Option<(Within, petritype::PlaceId)>,
    f: impl FnOnce(&mut Net) -> R,
) -> R {
    match place {
        None => f(net),
        Some((within, place)) => with_till(net, within, place, f),
    }
}

/// What is left of a till's firing between tries.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Left {
    /// Its next try, a second on.
    Try,
    /// Its net-time deadline, a second on, before its next try.
    Deadline,
    /// Its deadline, a second on, its transition switched off.
    SwitchedOff,
    /// Nothing timed: no deadline, its transition switched off.
    Switch,
}

/// A net run on `clock`, with `Look` ([`look`]) and, where `ring`, `Ring`,
/// timed after 30 seconds, and a till in it whose `Charge`, of two inline
/// tries, has failed its first at nine and has `left` left: the net run
/// itself where `within` is `None`, else at its place as [`Within`] says.
/// With the firing and what `Look` says.
fn left_till(
    within: Option<Within>,
    clock: Clock,
    left: Left,
    ring: bool,
) -> (Net, petritype::Firing, std::sync::mpsc::Receiver<()>) {
    let on_charge = move |charge: &mut TransitionBuilder<'_>| {
        charge.tries(2).inline();
        if left != Left::Try {
            charge.wait_between_tries(Timing::after(secs(10)));
        }
        if matches!(left, Left::Deadline | Left::SwitchedOff) {
            charge.net_time_deadline(Timing::after(secs(1)));
        }
    };
    let around = |b: &mut NetBuilder| {
        let looked = look(b);
        if ring {
            let bell = b.place::<u32>("Bell");
            b.seed(bell, [1]);
            b.transition(
                "Ring",
                (TakeArc::new(bell).named("bell"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .timing(Timing::after(secs(30)));
        }
        looked
    };
    let mut looked = None;
    let (mut net, charge, place) = match within {
        None => {
            let till = till(
                &[false, true],
                clock,
                |b| looked = Some(around(b)),
                on_charge,
            );
            (till.net, till.charge, None)
        }
        Some(within) => {
            let till = still(&[false, true], nothing, on_charge);
            let mut b = NetBuilder::new();
            b.clock(clock);
            looked = Some(around(&mut b));
            let place = match within {
                Within::PassivePlace | Within::Place => {
                    let tills = b.place_nested::<Net>("Tills");
                    if within == Within::PassivePlace {
                        b.stepping(tills, petritype::Stepping::Passive);
                    }
                    b.seed(tills, [till.net]);
                    tills.id()
                }
                Within::PassiveSubnet | Within::Subnet => {
                    let desk = b.subnet_place("Desk", till.net);
                    if within == Within::PassiveSubnet {
                        b.stepping(desk, petritype::Stepping::Passive);
                    }
                    desk.id()
                }
                Within::InsidePassive => {
                    let mut yard = NetBuilder::new();
                    let tills = yard.place_nested::<Net>("Tills");
                    yard.seed(tills, [till.net]);
                    let shelf = b.place_nested::<Net>("Shelf");
                    b.stepping(shelf, petritype::Stepping::Passive);
                    b.seed(shelf, [yard.build().unwrap()]);
                    shelf.id()
                }
            };
            let mut net = b.build().unwrap();
            net.record_events(true);
            (net, till.charge, Some((within, place)))
        }
    };
    let firing = in_till(&mut net, place, |till| {
        let firing = till.fire(charge).unwrap().expect("named");
        if matches!(left, Left::SwitchedOff | Left::Switch) {
            till.switch_off(charge).unwrap();
        }
        firing
    });
    assert!(firing.is_between_tries());
    net.drain_events().for_each(drop);
    (net, firing, looked.expect("Look is declared"))
}

/// What a net waits for, in words.
fn said(waiting: &Option<petritype::Waiting>) -> Option<String> {
    waiting.as_ref().map(petritype::Waiting::to_string)
}

/// Where the till of a [`left_till`] is, in `waiting`'s words: ` (in the
/// net of ...)` for each net on the way down, innermost first.
fn said_where(net: &Net, within: Option<Within>) -> String {
    let token = |net: &Net, place: &str| {
        let place = net.place_named(place).unwrap();
        net.tokens(place).next().unwrap().0
    };
    match within {
        None => String::new(),
        Some(Within::Subnet | Within::PassiveSubnet) => {
            " (in the net of the subnet place \"Desk\")".to_owned()
        }
        Some(Within::Place | Within::PassivePlace) => format!(
            " (in the net of token {} of place \"Tills\")",
            token(net, "Tills")
        ),
        Some(Within::InsidePassive) => {
            let shelf = net.place_named("Shelf").unwrap();
            let carried = token(net, "Shelf");
            let yard = net.nested(shelf, carried).unwrap()[0].1;
            format!(
                " (in the net of token {} of place \"Tills\") (in the net of token {carried} \
                 of place \"Shelf\")",
                token(yard, "Tills")
            )
        }
    }
}

/// What `waiting` says of the net of a [`left_till`] without `Ring`.
fn waits_for(net: &Net, within: Option<Within>, left: Left) -> String {
    let switch = "firing 1 of transition \"Charge\" waits between tries for its transition to be \
                  switched on";
    let due = match left {
        Left::Try => "the next try of firing 1 of transition \"Charge\" is due at \
                      2027-01-15T08:00:01.000Z"
            .to_owned(),
        Left::Deadline => "firing 1 of transition \"Charge\" reaches its net_time_deadline at \
                           2027-01-15T08:00:01.000Z"
            .to_owned(),
        Left::SwitchedOff => {
            format!("{switch}, and reaches its net_time_deadline at 2027-01-15T08:00:01.000Z")
        }
        Left::Switch => return format!("{switch}{}", said_where(net, within)),
    };
    format!("waits for the clock: {due}{}", said_where(net, within))
}

/// The nets a till may be in, for [`left_till`].
const LEFT_TILLS: [Option<Within>; 5] = [
    None,
    Some(Within::Subnet),
    Some(Within::PassivePlace),
    Some(Within::PassiveSubnet),
    Some(Within::InsidePassive),
];

/// What a net says it waits for, and when it is next due, is what a run
/// does there, for a firing between tries anywhere in the tree it launches
/// tries in, a passive place's net included (`rules/time.md` 20, 21): with
/// its next try or its deadline left, the net waits for the clock, and
/// where its transition is switched off, for its switch as well, its
/// deadline said; `next_due` is that instant. On a clock that stands still
/// a run ends there in those words; on one that moves, a run that ends at
/// `until` says them, and one that ends sleeps until that instant and
/// launches the try, or fails the firing, there.
#[test]
fn a_net_waits_for_the_clock_wherever_a_run_sleeps_for_a_firing_between_tries() {
    for within in LEFT_TILLS {
        for left in [Left::Try, Left::Deadline, Left::SwitchedOff] {
            for mode in [Mode::Sequential, Mode::Concurrent] {
                says_what_a_run_does(within, left, mode);
            }
        }
    }
}

/// One case of
/// [`a_net_waits_for_the_clock_wherever_a_run_sleeps_for_a_firing_between_tries`].
fn says_what_a_run_does(within: Option<Within>, left: Left, mode: Mode) {
    let case = format!("{within:?}, {left:?}, {mode:?}");
    let due = Some(nine() + secs(1));

    let (mut net, _, _) = left_till(within, Clock::simulated(nine()), left, false);
    let words = waits_for(&net, within, left);
    assert_eq!(
        said(&net.waiting()).as_deref(),
        Some(words.as_str()),
        "{case}"
    );
    assert_eq!(net.next_due(), due, "{case}");
    let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
    assert_eq!(
        (
            summary.quiesced,
            said(&summary.waiting).as_deref(),
            net.now()
        ),
        (false, Some(words.as_str()), nine()),
        "{case}: a run on a clock that stands still ends there"
    );

    let moving = || {
        Clock::simulated(nine())
            .rate(1.0)
            .source(ManualTime::new(nine()))
    };
    let (mut net, _, _) = left_till(within, moving(), left, false);
    assert_eq!(
        said(&net.waiting()).as_deref(),
        Some(words.as_str()),
        "{case}"
    );
    assert_eq!(net.next_due(), due, "{case}");
    let until = Limits {
        until: Some(nine()),
        ..Limits::default()
    };
    let summary = drivers::run(&mut net, mode, until).unwrap();
    assert_eq!(
        (summary.quiesced, said(&summary.waiting).as_deref()),
        (false, Some(words.as_str())),
        "{case}: a run on a clock that moves ends at until"
    );

    let hand = ManualTime::new(nine());
    let moving = Clock::simulated(nine()).rate(1.0).source(hand.clone());
    let (mut net, firing, looked) = left_till(within, moving, left, false);
    let (tell, heard) = std::sync::mpsc::channel::<(&'static str, SystemTime)>();
    let tell = Mutex::new(tell);
    net.observe(move |event, _, net| {
        let what = match innermost(event) {
            Event::TryLaunched { .. } => "try launched",
            Event::Failed { kind, .. } if *kind == FailureKind::DeadlinePassed => "failed",
            _ => return,
        };
        let _ = tell.lock().unwrap().send((what, net.now()));
    });
    let running = std::thread::spawn(move || {
        let ended = drivers::run(&mut net, mode, Limits::default());
        (ended, net)
    });
    looked.recv_timeout(PATIENCE).expect("the run asks Look");
    hand.move_on(secs(1));
    let woke = heard.recv_timeout(PATIENCE);
    // Far on, should the run not have woken, to fail rather than hang.
    if woke.is_err() {
        hand.move_on(secs(3_600));
    }
    let (ended, _) = within_patience("the run", move || running.join()).unwrap();
    let what = if left == Left::Try {
        "try launched"
    } else {
        "failed"
    };
    assert_eq!(
        woke.map(|(what, at)| (what, Some(at))),
        Ok((what, due)),
        "{case}: the run woke at next_due"
    );
    match left {
        Left::Try => {
            let summary = ended.unwrap();
            assert!(firing.outcome().is_some_and(Outcome::landed), "{case}");
            assert_eq!((summary.quiesced, summary.waiting), (true, None), "{case}");
        }
        _ => assert!(
            matches!(
                &ended,
                Err(DriverError::FiringFailed { error, .. })
                    if error.kind == FailureKind::DeadlinePassed
            ),
            "{case}: {ended:?}"
        ),
    }
}

/// A firing between tries whose transition is switched off, with no
/// deadline, wakes no run: a run ends, saying the firing waits for its
/// switch, wherever it is in the tree it launches tries in, said where,
/// and `next_due` is `None`. Where a timed transition is due later in the
/// net run, a run sleeps until it: the net waits for the clock, and
/// `next_due` and the run's wake are its instant.
#[test]
fn a_firing_held_by_its_switch_is_said_where_it_is_and_after_the_clock() {
    for within in LEFT_TILLS {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            let case = format!("{within:?}, {mode:?}");
            let (mut net, _, _) = left_till(within, Clock::simulated(nine()), Left::Switch, false);
            let words = waits_for(&net, within, Left::Switch);
            assert_eq!(
                said(&net.waiting()).as_deref(),
                Some(words.as_str()),
                "{case}"
            );
            assert_eq!(net.next_due(), None, "{case}");
            let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
            assert_eq!(
                (summary.quiesced, said(&summary.waiting).as_deref()),
                (false, Some(words.as_str())),
                "{case}"
            );

            let (net, _, _) = left_till(within, Clock::simulated(nine()), Left::Switch, true);
            assert_eq!(
                said(&net.waiting()).as_deref(),
                Some(
                    "waits for the clock: transition \"Ring\" is due to fire at \
                     2027-01-15T08:00:30.000Z"
                ),
                "{case}: Ring is due later"
            );
            assert_eq!(net.next_due(), Some(nine() + secs(30)), "{case}");

            let hand = ManualTime::new(nine());
            let moving = Clock::simulated(nine()).rate(1.0).source(hand.clone());
            let (mut net, _, looked) = left_till(within, moving, Left::Switch, true);
            let words = waits_for(&net, within, Left::Switch);
            let (tell, rang) = std::sync::mpsc::channel::<SystemTime>();
            let tell = Mutex::new(tell);
            net.observe(move |event, _, net| {
                if let Event::Launched { .. } = event {
                    let _ = tell.lock().unwrap().send(net.now());
                }
            });
            let running = std::thread::spawn(move || {
                let summary = drivers::run(&mut net, mode, Limits::default());
                (summary, net)
            });
            looked.recv_timeout(PATIENCE).expect("the run asks Look");
            hand.move_on(secs(30));
            let at = rang.recv_timeout(PATIENCE);
            if at.is_err() {
                hand.move_on(secs(3_600));
            }
            let (summary, _) = within_patience("the run", move || running.join()).unwrap();
            assert_eq!(at, Ok(nine() + secs(30)), "{case}: Ring, at its instant");
            assert_eq!(
                said(&summary.unwrap().waiting).as_deref(),
                Some(words.as_str()),
                "{case}: and then the switch"
            );
        }
    }
}

/// What lands and launches the tries due in a tree from the top: a run, in
/// either mode, or `catch_up_deep`.
const FROM_THE_TOP: [Option<Mode>; 3] = [Some(Mode::Sequential), Some(Mode::Concurrent), None];

/// A run of `net` on a clock that stands still, or its `catch_up_deep`.
fn from_the_top(net: &mut Net, how: Option<Mode>) {
    match how {
        Some(mode) => {
            drivers::run(net, mode, Limits::default()).unwrap();
        }
        None => {
            net.catch_up_deep().unwrap();
        }
    }
}

/// A try due in a subnet held still by a firing reserved on one of its
/// ports, or in a net inside it, waits until that firing ends, as
/// everything new there does: a run of the net around and its
/// `catch_up_deep` launch it only then (`rules/nets-inside-nets.md` 5,
/// `firing.md` 27). The subnet at `Desk` is the till, or, `deeper`, a net
/// whose place `Tills` holds it.
#[test]
fn a_try_due_in_a_subnet_held_at_a_port_waits_until_the_hold_ends() {
    for deeper in [false, true] {
        for how in FROM_THE_TOP {
            let case = format!("deeper {deeper}, {how:?}");
            let till = still(
                &[false, true],
                |b| {
                    if !deeper {
                        let inbox = b.place::<u32>("Inbox");
                        b.port(inbox);
                    }
                },
                |charge| {
                    charge.tries(2).inline();
                },
            );
            let (charge, calls) = (till.charge, Arc::clone(&till.calls));
            let subnet = if deeper {
                let mut b = NetBuilder::new();
                let inbox = b.place::<u32>("Inbox");
                b.port(inbox);
                let tills = b.place_nested::<Net>("Tills");
                b.seed(tills, [till.net]);
                b.build().unwrap()
            } else {
                till.net
            };
            let mut b = NetBuilder::new();
            b.clock(Clock::simulated(nine()));
            let letters = b.place::<u32>("Letters");
            b.seed(letters, [7]);
            let desk = b.subnet_place("Desk", subnet);
            let inbox = b.port_of::<u32>(desk, "Inbox");
            let post = b
                .transition(
                    "Post",
                    (TakeArc::new(letters).named("letter"),),
                    (inbox.named("letter").passing_on("letter"),),
                    |letter: Lent<u32>| (letter.pass_on(),),
                )
                .waits_for_launch()
                .inline()
                .id();
            let mut net = b.build().unwrap();
            let firing = net
                .subnet_scope(desk.id(), |subnet| {
                    if !deeper {
                        return subnet.fire(charge).unwrap();
                    }
                    let tills = subnet.place_named("Tills").unwrap();
                    let token = subnet.tokens(tills).next().unwrap().0;
                    subnet
                        .nested_scope(tills, token, |nets| nets[0].1.fire(charge).unwrap())
                        .unwrap()
                })
                .unwrap()
                .expect("named");
            assert!(firing.is_between_tries(), "{case}");
            assert!(net.fire(post).unwrap().expect("named").is_reserved());
            assert_eq!(net.subnet_held_by(desk.id()), Some(post), "{case}");
            net.advance_to(nine() + secs(1)).unwrap();

            from_the_top(&mut net, how);
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{case}: the try waits");
            assert!(firing.is_between_tries(), "{case}");

            net.launch_with(post, petritype::control::Value::None, Launch::WAIT)
                .unwrap();
            assert_eq!(net.subnet_held_by(desk.id()), None, "{case}");
            from_the_top(&mut net, how);
            assert_eq!(calls.load(Ordering::SeqCst), 2, "{case}: let go, tried");
            assert!(firing.outcome().is_some_and(Outcome::landed), "{case}");
        }
    }
}

/// A try due in a net held still for a firable transition of the net around
/// that waits for its token waits until a choice of the net around ends the
/// hold, as everything new there does. `Move` takes the till from `Yard` to
/// `Moved`, both passive, and waits while `Work` is in flight there, since
/// it has two tries; an
/// unnamed fire that finds it waiting holds the till. A run of the net
/// around fires `Move` once `Work` has landed and launches the try only
/// then, and its `catch_up_deep` leaves it until a choice has fired `Move`
/// (`rules/nets-inside-nets.md` 21, `firing.md` 27). With `window`, `Yard`
/// is a window onto the port `Bay` of the subnet at `Desk`, so that the net
/// held is two levels down.
#[test]
fn a_try_due_in_a_net_held_for_a_waiting_transition_waits_until_the_hold_ends() {
    for (window, how) in [false, true]
        .into_iter()
        .flat_map(|window| FROM_THE_TOP.map(|how| (window, how)))
    {
        let case = format!("window {window}, {how:?}");
        let gate = Gate::new();
        let held = gate.clone();
        let mut work = None;
        let till = still(
            &[false, true],
            |b| {
                let jobs = b.place::<u32>("Jobs");
                let done = b.place::<u32>("Done");
                b.seed(jobs, [1]);
                let declared = b.transition(
                    "Work",
                    (TakeArc::new(jobs).named("job"),),
                    (done.named("job").passing_on("job"),),
                    move |job: Lent<u32>| {
                        held.pass();
                        (job.pass_on(),)
                    },
                );
                work = Some(declared.id());
            },
            |charge| {
                charge.tries(2).inline();
            },
        );
        let (charge, work, calls) = (till.charge, work.unwrap(), Arc::clone(&till.calls));
        // How many calls `Charge` had had when `Move` fired.
        let seen = Arc::new(AtomicU32::new(0));
        let (looked, counted) = (Arc::clone(&seen), Arc::clone(&calls));
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()));
        let yard = if window {
            let mut desk = NetBuilder::new();
            let bay = desk.place_nested::<Net>("Bay");
            desk.port(bay);
            desk.stepping(bay, petritype::Stepping::Passive);
            desk.seed(bay, [till.net]);
            let desk = b.subnet_place("Desk", desk.build().unwrap());
            b.port_of::<Net>(desk, "Bay")
        } else {
            let yard = b.place_nested::<Net>("Yard");
            b.stepping(yard, petritype::Stepping::Passive);
            b.seed(yard, [till.net]);
            yard
        };
        let moved = b.place_nested::<Net>("Moved");
        b.stepping(moved, petritype::Stepping::Passive);
        b.transition(
            "Move",
            (TakeArc::new(yard).named("till"),),
            (moved.named("till").passing_on("till"),),
            move |till: Lent<Net>| {
                looked.store(counted.load(Ordering::SeqCst), Ordering::SeqCst);
                (till.pass_on(),)
            },
        )
        .inline()
        .tries(2);
        let mut net = b.build().unwrap();
        let token = net.tokens(yard.id()).next().unwrap().0;
        let (working, firing) = net
            .nested_scope(yard.id(), token, |nets| {
                let till = &mut *nets[0].1;
                let working = till.fire(work).unwrap().expect("named");
                (working, till.fire(charge).unwrap().expect("named"))
            })
            .unwrap();
        assert!(firing.is_between_tries(), "{case}");
        assert_eq!(net.fire(None).unwrap(), None, "{case}: Move waits");
        net.nested_scope(yard.id(), token, |nets| {
            let refused = nets[0].1.fire(None);
            assert!(
                matches!(refused, Err(NetError::NetHeld(_))),
                "{case}: {refused:?}"
            );
        })
        .unwrap();
        net.advance_to(nine() + secs(1)).unwrap();

        if how.is_none() {
            net.catch_up_deep().unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{case}: the try waits");
            assert!(firing.is_between_tries(), "{case}");
            gate.open();
            net.nested_scope(yard.id(), token, |nets| {
                assert!(nets[0].1.wait(&[working]).unwrap()[0].landed());
            })
            .unwrap();
            assert!(net.fire(None).unwrap().is_some(), "{case}: Move");
        } else {
            gate.open();
        }
        from_the_top(&mut net, how);
        assert_eq!(
            seen.load(Ordering::SeqCst),
            1,
            "{case}: Move fired before the try"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2, "{case}: let go, tried");
        assert!(firing.outcome().is_some_and(Outcome::landed), "{case}");
    }
}

/// Where the function `Slow` is abandoned, beside the till or around it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Slow {
    /// In the net `X` beside the till in `Tills`: launched, its thread held
    /// at a gate, and cancelled.
    Beside,
    /// In the net around: launched, its thread held at a gate, and found
    /// past its real-time limit by a catch-up of that net.
    Around,
    /// As `Around`, but found past its limit by the `catch_up_deep` that
    /// would launch the try, which looks at the net around first.
    AroundFoundThere,
}

/// A try due in a net waits while a function is abandoned in a net beside
/// it or in the net around it, as everything new in the tree does
/// (`rules/firing.md` 19, 27): `catch_up_deep` of the net around leaves it
/// until the function has returned and launches it then, and a run ends
/// naming the function. The net around's passive place `Tills` holds the
/// till `W`, whose `Charge` has failed once and is between tries, and,
/// `Beside`, the net `X`; the clock is moved by hand to the try's due
/// instant.
#[test]
fn a_try_due_waits_while_a_function_is_abandoned_elsewhere_in_the_tree() {
    for slow in [Slow::Beside, Slow::Around, Slow::AroundFoundThere] {
        for how in FROM_THE_TOP {
            if slow == Slow::AroundFoundThere && how.is_some() {
                continue;
            }
            let case = format!("{slow:?}, {how:?}");
            let till = still(&[false, true], nothing, |charge| {
                charge.tries(2).inline();
            });
            let (charge, calls) = (till.charge, Arc::clone(&till.calls));
            let gate = Gate::new();
            // `Slow`, on a thread, holds its job at the gate; its
            // real-time limit is 50 ms on the source `hand`.
            let declare_slow = |b: &mut NetBuilder| {
                let held = gate.clone();
                let jobs = b.place::<u32>("Jobs");
                let done = b.place::<u32>("Done");
                b.seed(jobs, [1]);
                b.transition(
                    "Slow",
                    (TakeArc::new(jobs).named("job"),),
                    (done.named("job").passing_on("job"),),
                    move |job: Lent<u32>| {
                        held.pass();
                        (job.pass_on(),)
                    },
                )
                .real_time_limit(millis(50))
                .id()
            };
            let hand = ManualTime::new(nine());
            let mut b = NetBuilder::new();
            b.clock(Clock::simulated(nine()).source(hand.clone()));
            let tills = b.place_nested::<Net>("Tills");
            b.stepping(tills, petritype::Stepping::Passive);
            let slow_id = if slow == Slow::Beside {
                let mut x = NetBuilder::new();
                let slow_id = declare_slow(&mut x);
                b.seed(tills, [till.net, x.build().unwrap()]);
                slow_id
            } else {
                b.seed(tills, [till.net]);
                declare_slow(&mut b)
            };
            let mut net = b.build().unwrap();
            let carried: Vec<_> = net.tokens(tills.id()).map(|(token, _)| token).collect();
            let firing = net
                .nested_scope(tills.id(), carried[0], |nets| {
                    nets[0].1.fire(charge).unwrap().expect("named")
                })
                .unwrap();
            assert!(firing.is_between_tries(), "{case}");
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{case}");

            if slow == Slow::Beside {
                net.nested_scope(tills.id(), carried[1], |nets| {
                    let x = &mut *nets[0].1;
                    x.fire(slow_id).unwrap().expect("named");
                    gate.arrivals(1);
                    assert_eq!(x.cancel_in_flight().len(), 1, "{case}");
                })
                .unwrap();
            } else {
                net.fire(slow_id).unwrap().expect("named");
                gate.arrivals(1);
                hand.move_on(millis(60));
                if slow == Slow::Around {
                    net.catch_up().unwrap();
                }
            }
            if slow != Slow::AroundFoundThere {
                assert_eq!(
                    net.in_flight_summary().abandoned,
                    1,
                    "{case}: Slow is abandoned"
                );
            }
            net.advance_to(nine() + secs(1)).unwrap();
            let returns = Returns::of(&mut net);

            match how {
                Some(mode) => {
                    let ended = drivers::run(&mut net, mode, Limits::default());
                    assert!(
                        matches!(&ended, Err(DriverError::FunctionStillRunning { error, .. }) if error.name == "Slow"),
                        "{case}: {ended:?}"
                    );
                }
                None => {
                    net.catch_up_deep().unwrap();
                }
            }
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{case}: the try waits");
            assert!(firing.is_between_tries(), "{case}");
            assert_eq!(
                net.in_flight_summary().abandoned,
                1,
                "{case}: Slow is abandoned"
            );

            gate.open();
            returns.next();
            from_the_top(&mut net, how);
            assert_eq!(
                calls.load(Ordering::SeqCst),
                2,
                "{case}: Slow returned, tried"
            );
            assert!(firing.outcome().is_some_and(Outcome::landed), "{case}");
        }
    }
}

/// `catch_up` and `catch_up_deep` hand back every firing they end, even when
/// another firing is swept while landing a returned transition function or
/// an inline retry.
#[test]
fn catch_up_hands_back_firings_swept_while_landing_another() {
    // 1. Returned firing (lands) alongside a between-tries firing whose
    //    net-time deadline has passed.
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    let done = b.place::<u32>("Done");
    b.seed(a, [1]);
    b.seed(c, [2]);
    let quick = b
        .transition(
            "Quick",
            (TakeArc::new(a).named("a"),),
            (done.named("done"),),
            move |x: Lent<u32>| {
                held.pass();
                (*x,)
            },
        )
        .id();
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(c).named("c"),),
            (done.named("done"),),
            |_: Lent<u32>| -> Result<(u32,), Declined> { Err(Declined(1)) },
        )
        .inline()
        .tries(3)
        .wait_between_tries(Timing::after(millis(100)))
        .net_time_deadline(Timing::after(millis(1)))
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let f1 = net.fire(quick).unwrap().unwrap();
    gate.arrivals(1);
    let f2 = net.fire(charge).unwrap().unwrap();
    assert!(f2.is_between_tries());
    gate.open();
    returns.next();
    net.advance_by(millis(1)).unwrap();
    let ended = net.catch_up().unwrap();
    assert_eq!(ended, [f1.clone(), f2.clone()]);
    assert!(f1.outcome().is_some_and(Outcome::landed));
    assert_eq!(
        f2.outcome().and_then(Outcome::failure).map(|f| f.kind),
        Some(FailureKind::DeadlinePassed)
    );

    // 2. Returned firing that fails and goes between tries alongside a
    //    between-tries firing whose wait failed after a parameter change.
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    b.param("pause", secs(1));
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    let done = b.place::<u32>("Done");
    b.seed(a, [1]);
    b.seed(c, [2]);
    let retry = b
        .transition(
            "Retry",
            (TakeArc::new(a).named("a"),),
            (done.named("done"),),
            move |_: Lent<u32>| -> Result<(u32,), Declined> {
                held.pass();
                Err(Declined(1))
            },
        )
        .tries(2)
        .wait_between_tries(Timing::after(secs(1)))
        .id();
    let wait_fail = b
        .transition(
            "WaitFail",
            (TakeArc::new(c).named("c"),),
            (done.named("done"),),
            |_: Lent<u32>| -> Result<(u32,), Declined> { Err(Declined(1)) },
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(petritype::Parameter::named("pause")))
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let f1 = net.fire(retry).unwrap().unwrap();
    gate.arrivals(1);
    let f2 = net.fire(wait_fail).unwrap().unwrap();
    assert!(f2.is_between_tries());
    gate.open();
    returns.next();
    net.set_param("pause", Duration::from_secs(1 << 63))
        .unwrap();
    let ended = net.catch_up().unwrap();
    assert_eq!(ended, std::slice::from_ref(&f2));
    assert!(f1.is_between_tries());
    assert!(f1.outcome().is_none());
    assert_eq!(
        f2.outcome().and_then(Outcome::failure).map(|f| f.kind),
        Some(FailureKind::NetFunction)
    );

    // 3. Two returned firings where the second returned past its deadline.
    let gate1 = Gate::new();
    let gate2 = Gate::new();
    let (h1, h2) = (gate1.clone(), gate2.clone());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    let done = b.place::<u32>("Done");
    b.seed(a, [1]);
    b.seed(c, [2]);
    let first = b
        .transition(
            "First",
            (TakeArc::new(a).named("a"),),
            (done.named("done"),),
            move |x: Lent<u32>| {
                h1.pass();
                (*x,)
            },
        )
        .id();
    let late = b
        .transition(
            "Late",
            (TakeArc::new(c).named("c"),),
            (done.named("done"),),
            move |x: Lent<u32>| {
                h2.pass();
                (*x,)
            },
        )
        .net_time_deadline(Timing::after(millis(1)))
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let f1 = net.fire(first).unwrap().unwrap();
    let f2 = net.fire(late).unwrap().unwrap();
    gate1.arrivals(1);
    gate2.arrivals(1);
    net.advance_by(millis(1)).unwrap();
    gate1.open();
    gate2.open();
    returns.next();
    returns.next();
    let ended = net.catch_up().unwrap();
    assert_eq!(ended, [f1.clone(), f2.clone()]);
    assert!(f1.outcome().is_some_and(Outcome::landed));
    assert_eq!(
        f2.outcome().and_then(Outcome::failure).map(|f| f.kind),
        Some(FailureKind::DeadlinePassed)
    );

    // 4. An inline retry whose transition function moves time past another
    //    firing's deadline before landing during `catch_up`, which had failed
    //    what was out of time first: the next call fails that firing.
    let hand = ManualTime::new(nine());
    let advance_during_retry = hand.clone();
    let gate = Gate::new();
    let held = gate.clone();
    let calls = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&calls);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    let done = b.place::<u32>("Done");
    b.seed(a, [1]);
    b.seed(c, [2]);
    let inline_retry = b
        .transition(
            "InlineRetry",
            (TakeArc::new(a).named("a"),),
            (done.named("done"),),
            move |x: Lent<u32>| -> Result<(u32,), Declined> {
                if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(Declined(1))
                } else {
                    advance_during_retry.move_on(millis(50));
                    Ok((*x,))
                }
            },
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(millis(1)))
        .id();
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(c).named("c"),),
            (done.named("done"),),
            move |x: Lent<u32>| {
                held.pass();
                (*x,)
            },
        )
        .net_time_deadline(Timing::after(millis(10)))
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let f1 = net.fire(inline_retry).unwrap().unwrap();
    assert!(f1.is_between_tries());
    let f2 = net.fire(slow).unwrap().unwrap();
    gate.arrivals(1);
    hand.move_on(millis(1));
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&f1));
    assert!(
        f2.outcome().is_none(),
        "its deadline passed as the call worked"
    );
    assert_eq!(net.catch_up().unwrap(), std::slice::from_ref(&f2));
    assert!(f1.outcome().is_some_and(Outcome::landed));
    assert_eq!(
        f2.outcome().and_then(Outcome::failure).map(|f| f.kind),
        Some(FailureKind::DeadlinePassed)
    );
    gate.open();
    returns.next();
    net.catch_up().unwrap();

    // 5. `catch_up_deep` returns swept firings in a nested net alongside a
    //    returned firing.
    let gate = Gate::new();
    let held = gate.clone();
    let mut inner_b = NetBuilder::new();
    let a = inner_b.place::<u32>("A");
    let c = inner_b.place::<u32>("C");
    let done = inner_b.place::<u32>("Done");
    inner_b.seed(a, [1]);
    inner_b.seed(c, [2]);
    let inner_quick = inner_b
        .transition(
            "Quick",
            (TakeArc::new(a).named("a"),),
            (done.named("done"),),
            move |x: Lent<u32>| {
                held.pass();
                (*x,)
            },
        )
        .id();
    let inner_charge = inner_b
        .transition(
            "Charge",
            (TakeArc::new(c).named("c"),),
            (done.named("done"),),
            |_: Lent<u32>| -> Result<(u32,), Declined> { Err(Declined(1)) },
        )
        .inline()
        .tries(3)
        .wait_between_tries(Timing::after(millis(100)))
        .net_time_deadline(Timing::after(millis(1)))
        .id();
    let inner = inner_b.build().unwrap();
    let mut outer_b = NetBuilder::new();
    outer_b.clock(Clock::simulated(nine()));
    let sub = outer_b.subnet_place("Sub", inner);
    let mut outer = outer_b.build().unwrap();
    let (returns, f1, f2) = outer
        .subnet_scope(sub.id(), |inner| {
            let returns = Returns::of(inner);
            let f1 = inner.fire(inner_quick).unwrap().unwrap();
            gate.arrivals(1);
            let f2 = inner.fire(inner_charge).unwrap().unwrap();
            (returns, f1, f2)
        })
        .unwrap();
    gate.open();
    returns.next();
    outer.advance_by(millis(1)).unwrap();
    let ended = outer.catch_up_deep().unwrap();
    assert_eq!(ended.len(), 2);
    assert_eq!(ended[0].id(), f1.id());
    assert_eq!(ended[1].id(), f2.id());
    assert!(f1.outcome().is_some_and(Outcome::landed));
    assert_eq!(
        f2.outcome().and_then(Outcome::failure).map(|f| f.kind),
        Some(FailureKind::DeadlinePassed)
    );
}

/// A firing whose try timed out and went between tries with its function
/// still running, and which is then cancelled while between tries, puts its
/// taken tokens back held by that abandoned function until the net notices
/// the function returned: kept answers stay consistent and `token_held_by`
/// names the abandoned firing until `FunctionReturned`.
#[test]
fn a_firing_cancelled_between_tries_while_its_timed_out_try_runs_keeps_its_put_back_tokens_held() {
    let hand = ManualTime::new(nine());
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).source(hand.clone()));
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1, 2]);
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            move |order: Lent<u32>| {
                held.pass();
                (*order,)
            },
        )
        .auto_concurrency(2)
        .tries(3)
        .real_time_limit(secs(5))
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(true);
    let returns = Returns::of(&mut net);
    let first_token = net.tokens(orders.id()).next().unwrap().0;

    let firing = net.fire(charge).unwrap().unwrap();
    gate.arrivals(1);
    hand.move_on(secs(5));

    // `cancel_in_flight` sweeps try 1 past its real-time limit into
    // between-tries (abandoning the running transition function), then
    // cancels the between-tries firing and puts `first_token` back into
    // `Orders`.
    let ended = net.cancel_in_flight();
    assert_eq!(ended, std::slice::from_ref(&firing));
    assert_eq!(net.abandoned().len(), 1);
    assert_eq!(
        net.token_held_by(orders.id(), first_token)
            .iter()
            .map(|h| h.firing)
            .collect::<Vec<_>>(),
        [firing.id()],
        "the abandoned try function still holds the token put back"
    );
    // Reading enabling degree caches answers while `first_token` is held.
    assert_eq!(net.transition_status(charge).unwrap().enabling_degree, 1);

    // Once the abandoned transition function returns and `catch_up` notices
    // it, `first_token` becomes free inside the net call and kept answers
    // are invalidated.
    gate.open();
    returns.next();
    assert_eq!(
        net.transition_status(charge).unwrap().enabling_degree,
        1,
        "still held until a call on the net notices the return"
    );
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty());
    assert!(net.token_held_by(orders.id(), first_token).is_empty());
    assert_eq!(net.transition_status(charge).unwrap().enabling_degree, 2);
}

/// When one look finds both a firing's real-time limit and its net-time
/// deadline passed while tries remain, the try fails as timed out and the
/// firing immediately ends as past its deadline within the same call, never
/// resting between tries past its deadline.
#[test]
fn a_try_past_both_real_time_limit_and_net_time_deadline_ends_in_one_sweep() {
    // 1. Threaded transition function still parked when both limits pass:
    //    `catch_up` fails try 1 as timed out (abandoned) and immediately
    //    ends the firing as `DeadlinePassed`, handing it back and
    //    unblocking subsequent advances.
    let hand = ManualTime::new(nine());
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).source(hand.clone()));
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            move |order: Lent<u32>| {
                held.pass();
                (*order,)
            },
        )
        .tries(3)
        .wait_between_tries(Timing::after(millis(500)))
        .net_time_deadline(Timing::after(secs(3)))
        .real_time_limit(millis(2_500))
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(true);
    net.record_events(true);
    let returns = Returns::of(&mut net);

    let firing = net.fire(charge).unwrap().unwrap();
    gate.arrivals(1);
    assert_eq!(net.advance().unwrap(), nine() + secs(3));
    hand.move_on(millis(2_500));

    let ended = net.catch_up().unwrap();
    assert_eq!(ended, std::slice::from_ref(&firing));
    assert!(net.firings_in_flight().is_empty());
    assert!(net.firings_between_tries().is_empty());
    assert_eq!(net.abandoned().len(), 1);
    assert_eq!(
        firing
            .outcome()
            .and_then(Outcome::failure)
            .map(|failed| failed.kind),
        Some(FailureKind::DeadlinePassed)
    );
    assert_between_tries(&firing);
    assert_eq!(net.count(orders.id()), 1, "token returned to Orders");
    let words = told(&mut net);
    assert_eq!(words.len(), 3, "{words:?}");
    assert!(words[0] == "launched", "{words:?}");
    assert!(
        words[1].starts_with("try_failed 1 TimedOut") && words[1].ends_with("abandoned"),
        "{words:?}"
    );
    assert!(words[2].starts_with("failed DeadlinePassed"), "{words:?}");
    // Nothing remains due at the expired deadline, so advancing succeeds.
    assert_eq!(
        net.advance_by(secs(1)).unwrap(),
        nine() + secs(4),
        "no stale deadline blocks advance"
    );

    gate.open();
    returns.next();
    assert!(net.catch_up().unwrap().is_empty());
    assert!(net.abandoned().is_empty());

    // 2. Inline transition function that runs out of both limits on a moving
    //    clock ends as `DeadlinePassed` within `fire` itself, rather than
    //    staying between tries.
    let hand = ManualTime::new(nine());
    let move_in_function = hand.clone();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand));
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            move |order: Lent<u32>| {
                move_in_function.move_on(secs(4));
                (*order,)
            },
        )
        .inline()
        .tries(3)
        .wait_between_tries(Timing::after(millis(500)))
        .net_time_deadline(Timing::after(secs(3)))
        .real_time_limit(millis(2_500))
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(true);
    let firing = net.fire(charge).unwrap().unwrap();
    assert!(net.firings_between_tries().is_empty());
    assert_eq!(
        firing
            .outcome()
            .and_then(Outcome::failure)
            .map(|failed| failed.kind),
        Some(FailureKind::DeadlinePassed)
    );
    assert_between_tries(&firing);
    assert_eq!(net.count(orders.id()), 1);
}

/// That `firing` failed past its deadline while it was between tries, as
/// its words say: no function ran then, and no try runs again.
fn assert_between_tries(firing: &petritype::Firing) {
    let words = firing
        .outcome()
        .and_then(Outcome::failure)
        .map(|failed| failed.error.to_string())
        .unwrap_or_default();
    assert!(
        words.ends_with(": it was between tries, and its next try never runs"),
        "{words}"
    );
}

/// A net parameter whose `Clone` panics once after `breaks` is set.
#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Recipe {
    #[cfg_attr(feature = "serde", serde(skip))]
    breaks: Arc<std::sync::atomic::AtomicBool>,
}

impl Clone for Recipe {
    fn clone(&self) -> Recipe {
        assert!(
            !self.breaks.swap(false, Ordering::SeqCst),
            "the recipe would not copy"
        );
        Recipe {
            breaks: Arc::clone(&self.breaks),
        }
    }
}

/// `Till` whose `Charge` of 3 tries reads the parameter `recipe`, a
/// [`Recipe`], and declines its first call, as it sets the recipe to break
/// at its next copy: the copy the next try reads as it launches.
fn brittle_till() -> Till {
    let breaks = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let arm = Arc::clone(&breaks);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    b.param("recipe", Recipe { breaks });
    let calls = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&calls);
    let charge = b
        .transition(
            "Charge",
            (
                TakeArc::new(orders).named("order"),
                petritype::Param::<Recipe>::named("recipe"),
            ),
            (paid.named("paid"),),
            move |order: Lent<u32>, _: Recipe| {
                let call = counted.fetch_add(1, Ordering::SeqCst) + 1;
                if call == 1 {
                    arm.store(true, Ordering::SeqCst);
                    return Err(Declined(call));
                }
                Ok((*order,))
            },
        )
        .tries(3)
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Till {
        net,
        orders,
        paid,
        charge,
        calls,
    }
}

/// What the `Failed` of a firing whose parameter could not be copied for
/// its next try says: the panic, then the try it last failed.
const COPY_FAILED: &str =
    "panicked: the recipe would not copy; its try had failed: declined on call 1";

/// What a firing whose parameter could not be copied for its next try
/// fails with: of kind `parameter_copy`, the panic's words, and after it
/// the try it last failed, as its `TryFailed` told it, the error's `later`.
fn parameter_copy_failed(failed: &petritype::FiringFailed) {
    assert_eq!(failed.kind, FailureKind::ParameterCopy);
    assert_eq!(
        failed
            .error
            .downcast_ref::<petritype::Panicked>()
            .map(|panicked| panicked.message.as_str()),
        Some("the recipe would not copy")
    );
    assert_eq!(failed.error_text(), COPY_FAILED);
    let tried = failed.later.as_ref().expect("the try follows");
    assert_eq!(tried.kind, FailureKind::TransitionFunction);
    assert_eq!(tried.error.to_string(), "declined on call 1");
    assert!(tried.later.is_none());
}

/// A firing between tries whose next try finds a net parameter's `Clone`
/// panicking fails there, whatever tries remain: of kind `parameter_copy`,
/// its order back, no try launched, and nothing panics out of the call that
/// found the try due, whichever call it was. A call that launches goes on
/// to launch what is enabled.
#[test]
fn a_parameter_copy_that_panics_as_a_try_launches_fails_the_firing() {
    for how in ["fire", "step", "catch_up", "wait"] {
        let mut till = brittle_till();
        let firing = till.net.fire(till.charge).unwrap().unwrap();
        assert!(
            matches!(wait(&mut till.net, &firing), Waited::BetweenTries(_)),
            "{how}"
        );
        till.net.advance().unwrap();
        let ended: Vec<petritype::Firing> = match how {
            "fire" => vec![till.net.fire(till.charge).unwrap().expect("named")],
            "step" => till.net.step().unwrap(),
            "catch_up" => till.net.catch_up().unwrap(),
            _ => till
                .net
                .wait(std::slice::from_ref(&firing))
                .map(|_| Vec::new())
                .unwrap(),
        };
        parameter_copy_failed(
            firing
                .outcome()
                .and_then(Outcome::failure)
                .unwrap_or_else(|| panic!("{how}: ended")),
        );
        assert!(till.net.firings_between_tries().is_empty(), "{how}");
        let failed = format!("failed ParameterCopy ({COPY_FAILED})");
        let mut expected = vec![
            "launched",
            "try_failed 1 TransitionFunction (declined on call 1) next at 1000",
            &failed,
        ];
        let calls = match how {
            // The order back, the call launches the firing it was asked for.
            "fire" | "step" => {
                assert_eq!(ended.len(), 1, "{how}");
                assert_ne!(ended[0].id(), firing.id(), "{how}: a new firing");
                assert!(wait(&mut till.net, &ended[0]).landed(), "{how}");
                expected.extend(["launched", "landed"]);
                assert_eq!(till.net.count(till.paid.id()), 1, "{how}");
                2
            }
            "catch_up" => {
                assert_eq!(ended, std::slice::from_ref(&firing), "{how}");
                assert_eq!(
                    till.net.count(till.orders.id()),
                    1,
                    "{how}: the order is back"
                );
                1
            }
            _ => {
                assert_eq!(
                    till.net.count(till.orders.id()),
                    1,
                    "{how}: the order is back"
                );
                1
            }
        };
        assert_eq!(told(&mut till.net), expected, "{how}");
        assert_eq!(till.net.transition_counts(till.charge).failed, 1, "{how}");
        assert_eq!(
            till.calls.load(Ordering::SeqCst),
            calls,
            "{how}: no try ran"
        );
    }
}

/// A run, in either mode, fails such a firing as the try was to launch,
/// and ends with that failure, the order back.
#[test]
fn a_run_ends_with_a_parameter_copy_that_panics_as_a_try_launches() {
    let limits = Limits {
        until: Some(nine() + secs(60)),
        ..Limits::default()
    };
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut till = brittle_till();
        let error = drivers::run(&mut till.net, mode, limits).unwrap_err();
        let DriverError::FiringFailed { error, .. } = &error else {
            panic!("{mode:?}: {error}");
        };
        parameter_copy_failed(error);
        assert_eq!(
            till.net.count(till.orders.id()),
            1,
            "{mode:?}: the order is back"
        );
        assert_eq!(
            till.calls.load(Ordering::SeqCst),
            1,
            "{mode:?}: one try ran"
        );
        let words = told(&mut till.net);
        assert_eq!(
            words.last().map(String::as_str),
            Some(format!("failed ParameterCopy ({COPY_FAILED})").as_str()),
            "{mode:?}"
        );
        assert!(
            !words.iter().any(|word| word.starts_with("try_launched")),
            "{mode:?}: {words:?}"
        );
    }
}

/// The kind is written `parameter_copy` on the wire.
#[cfg(feature = "serde")]
#[test]
fn a_parameter_copy_failure_is_written_parameter_copy() {
    assert_eq!(
        serde_json::to_value(FailureKind::ParameterCopy).unwrap(),
        serde_json::json!("parameter_copy")
    );
}

/// A Python net's later try whose copy of a token fails is of the core's
/// own kind, written `token_copy`, as on the wire, which a Rust net never
/// tells: a reader of a Python net keeps it as it was told.
#[cfg(feature = "serde")]
#[test]
fn a_token_copy_failure_is_written_token_copy() {
    assert_eq!(
        serde_json::to_value(FailureKind::TokenCopy).unwrap(),
        serde_json::json!("token_copy")
    );
}
