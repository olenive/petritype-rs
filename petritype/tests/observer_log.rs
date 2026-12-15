//! An observer's failure is written to the `log` facade at error level,
//! every time, in the words the net keeps as its last observer failure,
//! whether the net carries on or the panic goes on to the caller. The test
//! installs a logger of its own that keeps what it is given: one logger in
//! this test binary, whose records each test tells apart by the net they
//! name.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, Once, PoisonError};

use log::{Level, LevelFilter, Log, Metadata, Record};
use petritype::{Inside, Lent, Net, NetBuilder, Observing, PlaceRef, TakeArc};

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
    let named = format!("of the net {:?}", net.id());
    KEPT.0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|(_, words)| words.contains(&named))
        .cloned()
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
