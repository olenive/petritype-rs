//! A cancel that stops a firing's async function says in the firing's
//! failure that nothing runs on, once the function's code can no longer
//! run, and of one that had not begun that it never runs, as a limit says
//! it (`rules/firing.md` 18). It says neither of a function that runs on,
//! abandoned, nor of one the cancel did not stop: returned by then, let go
//! of by its executor, on a thread, or of a firing reserved or between
//! tries. Functions wait at signals and gates; no test waits by time.

use crate::support;

use std::fmt;
use std::sync::{Arc, Mutex};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    AskFiring, Clock, Event, FailureKind, Firing, FiringFailed, FiringInfo, Lent, Loan, ManualTime,
    Net, NetBuilder, PlaceRef, SystemTime, TakeArc, Timing, TransitionId,
};
use support::executors::{ByHand, Pool, Signal};
use support::gate::{Gate, Returns};

const CANCELLED: &str = "the firing was cancelled before it landed";
const STOPPED: &str = ": its async function was stopped, and nothing runs on";
const NEVER_BEGAN: &str = ": its transition function had not begun, and never runs";

fn secs(n: u64) -> std::time::Duration {
    std::time::Duration::from_secs(n)
}

/// A net of `Rack -(Dry)-> Shelf`, one pot on the rack, `Dry`'s function
/// async, waiting for a signal between its steps, its real-time limit a
/// minute on `time`, with two tries an hour apart.
struct Kiln {
    net: Net,
    rack: PlaceRef<u32>,
    dry: TransitionId,
    signal: Signal,
    time: ManualTime,
}

fn kiln() -> Kiln {
    let (signal, time) = (Signal::new(), ManualTime::new(SystemTime::UNIX_EPOCH));
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(time.clone()));
    let rack = b.place::<u32>("Rack");
    let shelf = b.place::<u32>("Shelf");
    b.port(rack);
    b.seed(rack, [7]);
    let waits = signal.clone();
    let dry = b
        .transition_async(
            "Dry",
            (TakeArc::new(rack).named("pot"),),
            (shelf.named("pot"),),
            move |pot: Loan<u32>| {
                let signal = waits.clone();
                async move {
                    signal.wait().await;
                    (*pot,)
                }
            },
        )
        .real_time_limit(secs(60))
        .tries(2)
        .wait_between_tries(Timing::after(secs(3_600)))
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Kiln {
        net,
        rack,
        dry,
        signal,
        time,
    }
}

fn failure(firing: &Firing) -> FiringFailed {
    let failed = firing.outcome().and_then(|outcome| outcome.failure());
    failed.expect("the firing failed").clone()
}

/// The words of every `Failed` told to `net`, in whichever net of it, each
/// with whether its function was abandoned.
fn told(net: &mut Net) -> Vec<(String, bool)> {
    fn failed(event: &Event) -> Option<(String, bool)> {
        match event {
            Event::Nested { event, .. } | Event::Subnet { event, .. } => failed(event),
            Event::Failed {
                error, abandoned, ..
            } => Some((error.clone(), *abandoned)),
            _ => None,
        }
    }
    net.drain_events()
        .filter_map(|event| failed(&event))
        .collect()
}

/// The outcome of `firing`, which a cancel ended, and the `Failed` told
/// say `words`, and that its function is `abandoned` or is not.
fn assert_says(net: &mut Net, firing: &Firing, words: &str, abandoned: bool, case: &str) {
    let failed = failure(firing);
    assert_eq!(failed.kind, FailureKind::Cancelled, "{case}");
    assert_eq!(failed.error_text(), words, "{case}");
    assert_eq!(told(net), [(words.to_owned(), abandoned)], "{case}");
}

/// Stopped as it waits between its steps, or before its first: nothing is
/// abandoned, and the failure says so.
#[test]
fn a_function_a_cancel_stops_is_said_to_run_on_no_more() {
    for begun in [true, false] {
        let case = format!("begun {begun}");
        let mut k = kiln();
        let by_hand = ByHand::new();
        k.net.set_spawner(by_hand.spawner()).unwrap();
        let firing = k.net.fire(k.dry).unwrap().expect("named");
        if begun {
            by_hand.run_until_stalled();
        }
        assert_eq!(k.signal.arrived(), usize::from(begun), "{case}");
        assert_eq!(k.net.cancel_in_flight(), std::slice::from_ref(&firing));
        let became = if begun { STOPPED } else { NEVER_BEGAN };
        let words = format!("{CANCELLED}{became}");
        assert_says(&mut k.net, &firing, &words, false, &case);
        assert_eq!(failure(&firing).error.to_string(), words, "{case}");
        assert!(k.net.abandoned().is_empty(), "{case}");
        assert_eq!(k.net.count(k.rack.id()), 1, "{case}: its pot is back");
    }
}

