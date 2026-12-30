//! What the library writes to the `log` facade at error level. An observer's
//! failure is written every time, in the words the net keeps as its last
//! observer failure, whether the net carries on or the panic goes on to the
//! caller. Each firing that failed beside the failure of a call or a run is
//! written once, with where its net is and how it stood as the call or the run
//! failed. So is each panic of a function given to `Net::wake_on_return`. The test installs a logger of its own that keeps what it is given:
//! one logger in this test binary, whose records each test tells apart by the
//! net or the transition they name.

use std::io::Error;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::{Arc, Mutex, Once, PoisonError, mpsc};
use std::task::{Context, Waker};

use log::{Level, LevelFilter, Log, Metadata, Record};
use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::priority::Selector;
use petritype::{
    Event, FiringTask, Inside, Lent, Loan, Net, NetBuilder, Observing, PathStep, PlaceRef, Spawner,
    TakeArc, TransitionId,
};

mod support;
use support::gate::{Gate, PATIENCE, patiently};

/// A logger that keeps the level and the words of every record.
struct Kept(Mutex<Vec<(Level, String)>>);

impl Log for Kept {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((record.level(), record.args().to_string()));
    }

    fn flush(&self) {}
}

static KEPT: Kept = Kept(Mutex::new(Vec::new()));

/// Installs the logger, unless a test has already: what each test does
/// first, since until then the facade drops every record.
fn install() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&KEPT).expect("the one logger of this test binary");
        log::set_max_level(LevelFilter::Trace);
    });
}

/// What the logger kept that names `net`.
fn logged_of(net: &Net) -> Vec<(Level, String)> {
    logged_with(&format!("of the net {:?}", net.id()))
}

/// What the logger kept whose words have `part` in them.
fn logged_with(part: &str) -> Vec<(Level, String)> {
    KEPT.0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|(_, words)| words.contains(part))
        .cloned()
        .collect()
}

/// Every word the logger kept that names the transition `name`, in order, each at
/// error level.
fn notes_of(name: &str) -> Vec<String> {
    let named = format!("transition {name:?}");
    KEPT.0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|(_, words)| words.contains(&named))
        .map(|(level, words)| {
            assert_eq!(*level, Level::Error);
            words.clone()
        })
        .collect()
}

/// `Inbox` holding two tokens, a port, and `Work`, which passes each on to
/// `Out`.
fn net() -> (Net, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(inbox, [1, 2]);
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    (b.build().expect("one transition"), inbox)
}

#[test]
fn each_failure_of_an_observer_is_logged_at_error_level() {
    install();
    let (mut net, inbox) = net();
    assert!(logged_of(&net).is_empty());
    net.observe(|_, _, _| panic!("the dial is cracked"));

    net.put(inbox, 3);
    let logged = logged_of(&net);
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].0, Level::Error);
    assert_eq!(
        Some(&logged[0].1),
        net.last_observer_failure().as_ref(),
        "in the words the net keeps"
    );
    assert!(logged[0].1.contains("the dial is cracked"), "{logged:?}");

    net.put(inbox, 4);
    let logged = logged_of(&net);
    assert_eq!(logged.len(), 2, "every time, not once: {logged:?}");
    assert_eq!(net.observer_failures(), 2);
    assert!(logged.iter().all(|(level, _)| *level == Level::Error));
}

#[test]
fn a_failure_that_goes_on_to_the_caller_is_logged_too() {
    install();
    let (mut net, inbox) = net();
    net.observe_with(
        |_, _, _| panic!("the needle is bent"),
        Observing {
            inside: Inside::Yes,
            stop_on_failure: true,
        },
    );
    let put = catch_unwind(AssertUnwindSafe(|| net.put(inbox, 3)));
    assert!(put.is_err(), "the panic goes on to the caller");
    let logged = logged_of(&net);
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].0, Level::Error);
    assert!(logged[0].1.contains("the needle is bent"), "{logged:?}");
}

