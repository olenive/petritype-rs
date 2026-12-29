//! A run that fires one firing at a time launches every try that has come due
//! before it chooses a new firing, one that came due while an inline function
//! ran included (`rules/firing.md` 27).
//!
//! Four firings, each of an inline transition of its own, wait for their
//! second try, due after 10, 20, 30 and 40 seconds. Each second try moves the
//! clock's source of real time on by ten seconds, so that the next comes due as
//! it runs. Beside them `Sweep`, declared first, can fire twice. No test waits
//! by time.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode};
use petritype::{Clock, Event, Lent, ManualTime, Net, NetBuilder, NetError, TakeArc, Timing};

use crate::support;
use support::gate::Returns;

const TEN: Duration = Duration::from_secs(10);

const ORDERS: [&str; 4] = ["Charge 1", "Charge 2", "Charge 3", "Charge 4"];

/// The transitions whose functions ran, in order, a first try aside.
type Ran = Arc<Mutex<Vec<&'static str>>>;

fn ran(ran: &Ran) -> Vec<&'static str> {
    ran.lock().unwrap().clone()
}

fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

/// The shop, each order declined once, and the first of the second tries due.
fn declined_once() -> (Net, Ran) {
    let hand = ManualTime::new(nine());
    let noted = Ran::default();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let crumbs = b.place::<u32>("Crumbs");
    b.seed(crumbs, [1, 2]);
    let swept = noted.clone();
    b.transition(
        "Sweep",
        (TakeArc::new(crumbs).named("crumb"),),
        (),
        move |_: Lent<u32>| swept.lock().unwrap().push("Sweep"),
    )
    .inline();
    for (at, name) in (1..).zip(ORDERS) {
        let order = b.place::<u32>(format!("Order {at}"));
        b.seed(order, [at]);
        let (source, noted) = (hand.clone(), noted.clone());
        let declined = Mutex::new(false);
        b.transition(
            name,
            (TakeArc::new(order).named("order"),),
            (),
            move |_: Lent<u32>| -> Result<(), std::fmt::Error> {
                if !std::mem::replace(&mut *declined.lock().unwrap(), true) {
                    return Err(std::fmt::Error);
                }
                noted.lock().unwrap().push(name);
                source.move_on(TEN);
                Ok(())
            },
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(at * TEN));
    }
    let mut net = b.build().unwrap();
    for name in ORDERS {
        let charge = net.transition_named(name).unwrap();
        net.fire(charge).unwrap();
    }
    assert_eq!(net.firings_between_tries().len(), 4);
    hand.move_on(TEN);
    (net, noted)
}

/// Every second try runs before `Sweep`, however few firings the run may
/// launch.
#[test]
fn a_sequential_run_launches_each_try_that_comes_due_as_another_runs() {
    for limit in [None, Some(1), Some(2)] {
        let (mut net, noted) = declined_once();
        let limits = Limits {
            stop_after_n_firings: limit,
            ..Limits::default()
        };
        drivers::run(&mut net, Mode::Sequential, limits).unwrap();
        let mut expected = ORDERS.to_vec();
        expected.resize(4 + limit.unwrap_or(2) as usize, "Sweep");
        assert_eq!(ran(&noted), expected, "limit {limit:?}");
    }
}

/// A try on a thread that comes due as an inline one runs is a firing of the
/// run's own: it lands before the run chooses `Sweep` (`rules/firing.md` 4).
#[test]
fn a_try_on_a_thread_that_comes_due_so_lands_before_the_run_chooses() {
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    for (at, name) in (1..).zip(["Sweep", "Charge 1", "Charge 2"]) {
        let taken = b.place::<u32>(format!("Taken by {name}"));
        b.seed(taken, [at]);
        let (source, declined) = (hand.clone(), Mutex::new(false));
        let mut transition = b.transition(
            name,
            (TakeArc::new(taken).named("order"),),
            (),
            move |_: Lent<u32>| -> Result<(), std::fmt::Error> {
                let first = !std::mem::replace(&mut *declined.lock().unwrap(), true);
                match name {
                    "Sweep" => {}
                    _ if first => return Err(std::fmt::Error),
                    "Charge 1" => source.move_on(TEN),
                    _ => {}
                }
                Ok(())
            },
        );
        if name != "Sweep" {
            transition
                .tries(2)
                .wait_between_tries(Timing::after((at - 1) * TEN));
        }
        if name != "Charge 2" {
            transition.inline();
        }
    }
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    for name in ["Charge 1", "Charge 2"] {
        let charge = net.transition_named(name).unwrap();
        net.fire(charge).unwrap().expect("named");
    }
    returns.next();
    net.catch_up().expect("its first try fails");
    assert_eq!(net.firings_between_tries().len(), 2);
    hand.move_on(TEN);
    net.record_events(true);
    drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    let told: Vec<(&str, String)> = net
        .drain_events()
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|event| {
            let (what, id) = match event {
                Event::Launched { transition, .. } => ("launched", transition),
                Event::TryLaunched { transition, .. } => ("try launched", transition),
                Event::Landed { transition, .. } => ("landed", transition),
                _ => return None,
            };
            let mut all = net.transitions();
            let (_, info) = all.find(|(each, _)| *each == id)?;
            Some((what, info.name.to_owned()))
        })
        .collect();
    let expected = [
        ("try launched", "Charge 1"),
        ("landed", "Charge 1"),
        ("try launched", "Charge 2"),
        ("landed", "Charge 2"),
        ("launched", "Sweep"),
        ("landed", "Sweep"),
    ];
    assert_eq!(told, expected.map(|(what, name)| (what, name.to_owned())));
}

/// `Charge 2` runs past the run's instant, so nothing more launches.
#[test]
fn a_run_past_its_instant_launches_none_that_comes_due_after_it() {
    let (mut net, noted) = declined_once();
    let limits = Limits {
        until: Some(nine() + TEN * 5 / 2),
        ..Limits::default()
    };
    drivers::run(&mut net, Mode::Sequential, limits).unwrap();
    assert_eq!(ran(&noted), ["Charge 1", "Charge 2"]);
}

/// A fire looks once: what comes due as the try it launched runs waits for
/// the next call that lands.
#[test]
fn a_fire_looks_once_for_tries_due() -> Result<(), NetError> {
    let (mut net, noted) = declined_once();
    net.fire(None)?;
    assert_eq!(ran(&noted), ["Charge 1", "Sweep"]);
    Ok(())
}

/// A round of a concurrent run looks once before its launches, and once
/// after each landing (`rules/firing.md` 4): what comes due meanwhile waits
/// its turn.
#[test]
fn a_concurrent_run_stays_as_its_round_orders() {
    let (mut net, noted) = declined_once();
    drivers::run(&mut net, Mode::Concurrent, Limits::default()).unwrap();
    assert_eq!(
        ran(&noted),
        [
            "Charge 1", "Sweep", "Charge 2", "Charge 3", "Sweep", "Charge 4"
        ]
    );
}