/// So in a net inside the one cancelled, a subnet's or a token's.
#[test]
fn so_is_one_in_a_net_inside() {
    for subnet in [true, false] {
        let case = format!("subnet {subnet}");
        let k = kiln();
        let mut b = NetBuilder::new();
        let mut net = if subnet {
            b.subnet_place("Yard", k.net);
            b.build().unwrap()
        } else {
            let yard = b.place_nested::<Net>("Yard");
            b.seed(yard, [k.net]);
            b.build().unwrap()
        };
        let by_hand = ByHand::new();
        net.set_spawner(by_hand.spawner()).unwrap();
        net.record_events(true);
        let yard = net.places().next().unwrap().0;
        let fired = if subnet {
            net.subnet_scope(yard, |inner| inner.fire(k.dry))
        } else {
            let (token, _) = net.tokens(yard).next().unwrap();
            net.nested_scope(yard, token, |nets| nets[0].1.fire(k.dry))
        };
        let firing = fired.unwrap().unwrap().expect("named");
        by_hand.run_until_stalled();
        assert_eq!(k.signal.arrived(), 1, "{case}");
        assert_eq!(net.cancel_in_flight().len(), 1, "{case}");
        let words = format!("{CANCELLED}{STOPPED}");
        assert_says(&mut net, &firing, &words, false, &case);
    }
}

/// So for a firing a run launched and left in flight, its executor running
/// tasks on the calling thread alone.
#[test]
fn so_is_one_a_run_left_in_flight() {
    let mut k = kiln();
    let by_hand = ByHand::new();
    k.net.set_spawner(by_hand.spawner()).unwrap();
    let ended = drivers::run(&mut k.net, Mode::Concurrent, Limits::default());
    assert!(
        matches!(ended, Err(drivers::DriverError::WaitWouldBlock { .. })),
        "{ended:?}"
    );
    by_hand.run_until_stalled();
    let [firing] = &k.net.cancel_in_flight()[..] else {
        panic!("one firing in flight");
    };
    let words = format!("{CANCELLED}{STOPPED}");
    assert_says(&mut k.net, firing, &words, false, "a run's");
}

/// What a stopped function's future panics with as it is dropped follows.
#[test]
fn what_its_future_panics_with_as_it_is_stopped_follows() {
    struct Jams;
    impl Drop for Jams {
        fn drop(&mut self) {
            panic!("the lid jammed");
        }
    }
    let mut b = NetBuilder::new();
    let rack = b.place::<u32>("Rack");
    b.seed(rack, [7]);
    let inputs = (TakeArc::new(rack).named("pot"),);
    let dry = b
        .transition_async("Dry", inputs, (), |_: Loan<u32>| async {
            let _jams = Jams;
            std::future::pending::<()>().await;
        })
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();
    let firing = net.fire(dry).unwrap().expect("named");
    by_hand.run_until_stalled();
    net.cancel_in_flight();
    let words = format!(
        "{CANCELLED}{STOPPED}; then its transition function failed: panicked: the lid jammed"
    );
    assert_says(&mut net, &firing, &words, false, "jams");
    let failed = failure(&firing);
    assert_eq!(
        std::error::Error::source(&*failed.error).map(ToString::to_string),
        Some("panicked: the lid jammed".to_owned())
    );
}

/// Inside a step as the cancel comes, its code runs until the step returns:
/// it is abandoned, and the failure does not say that nothing runs on.
#[test]
fn a_function_inside_a_step_runs_on_and_is_not_said_to_have_stopped() {
    let gate = Gate::new();
    let holds = gate.clone();
    let mut b = NetBuilder::new();
    let rack = b.place::<u32>("Rack");
    b.seed(rack, [7]);
    let inputs = (TakeArc::new(rack).named("pot"),);
    let dry = b
        .transition_async("Dry", inputs, (), move |_: Loan<u32>| {
            let gate = holds.clone();
            async move { gate.pass() }
        })
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let pool = Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let returns = Returns::of(&mut net);
    let firing = net.fire(dry).unwrap().expect("named");
    gate.arrivals(1);
    net.cancel_in_flight();
    assert_says(&mut net, &firing, CANCELLED, true, "inside a step");
    assert_eq!(net.abandoned().len(), 1, "its code may still run");
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty());
}