/// Declares the transition `name`, which takes one of the parcels `held`, may have
/// a firing in flight for each, and whose function breaks each of them, on a thread
/// or `inline`.
fn ships(b: &mut NetBuilder, name: &str, held: &[u32], inline: bool) -> TransitionId {
    let parcels = b.place::<u32>(format!("Parcels of {name}"));
    b.seed(parcels, held.iter().copied());
    let arcs = (TakeArc::new(parcels).named("parcel"),);
    let mut ship = b.transition(name, arcs, (), |parcel: Lent<u32>| -> Result<(), Error> {
        Err(Error::other(format!("parcel {} broke", *parcel)))
    });
    ship.auto_concurrency(held.len() as u32);
    if inline {
        ship.inline();
    }
    ship.id()
}

/// Declares the subnet `Harbour`, with the transition `name` for the parcels `held`.
fn harbour(b: &mut NetBuilder, name: &str, held: &[u32], inline: bool) {
    let mut inner = NetBuilder::new();
    ships(&mut inner, name, held, inline);
    b.subnet_place("Harbour", inner.build().unwrap());
}

/// Fires each transition of the net and of `Harbour` as often as it may, and returns
/// once every function has.
fn everything_returned(net: &mut Net, firings: usize) {
    let (tell, told) = mpsc::channel();
    net.wake_on_return(move || {
        let _ = tell.send(());
    });
    net.step().unwrap();
    let harbour = net.place_named("Harbour").unwrap();
    net.subnet_scope(harbour, |inner| inner.step().unwrap())
        .unwrap();
    for _ in 0..firings {
        told.recv_timeout(PATIENCE).expect("each function returns");
    }
}

/// Where `Harbour` is, in the log's words.
const HARBOUR: &str = r#" (in the net of the subnet place "Harbour")"#;

