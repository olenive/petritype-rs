//! A run that a function the engine abandoned holds up wakes as that
//! function returns, with a firing still in flight too: what it held back
//! launches then, and not once that firing lands (`rules/firing.md` 19). No
//! test sleeps or polls: transition functions wait at gates.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::{Clock, Event, Lent, ManualTime, NetBuilder, TakeArc, Timing};

use crate::support;
use support::gate::{Gate, Returns, patiently};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// `Mix` is in flight, at a gate that `Charge`'s second try alone opens.
/// That try is due, and held up by `Work`'s abandoned function, which goes
/// on as the run's first round tells the return of another, `Brief`'s: the
/// run waits by then. It waited for `Mix`, which nothing let go.
#[test]
fn a_run_with_a_firing_in_flight_wakes_as_an_abandoned_function_returns() {
    for (mode, endless) in [
        (Mode::Sequential, false),
        (Mode::Concurrent, false),
        (Mode::Sequential, true),
        (Mode::Concurrent, true),
    ] {
        let case = format!("{mode:?}, endless {endless}");
        let hand = ManualTime::new(std::time::SystemTime::UNIX_EPOCH + secs(1_797_066_000));
        let [mix, work, brief] = [Gate::new(), Gate::new(), Gate::new()];
        let signal = RunSignal::new();
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        for (name, gate, limit) in [("Mix", &mix, 600), ("Work", &work, 5), ("Brief", &brief, 5)] {
            let from = b.place::<u32>(format!("{name} in"));
            b.seed(from, [1]);
            let held = gate.clone();
            b.transition(
                name,
                (TakeArc::new(from).named("one"),),
                (),
                move |_: Lent<u32>| held.pass(),
            )
            .real_time_limit(secs(limit))
            .switched_off_when_failed(true);
        }
        let orders = b.place::<u32>("Orders");
        b.seed(orders, [7]);
        let tried = AtomicBool::new(false);
        let (lets_go, stops) = (mix.clone(), signal.clone());
        b.transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (),
            move |_: Lent<u32>| {
                if !tried.swap(true, Ordering::SeqCst) {
                    return Err(std::io::Error::other("declined"));
                }
                lets_go.open();
                stops.stop();
                Ok(())
            },
        )
        .tries(2)
        .wait_between_tries(Timing::after(secs(6)));
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let fire = |net: &mut petritype::Net, name: &str| {
            let transition = net.transition_named(name).unwrap();
            net.fire(transition).unwrap().expect("named")
        };
        let charge = fire(&mut net, "Charge");
        returns.next();
        net.catch_up().unwrap();
        assert!(charge.is_between_tries(), "{case}");
        let mixing = fire(&mut net, "Mix");
        fire(&mut net, "Work");
        fire(&mut net, "Brief");
        work.arrivals(1);
        brief.arrivals(1);
        hand.move_on(secs(6));
        net.catch_up().unwrap();
        assert_eq!(net.abandoned().len(), 2, "{case}");
        brief.open();
        returns.next();
        net.observe(move |event, _, _| {
            if matches!(event, Event::FunctionReturned { .. }) {
                work.open();
            }
        });

        let summary = patiently("the run", &mut net, move |net| {
            if endless {
                drivers::run_indefinitely(net, mode, None, &signal, |_| {})
            } else {
                drivers::run(net, mode, Limits::default())
            }
        })
        .unwrap();
        let landed =
            |firing: &petritype::Firing| firing.outcome().is_some_and(petritype::Outcome::landed);
        assert!(landed(&charge) && landed(&mixing), "{case}: {summary:?}");
    }
}