/// What `Dry` fails with as it sees its firing abandoned.
#[derive(Debug)]
struct Cracked;

impl fmt::Display for Cracked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("it cracked")
    }
}

impl std::error::Error for Cracked {}

/// A function the cancel finds ended is not one it stopped. The cancel asks
/// for every firing's end before it ends any, and as it ends the first, on
/// a thread and abandoned, an observer has the async function of the second
/// return, fail or be let go of by its executor.
#[test]
fn a_function_that_ended_before_the_cancel_came_to_it_is_not_said_to_have_stopped() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Ends {
        Returns,
        Fails,
        LetGo,
    }
    for ends in [Ends::Returns, Ends::Fails, Ends::LetGo] {
        let case = format!("{ends:?}");
        let (gate, signal) = (Gate::new(), Signal::new());
        let (holds, waits) = (gate.clone(), signal.clone());
        let mut b = NetBuilder::new();
        let bench = b.place::<u32>("Bench");
        let rack = b.place::<u32>("Rack");
        b.seed(bench, [1]);
        b.seed(rack, [7]);
        let inputs = (TakeArc::new(bench).named("pot"),);
        let first = b
            .transition("Glaze", inputs, (), move |_: Lent<u32>| holds.pass())
            .id();
        let inputs = (TakeArc::new(rack).named("pot"),);
        let dry = b
            .transition_async("Dry", inputs, (), move |_: Loan<u32>| {
                let signal = waits.clone();
                async move {
                    signal.wait().await;
                    if ends == Ends::Fails {
                        Err(Cracked)
                    } else {
                        Ok(())
                    }
                }
            })
            .id();
        let mut net = b.build().unwrap();
        let by_hand = ByHand::new();
        net.set_spawner(by_hand.spawner()).unwrap();
        let returns = Returns::of(&mut net);
        net.fire(first).unwrap().expect("named");
        gate.arrivals(1);
        let firing = net.fire(dry).unwrap().expect("named");
        by_hand.run_until_stalled();
        assert_eq!(signal.arrived(), 1, "{case}");
        let (executor, gives) = (by_hand.clone(), signal.clone());
        net.observe(move |event, _, _| {
            if !matches!(event, Event::Failed { transition, .. } if *transition == first) {
                return;
            }
            if ends == Ends::LetGo {
                executor.let_go_of_all();
            } else {
                gives.give();
                executor.run_until_stalled();
            }
        });
        net.cancel_in_flight();
        let then = match ends {
            Ends::Returns => "",
            Ends::Fails => "; then its transition function failed: it cracked",
            Ends::LetGo => {
                "; then its transition function failed: the executor of its async function let \
                 go of its task before the function returned"
            }
        };
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::Cancelled, "{case}");
        assert_eq!(failed.error_text(), format!("{CANCELLED}{then}"), "{case}");
        gate.open();
        returns.next();
        net.catch_up().unwrap();
    }
}