/// A step whose selector declines once `Ship A` has launched: the caller gets no
/// handle, and the log names the firing the call launched.
#[test]
fn a_firing_that_a_failed_call_launched_is_logged_as_that() {
    install();
    let mut b = NetBuilder::new();
    ships(&mut b, "Ship A", &[1], true);
    let letters = b.place::<u32>("Letters");
    b.seed(letters, [1]);
    let arcs = (TakeArc::new(letters).named("letter"),);
    b.transition("Post", arcs, (), |_: Lent<u32>| {}).inline();
    let two = |offered: &[petritype::priority::Offered]| {
        offered
            .first()
            .filter(|_| offered.len() > 1)
            .map(|each| each.transition)
    };
    b.selector(Selector::function("of two", (), two));
    let mut net = b.build().unwrap();
    net.step().unwrap_err();
    assert_eq!(
        notes_of("Ship A"),
        [r#"transition "Ship A", which the call launched, failed too: parcel 1 broke"#]
    );
}

/// The same of a net inside, and of a net inside that a token carries. An observer
/// that stops the call fails it as the firing's failure is told.
#[test]
fn a_firing_inside_that_a_failed_call_launched_is_logged_with_where_its_net_is() {
    install();
    let stops = Observing {
        inside: Inside::Yes,
        stop_on_failure: true,
    };
    let seen = |event: &Event, _: &[PathStep], _: &Net| {
        assert!(!matches!(event, Event::Failed { .. }), "seen Failed");
    };
    let mut b = NetBuilder::new();
    harbour(&mut b, "Ship B", &[1], true);
    let mut net = b.build().unwrap();
    net.observe_with(seen, stops);
    catch_unwind(AssertUnwindSafe(|| net.fire(None))).unwrap_err();
    assert_eq!(
        notes_of("Ship B"),
        [format!(
            r#"transition "Ship B"{HARBOUR}, which the call launched, failed too: parcel 1 broke"#
        )]
    );

    let mut boat = NetBuilder::new();
    ships(&mut boat, "Ship C", &[1], true);
    let mut b = NetBuilder::new();
    let boats = b.place_nested::<Net>("Boats");
    b.stepping(boats, petritype::Stepping::TakeTurns);
    b.seed(boats, [boat.build().unwrap()]);
    let mut net = b.build().unwrap();
    net.observe_with(seen, stops);
    let token = net.tokens(boats.id()).next().unwrap().0;
    catch_unwind(AssertUnwindSafe(|| net.fire(None))).unwrap_err();
    assert_eq!(
        notes_of("Ship C"),
        [format!(
            "transition \"Ship C\" (in the net of token {token} of place \"Boats\"), which the \
             call launched, failed too: parcel 1 broke"
        )]
    );
}

/// Four functions have returned as the run begins, two of the net and two of its subnet
/// `Harbour`, and each has failed. The run ends with the first, and each other was in
/// flight then, and failed as it landed.
#[test]
fn a_firing_that_lands_after_the_failure_that_ends_a_run_is_logged_as_in_flight_then() {
    install();
    for (mode, name) in [(Mode::Sequential, "Ship D"), (Mode::Concurrent, "Ship E")] {
        let mut b = NetBuilder::new();
        ships(&mut b, name, &[1, 2], false);
        harbour(&mut b, name, &[3, 4], false);
        let mut net = b.build().unwrap();
        everything_returned(&mut net, 4);
        let error = drivers::run(&mut net, mode, Limits::default()).unwrap_err();
        assert!(error.to_string().contains("parcel 1 broke"), "{error}");
        let how = "in flight as the run ended, failed as it landed";
        assert_eq!(
            notes_of(name),
            [("", 2), (HARBOUR, 3), (HARBOUR, 4)].map(|(way, parcel)| {
                format!("transition {name:?}{way}, {how}: parcel {parcel} broke")
            }),
            "{mode:?}"
        );
    }
}

/// The program's own calls in a round launch two firings of the net, each with the one
/// parcel, and both fail. The run ends with the first at its first chance, and the other
/// failed before that. Where the program then panics, the run ends with the panic, and
/// both failed before. The function of `Harbour` returns after them, so that its firing is
/// in flight as the run ends.
#[test]
fn a_firing_that_fails_in_the_program_s_part_of_a_round_is_logged_as_before_the_end() {
    install();
    for (panics, name, inside, notes) in [
        (false, "Ship F", "Ship G", 1),
        (true, "Ship I", "Ship J", 2),
    ] {
        let (go, wait) = mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let mut inner = NetBuilder::new();
        let parcels = inner.place::<u32>("Parcels");
        inner.seed(parcels, [3]);
        let arcs = (TakeArc::new(parcels).named("parcel"),);
        inner.transition(inside, arcs, (), move |_: Lent<u32>| {
            let wait = wait.lock().unwrap_or_else(PoisonError::into_inner);
            wait.recv_timeout(PATIENCE).expect("it is let go");
            Err::<(), _>(Error::other("parcel 3 broke"))
        });
        let mut b = NetBuilder::new();
        let ship = ships(&mut b, name, &[1], true);
        let harbour = b.subnet_place("Harbour", inner.build().unwrap());
        let mut net = b.build().unwrap();
        net.subnet_scope(harbour.id(), |inner| inner.step().unwrap())
            .unwrap();
        let mut first = true;
        let round = |net: &mut Net| {
            if std::mem::take(&mut first) {
                net.fire(ship).unwrap();
                net.fire(ship).unwrap();
                go.send(()).unwrap();
                assert!(!panics, "the program breaks off");
            }
        };
        let signal = RunSignal::new();
        let ended = catch_unwind(AssertUnwindSafe(|| {
            drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &signal, round)
        }));
        assert_eq!(ended.is_err(), panics);
        let before =
            format!("transition {name:?} failed too, before the run ended: parcel 1 broke");
        assert_eq!(notes_of(name), vec![before; notes]);
        let how = "in flight as the run ended, failed as it landed";
        assert_eq!(
            notes_of(inside),
            [format!(
                "transition {inside:?}{HARBOUR}, {how}: parcel 3 broke"
            )]
        );
    }
}

