//! A run that a function the engine abandoned holds up wakes as that
//! function returns, with a firing still in flight too: what it held back
//! launches then, and not once that firing lands (`rules/firing.md` 19). No
//! test sleeps or polls: transition functions wait at gates.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::{Clock, Event, Lent, ManualTime, NetBuilder, TakeArc, Timing};

mod support;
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