/// Nor is one whose executor let go of it as the cancel landed a firing in
/// a net inside, before the cancel asked for its end: the letting go is told
/// after the cancel, and is its source, as one after the asking is; and a
/// panic of the future as it was dropped is the source of that.
#[test]
fn a_function_let_go_of_as_the_cancel_lands_is_told_so_after_the_cancel() {
    /// Panics as it is dropped, where it does.
    struct Dropped(bool);
    impl Drop for Dropped {
        fn drop(&mut self) {
            assert!(!self.0, "the pot fell");
        }
    }
    for falls in [false, true] {
        let mut b = NetBuilder::new();
        let bench = b.place::<u32>("Bench");
        b.seed(bench, [1]);
        let inputs = (TakeArc::new(bench).named("pot"),);
        let glaze = b.transition("Glaze", inputs, (), |_: Lent<u32>| ()).id();
        let shed = b.build().unwrap();
        let mut b = NetBuilder::new();
        let shed = b.subnet_place("Shed", shed);
        let rack = b.place::<u32>("Rack");
        b.seed(rack, [7]);
        let inputs = (TakeArc::new(rack).named("pot"),);
        let dry = b
            .transition_async("Dry", inputs, (), move |_: Loan<u32>| async move {
                let _held = Dropped(falls);
                std::future::pending::<()>().await;
            })
            .id();
        let mut net = b.build().unwrap();
        let by_hand = ByHand::new();
        net.set_spawner(by_hand.spawner()).unwrap();
        let returns = Returns::of(&mut net);
        let firing = net.fire(dry).unwrap().expect("named");
        by_hand.run_until_stalled();
        let glazed = net.subnet_scope(shed.id(), |shed| shed.fire(glaze));
        glazed.unwrap().unwrap().expect("named");
        returns.next();
        let executor = by_hand.clone();
        net.observe(move |event, _, _| {
            if matches!(event, Event::Landed { .. }) {
                executor.let_go_of_all();
            }
        });
        assert_eq!(net.cancel_in_flight().len(), 2, "falls {falls}");
        assert_eq!(by_hand.tasks(), 0, "let go of");
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::Cancelled);
        let let_go = "the executor of its async function let go of its task before the function \
                      returned";
        assert_eq!(
            failed.error_text(),
            format!("{CANCELLED}; then its transition function failed: {let_go}"),
            "falls {falls}"
        );
        let cause = std::error::Error::source(&*failed.error).expect("why it has no result");
        assert_eq!(cause.to_string(), let_go, "falls {falls}");
        let panicked = cause.source().map(ToString::to_string);
        assert_eq!(
            panicked.as_deref(),
            falls.then_some("panicked: the pot fell")
        );
    }
}

/// A cancel of a firing between tries stops nothing: the try, stopped at
/// its limit, says it alone.
#[test]
fn a_cancel_between_tries_leaves_the_try_to_say_it() {
    let mut k = kiln();
    let by_hand = ByHand::new();
    k.net.set_spawner(by_hand.spawner()).unwrap();
    let firing = k.net.fire(k.dry).unwrap().expect("named");
    by_hand.run_until_stalled();
    k.time.move_on(secs(60));
    k.net.catch_up().unwrap();
    assert!(firing.is_between_tries());
    k.net.cancel(firing.id()).unwrap();
    let words = format!(
        "{CANCELLED}; its try had failed: firing 1 of transition \"Dry\" ran out of its \
         real_time_limit of 60 s{STOPPED}"
    );
    assert_says(&mut k.net, &firing, &words, false, "between tries");
}

/// Nor does one of a firing reserved, or of a function on a thread, which
/// runs on.
#[test]
fn a_cancel_that_stops_no_async_function_says_only_that_it_cancelled() {
    let mut b = NetBuilder::new();
    let rack = b.place::<u32>("Rack");
    b.seed(rack, [7]);
    let inputs = (TakeArc::new(rack).named("pot"),);
    let dry = b
        .transition_async("Dry", inputs, (), |_: Loan<u32>| async {})
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.set_spawner(ByHand::new().spawner()).unwrap();
    let firing = net.fire(dry).unwrap().expect("named");
    net.cancel(dry).unwrap();
    assert_says(&mut net, &firing, CANCELLED, false, "reserved");

    // Seen by the function itself: abandoned, it runs on until it returns.
    let (gate, seen) = (Gate::new(), Arc::new(Mutex::new(None)));
    let (holds, sees) = (gate.clone(), Arc::clone(&seen));
    let mut b = NetBuilder::new();
    let rack = b.place::<u32>("Rack");
    b.seed(rack, [7]);
    let inputs = (TakeArc::new(rack).named("pot"), AskFiring);
    let dry = b
        .transition("Dry", inputs, (), move |_: Lent<u32>, info: FiringInfo| {
            holds.pass();
            *sees.lock().unwrap() = Some(info.abandoned());
        })
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let returns = Returns::of(&mut net);
    let firing = net.fire(dry).unwrap().expect("named");
    gate.arrivals(1);
    net.cancel_in_flight();
    assert_says(&mut net, &firing, CANCELLED, true, "on a thread");
    gate.open();
    returns.next();
    assert_eq!(*seen.lock().unwrap(), Some(true));
}