/// `Work`'s abandoned function holds the run up, and never returns while it
/// goes; `Charge`, between its tries, reaches its net-time deadline, moved
/// to once the run's first round has told the return of `Brief`'s: the run
/// wakes then and fails it, which ends it, though nothing returned
/// (`rules/time.md` 17, `rules/firing.md` 4). It waited for `Work`'s
/// return, or, with `Mix` in flight in a run that ends, for that too.
#[test]
fn a_run_held_up_wakes_at_the_deadline_of_a_firing_between_tries() {
    for (mode, endless, in_flight) in [Mode::Sequential, Mode::Concurrent]
        .into_iter()
        .flat_map(|mode| [false, true].map(|endless| (mode, endless)))
        .flat_map(|(mode, endless)| [false, true].map(|mixing| (mode, endless, mixing)))
    {
        let case = format!("{mode:?}, endless {endless}, in flight {in_flight}");
        let hand = ManualTime::new(std::time::SystemTime::UNIX_EPOCH + secs(1_797_066_000));
        let [mix, work, brief] = [Gate::new(), Gate::new(), Gate::new()];
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        for (name, gate, limit) in [("Mix", &mix, 600), ("Work", &work, 5), ("Brief", &brief, 5)] {
            let from = b.place::<u32>(format!("{name} in"));
            b.seed(from, [1]);
            let held = gate.clone();
            b.transition(
                name,
                (TakeArc::new(from).named("one"),),
                (),
                move |_: Lent<u32>| held.pass(),
            )
            .real_time_limit(secs(limit))
            .switched_off_when_failed(true);
        }
        let orders = b.place::<u32>("Orders");
        b.seed(orders, [7]);
        b.transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (),
            |_: Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(secs(60)))
        .net_time_deadline(Timing::after(secs(10)));
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let fire = |net: &mut petritype::Net, name: &str| {
            let transition = net.transition_named(name).unwrap();
            net.fire(transition).unwrap().expect("named")
        };
        let charge = fire(&mut net, "Charge");
        assert!(charge.is_between_tries(), "{case}");
        if in_flight {
            fire(&mut net, "Mix");
        }
        fire(&mut net, "Work");
        fire(&mut net, "Brief");
        work.arrivals(1);
        brief.arrivals(1);
        hand.move_on(secs(6));
        net.catch_up().unwrap();
        assert_eq!(net.abandoned().len(), 2, "{case}");
        brief.open();
        returns.next();
        let (tells, told) = std::sync::mpsc::channel();
        // `Mix` lands once the run has failed `Charge`, which it ends with.
        let lets_go = mix.clone();
        net.observe(move |event, _, _| match event {
            Event::FunctionReturned { .. } => drop(tells.send(())),
            Event::Failed { .. } => lets_go.open(),
            _ => {}
        });
        let mover = std::thread::spawn(move || {
            told.recv().expect("the run's first round tells a return");
            hand.move_on(secs(5));
        });

        let failed = patiently(&format!("{case}: the run"), &mut net, move |net| {
            if endless {
                drivers::run_indefinitely(net, mode, None, &RunSignal::new(), |_| {})
            } else {
                drivers::run(net, mode, Limits::default())
            }
        });
        mover.join().unwrap();
        assert!(
            matches!(&failed, Err(drivers::DriverError::FiringFailed { error, .. })
                if error.kind == petritype::FailureKind::DeadlinePassed),
            "{case}: {failed:?}"
        );
        assert_eq!(net.abandoned().len(), 1, "{case}: Work's runs still");
        work.open();
    }
}

/// The deadline passes as the round that finds the run held up looks, once
/// it has failed what was out of time by then: as it tells the return of
/// `Brief`'s function, in a net inside, which moves the time on. The round
/// fails `Charge`, and the run ends with that; a sequential one waited for
/// `Work`'s return.
#[test]
fn a_firing_a_held_up_round_finds_out_of_time_ends_the_run() {
    for (mode, endless) in [
        (Mode::Sequential, false),
        (Mode::Concurrent, false),
        (Mode::Sequential, true),
        (Mode::Concurrent, true),
    ] {
        let case = format!("{mode:?}, endless {endless}");
        let hand = ManualTime::new(std::time::SystemTime::UNIX_EPOCH + secs(1_797_066_000));
        let [work, brief] = [Gate::new(), Gate::new()];
        let holds = |b: &mut NetBuilder, name: &str, gate: &Gate| {
            let from = b.place::<u32>(format!("{name} in"));
            b.seed(from, [1]);
            let held = gate.clone();
            b.transition(
                name,
                (TakeArc::new(from).named("one"),),
                (),
                move |_: Lent<u32>| held.pass(),
            )
            .real_time_limit(secs(5))
            .switched_off_when_failed(true)
            .id()
        };
        let mut inner = NetBuilder::new();
        let briefly = holds(&mut inner, "Brief", &brief);
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let place = b.subnet_place("Desk", inner.build().unwrap());
        let working = holds(&mut b, "Work", &work);
        let orders = b.place::<u32>("Orders");
        b.seed(orders, [7]);
        let charge = b
            .transition(
                "Charge",
                (TakeArc::new(orders).named("order"),),
                (),
                |_: Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
            )
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(secs(60)))
            .net_time_deadline(Timing::after(secs(10)))
            .id();
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        net.fire(charge).unwrap();
        net.fire(working).unwrap();
        net.subnet_scope(place.id(), |desk| desk.fire(briefly).unwrap())
            .unwrap();
        work.arrivals(1);
        brief.arrivals(1);
        hand.move_on(secs(6));
        net.catch_up().unwrap();
        brief.open();
        returns.next();
        net.subnet_scope(place.id(), |desk| {
            desk.observe(move |event, _, _| {
                if matches!(event, Event::FunctionReturned { .. }) {
                    hand.move_on(secs(5));
                }
            });
        })
        .unwrap();

        let failed = patiently(&format!("{case}: the run"), &mut net, move |net| {
            if endless {
                drivers::run_indefinitely(net, mode, None, &RunSignal::new(), |_| {})
            } else {
                drivers::run(net, mode, Limits::default())
            }
        });
        assert!(
            matches!(&failed, Err(drivers::DriverError::FiringFailed { error, .. })
                if error.kind == petritype::FailureKind::DeadlinePassed),
            "{case}: {failed:?}"
        );
        work.open();
    }
}
