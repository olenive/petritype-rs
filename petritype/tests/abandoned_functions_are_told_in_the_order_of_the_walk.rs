//! A refusal that names several abandoned functions names them in the order in
//! which the tree of nets is walked: a net, then the places in declared order,
//! their tokens oldest first, each net with everything inside it before the
//! next (`rules/firing.md` 19, 36). So does the summary of a run that ended. And
//! a firing in flight in a net that an abandoned function keeps leaves a clock
//! that stands still where it is (`rules/firing.md` 4, `rules/time.md` 26).
//!
//! Nothing waits by time: the functions wait at gates, and the source of real
//! time is moved by hand.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{Clock, EndReason, Event, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing};

use crate::support;
use support::gate::{Gate, Returns, patiently};

fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_066_000)
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// A builder of an exposed net whose `name` waits at `gate` and runs out of
/// time after 5 seconds.
fn gated(gate: &Gate, name: &str) -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    let held = gate.clone();
    let job = (TakeArc::new(jobs).named("job"),);
    b.transition(name, job, (), move |_: Lent<u32>| held.pass())
        .real_time_limit(secs(5));
    b
}

fn fire(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).expect("a transition");
    net.fire(transition).expect("it fires").expect("named");
}

fn in_car<R>(net: &mut Net, number: usize, act: impl FnOnce(&mut Net) -> R) -> R {
    let cars = net.place_named("Cars").expect("Cars");
    let (car, _) = net.tokens(cars).nth(number).expect("the car");
    net.nested_scope(cars, car, |nets| act(nets[0].1))
        .expect("a car nothing holds")
}

/// `Work` of the yard, of each car, of the radio inside the first car and of a
/// shed, all abandoned, begun in another order.
fn yard(gate: &Gate) -> (Net, Returns) {
    let source = ManualTime::new(nine());
    let mut first = gated(gate, "Wash 1");
    first.subnet_place("Radio", gated(gate, "Tune").build().unwrap());
    let cars = [first, gated(gate, "Wash 2")].map(|car| car.build().unwrap());
    let mut b = gated(gate, "Sweep");
    b.clock(Clock::simulated(nine()).source(source.clone()));
    let place = b.place_nested::<Net>("Cars");
    b.seed(place, cars);
    b.subnet_place("Shed", gated(gate, "Wash 3").build().unwrap());
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let shed = net.place_named("Shed").unwrap();
    net.subnet_scope(shed, |shed| fire(shed, "Wash 3")).unwrap();
    fire(&mut net, "Sweep");
    in_car(&mut net, 1, |car| fire(car, "Wash 2"));
    in_car(&mut net, 0, |car| {
        let radio = car.place_named("Radio").unwrap();
        car.subnet_scope(radio, |radio| fire(radio, "Tune"))
            .unwrap();
        fire(car, "Wash 1");
    });
    gate.arrivals(5);
    source.move_on(secs(6));
    net.catch_up().unwrap();
    (net, returns)
}

const IN_ORDER: [(&str, usize); 5] = [
    ("Sweep", 0),
    ("Wash 1", 1),
    ("Tune", 2),
    ("Wash 2", 1),
    ("Wash 3", 1),
];

#[test]
fn a_refusal_names_the_functions_of_sibling_nets_first_to_last() {
    let gate = Gate::new();
    let (mut net, returns) = yard(&gate);
    let refused = drivers::run(&mut net, Mode::Sequential, Limits::default());
    let Err(DriverError::FunctionStillRunning { error: refused, .. }) = refused else {
        panic!("five functions run");
    };
    let named: Vec<_> = std::iter::once(&refused)
        .chain(&refused.also)
        .map(|each| (each.name.as_str(), each.path.len()))
        .collect();
    assert_eq!(named, IN_ORDER);
    gate.open();
    returns.take(5);
}