/// A run that ends with a failure that is no firing's: its limit, spent as it chooses the
/// second firing, or a panic of the program's part of a round. The first firing to fail
/// was in flight then too.
#[test]
fn a_firing_in_flight_as_a_run_ends_with_another_failure_is_logged_as_that() {
    install();
    let how = "in flight as the run ended, failed as it landed: parcel 1 broke";
    let mut b = NetBuilder::new();
    ships(&mut b, "Ship K", &[1, 2], false);
    let mut net = b.build().unwrap();
    let limits = Limits {
        error_after_n_firings: Some(1),
        ..Limits::default()
    };
    let error = drivers::run(&mut net, Mode::Concurrent, limits).unwrap_err();
    assert!(!error.to_string().contains("broke"), "{error}");
    assert_eq!(
        notes_of("Ship K"),
        [format!(r#"transition "Ship K", {how}"#)]
    );

    // The run launches `Ship L`, and the program lets its function return and panics
    // in the round after.
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let mut b = NetBuilder::new();
    let parcels = b.place::<u32>("Parcels");
    b.seed(parcels, [1]);
    let arcs = (TakeArc::new(parcels).named("parcel"),);
    b.transition("Ship L", arcs, (), move |_: Lent<u32>| {
        let wait = wait.lock().unwrap_or_else(PoisonError::into_inner);
        wait.recv_timeout(PATIENCE).expect("it is let go");
        Err::<(), _>(Error::other("parcel 1 broke"))
    });
    let mut net = b.build().unwrap();
    let signal = RunSignal::new();
    let wakes = signal.clone();
    net.observe(move |_, _, _| wakes.wake());
    let round = |net: &mut Net| {
        if net.counts().launched == 1 {
            go.send(()).unwrap();
            panic!("the program breaks off");
        }
    };
    catch_unwind(AssertUnwindSafe(|| {
        drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &signal, round)
    }))
    .unwrap_err();
    assert_eq!(
        notes_of("Ship L"),
        [format!(r#"transition "Ship L", {how}"#)]
    );
}

/// Two functions return in the program's part of a round, and the run lands both after
/// it: the run ends with the first, and the other was in flight then.
#[test]
fn a_firing_that_the_run_lands_after_the_program_s_part_is_logged_as_in_flight() {
    install();
    let mut b = NetBuilder::new();
    ships(&mut b, "Ship M", &[1, 2], false);
    let mut net = b.build().unwrap();
    let (tell, told) = mpsc::channel();
    net.wake_on_return(move || {
        let _ = tell.send(());
    });
    let mut first = true;
    let round = |net: &mut Net| {
        if std::mem::take(&mut first) {
            net.step().unwrap();
            for _ in 0..2 {
                told.recv_timeout(PATIENCE).expect("each function returns");
            }
        }
    };
    let signal = RunSignal::new();
    let ended = drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &signal, round);
    let error = ended.unwrap_err().to_string();
    assert!(error.contains("parcel 1 broke"), "{error}");
    let how = "in flight as the run ended, failed as it landed";
    assert_eq!(
        notes_of("Ship M"),
        [format!(r#"transition "Ship M", {how}: parcel 2 broke"#)]
    );
}

/// The program has stopped the run, which is no failure, so that it lands what is in
/// flight and ends. The first to fail as it lands is the run's error, and each other was
/// in flight as the run stopped.
#[test]
fn a_firing_in_flight_as_a_run_stops_is_logged_as_that() {
    install();
    let mut b = NetBuilder::new();
    ships(&mut b, "Ship H", &[1, 2], false);
    harbour(&mut b, "Ship H", &[3], false);
    let mut net = b.build().unwrap();
    everything_returned(&mut net, 3);
    let signal = RunSignal::new();
    signal.stop();
    let ended = drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &signal, |_| {});
    let error = ended.unwrap_err().to_string();
    assert!(error.contains("parcel 1 broke"), "{error}");
    let how = "in flight as the run stopped, failed too";
    assert_eq!(
        notes_of("Ship H"),
        [
            format!(r#"transition "Ship H", {how}: parcel 2 broke"#),
            format!(r#"transition "Ship H"{HARBOUR}, {how}: parcel 3 broke"#),
        ]
    );
}

/// How a test launches `Load`, whose function returns on a thread or in a task.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Launched {
    /// By a fire, on a thread of the firing's own.
    OnItsThread,
    /// By a concurrent run of two workers, on one of them.
    OnAWorker,
    /// As an async function, whose task the test polls.
    AsATask,
    /// By a fire, and abandoned before its function returns.
    Abandoned,
}

/// The harbour, a subnet, and the net around it are each given a function to call as `Load`
/// returns, and both panic. The harbour's is called first, and the other says that it is
/// called, by when the first panic is logged. Every return is logged once for the harbour's,
/// the net's function is called for every return too, and each firing lands.
#[test]
fn a_wake_that_panics_is_logged_and_the_firing_lands() {
    install();
    for how in [
        Launched::OnItsThread,
        Launched::OnAWorker,
        Launched::AsATask,
        Launched::Abandoned,
    ] {
        let gate = Gate::new();
        let mut inner = NetBuilder::new();
        let quay = inner.place::<u32>("Quay");
        let hold = inner.place::<u32>("Hold");
        inner.seed(quay, [1, 2]);
        let crate_ = (TakeArc::new(quay).named("crate"),);
        let loaded = (hold.named("loaded"),);
        if how == Launched::AsATask {
            inner.transition_async("Load", crate_, loaded, |n: Loan<u32>| async move { (*n,) });
        } else {
            let gate = gate.clone();
            inner.transition("Load", crate_, loaded, move |n: Lent<u32>| {
                gate.pass();
                (*n,)
            });
        }
        let mut b = NetBuilder::new();
        let harbour = b.subnet_place("Harbour", inner.build().unwrap());
        let mut net = b.build().unwrap();
        let tasks: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
        let handed = Arc::clone(&tasks);
        let spawner = Spawner::on_calling_thread(move |task| {
            handed.lock().unwrap().push(task);
            Ok(())
        });
        net.set_spawner(spawner).unwrap();
        net.subnet_scope(harbour.id(), |inner| {
            inner.wake_on_return(move || panic!("the bell of {how:?} is broken"));
        })
        .unwrap();
        let (tell, told) = mpsc::channel();
        net.wake_on_return(move || {
            let _ = tell.send(());
            panic!("the horn of {how:?} is broken");
        });
        let returns = |calls| {
            for _ in 0..calls {
                told.recv_timeout(PATIENCE)
                    .expect("the net's is called too");
            }
        };
        let firing = (how != Launched::OnAWorker).then(|| {
            let fired = net.fire(None).unwrap();
            fired.expect("the harbour's Load")
        });
        let calls = match how {
            Launched::OnItsThread => {
                gate.open();
                returns(1);
                1
            }
            Launched::OnAWorker => {
                gate.open();
                let run = |net: &mut Net| drivers::run(net, Mode::Concurrent, Limits::default());
                let summary = patiently("the run", &mut net, run).expect("quiesces");
                assert_eq!(summary.counts.landed, 2);
                returns(2);
                2
            }
            Launched::AsATask => {
                let mut task = tasks.lock().unwrap().pop().expect("one task");
                let mut cx = Context::from_waker(Waker::noop());
                assert!(Pin::new(&mut task).poll(&mut cx).is_ready());
                returns(1);
                1
            }
            Launched::Abandoned => {
                gate.arrivals(1);
                net.cancel_in_flight();
                gate.open();
                returns(1);
                1
            }
        };
        net.catch_up_deep().unwrap();
        if let Some(firing) = firing {
            let landed = firing.outcome().expect("ended").landed();
            assert_eq!(landed, how != Launched::Abandoned, "{how:?}");
        }
        let inside = net.subnet(harbour.id()).unwrap();
        assert!(inside.abandoned().is_empty(), "{how:?}: its return is told");
        let landed = if how == Launched::Abandoned { 0 } else { calls };
        assert_eq!(inside.count(hold.id()), landed, "{how:?}");
        let logged = logged_with(&format!("the bell of {how:?} is broken"));
        assert_eq!(logged.len(), calls, "{logged:?}");
        for (level, words) in logged {
            assert_eq!(level, Level::Error);
            assert!(
                words.starts_with("the function given to wake_on_return failed "),
                "{words}"
            );
        }
    }
}