/// A run that ends at its limit names them so, whichever net it was asked of,
/// each by its way from the outermost net.
#[test]
fn a_run_names_them_so_whichever_net_it_was_asked_of() {
    let gate = Gate::new();
    let (mut net, returns) = yard(&gate);
    let limits = Limits {
        stop_after_n_firings: Some(0),
        ..Limits::default()
    };
    let run = |net: &mut Net| drivers::run(net, Mode::Sequential, limits).unwrap();
    for summary in [run(&mut net), in_car(&mut net, 1, run)] {
        assert_eq!(
            summary.reasons,
            [EndReason::LaunchLimitReached, EndReason::Waiting]
        );
        let named: Vec<_> = summary
            .waits_for
            .iter()
            .map(|each| (each.name.as_deref().unwrap(), each.path.len()))
            .collect();
        assert_eq!(named, IN_ORDER);
        assert!(
            summary.waits_for[2].words.ends_with(
                "has not returned (in the net of the subnet place \"Radio\") (in the net of \
                 token 1 of place \"Cars\")"
            ),
            "{summary:?}"
        );
    }
    gate.open();
    returns.take(5);
}

/// `Move`, out of time, keeps the car in which `Wash` is in flight.
/// `Ring` is due at 09:04: the run waits for the function, and moves the clock
/// once it has returned and `Wash` has landed.
#[test]
fn a_firing_in_flight_in_a_kept_net_leaves_a_clock_that_stands_still_where_it_is() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for until in [None, Some(nine() + secs(600))] {
            let (gate, source) = (Gate::new(), ManualTime::new(nine()));
            let mut car = NetBuilder::new();
            car.exposed();
            let jobs = car.place::<u32>("Jobs");
            car.seed(jobs, [1]);
            let washing = gate.clone();
            let job = (TakeArc::new(jobs).named("job"),);
            car.transition("Wash", job, (), move |_: Lent<u32>| washing.pass())
                .real_time_limit(secs(600));
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::simulated(nine()).source(source.clone()));
            let cars = b.place_nested::<Net>("Cars");
            let away = b.place_nested::<Net>("Away");
            let bells = b.place::<u32>("Bells");
            b.seed(cars, [car.build().unwrap()]);
            b.seed(bells, [1]);
            let moving = gate.clone();
            let car = (TakeArc::new(cars).named("car"),);
            let out = (away.named("away").passing_on("car"),);
            b.transition("Move", car, out, move |car: Lent<Net>| {
                moving.pass();
                (car.pass_on(),)
            })
            .real_time_limit(secs(5))
            .switched_off_when_failed(true);
            b.transition(
                "Ring",
                (TakeArc::new(bells).named("bell"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .timing(Timing::after(secs(240)));
            let mut net = b.build().unwrap();
            let returns = Returns::of(&mut net);
            in_car(&mut net, 0, |car| fire(car, "Wash"));
            gate.arrivals(1);
            fire(&mut net, "Move");
            gate.arrivals(2);
            source.move_on(secs(6));
            net.catch_up().unwrap();
            assert_eq!(net.abandoned().len(), 1);
            // What was told while the function ran, and where the clock stood.
            let told = Arc::new(Mutex::new(Vec::new()));
            let tells = Arc::clone(&told);
            net.observe(move |event, _, net| {
                let mut told = tells.lock().unwrap();
                match event {
                    Event::FunctionReturned { .. } => told.push(("returned", net.now())),
                    Event::Landed { .. } => told.push(("landed", net.now())),
                    _ => {}
                }
            });
            let limits = Limits {
                until,
                ..Limits::default()
            };
            let opens = gate.clone();
            let summary = patiently("the run", &mut net, move |net| {
                let runs = std::thread::spawn(move || opens.open());
                let summary = drivers::run(net, mode, limits).unwrap();
                runs.join().unwrap();
                summary
            });
            returns.take(2);
            assert_eq!(net.now(), until.unwrap_or(nine()), "{mode:?}: {summary:?}");
            let told = told.lock().unwrap();
            let returned = told.iter().position(|(what, _)| *what == "returned");
            assert!(
                told[..=returned.unwrap()]
                    .iter()
                    .all(|&(_, now)| now == nine())
            );
            let rang = told.last() == Some(&("landed", nine() + secs(240)));
            assert_eq!(rang, until.is_some(), "{told:?}");
        }
    }
}
