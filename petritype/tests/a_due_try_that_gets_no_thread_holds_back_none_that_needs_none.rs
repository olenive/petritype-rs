//! Where the system gives no thread for a due try while a call on a thread
//! counts, that try waits, and so does every other whose function needs a
//! thread; a try due after it whose function needs none, inline or async,
//! launches in the same call (`rules/firing.md` 15, 27). The clock reads a
//! source moved by hand, and the function that counts waits at a gate.

use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::{Clock, Lent, Loan, ManualTime, Net, NetBuilder, PlaceRef, TakeArc, Timing};

mod support;
use support::executors::ByHand;
use support::gate::{Gate, Returns};

thread_local! {
    /// Whether the system refuses the threads asked for on this thread.
    static REFUSING: Cell<bool> = const { Cell::new(false) };
}

fn refusing_starter(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    if REFUSING.get() {
        return Err(std::io::Error::other("no threads here"));
    }
    std::thread::spawn(work);
    Ok(())
}

/// `Slow`, on a thread, at `gate`; and, each failing its first try and
/// passing its second, due a second apart in this order: `Charge` on a
/// thread, `Ring`, inline or async, and `Print` on a thread.
struct Desk {
    net: Net,
    rang: PlaceRef<u32>,
    gate: Gate,
    hand: ManualTime,
    by_hand: ByHand,
}

const TRIED: [&str; 3] = ["Charge", "Ring", "Print"];

fn desk(ring_async: bool) -> Desk {
    let (gate, hand) = (Gate::new(), ManualTime::new(SystemTime::UNIX_EPOCH));
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let slow = b.place::<u32>("Slow in");
    b.seed(slow, [1]);
    let (held, lets_go) = (gate.clone(), gate.clone());
    b.transition(
        "Slow",
        (TakeArc::new(slow).named("slow"),),
        (),
        move |_: Lent<u32>| held.pass(),
    )
    .real_time_limit(Duration::from_secs(600));
    let mut rang = None;
    for (after, name) in (1..).zip(TRIED) {
        let from = b.place::<u32>(format!("{name} in"));
        let to = b.place::<u32>(format!("{name} out"));
        b.seed(from, [1]);
        let calls = Arc::new(Mutex::new(0));
        let opens = lets_go.clone();
        let once = move || {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            if *calls == 1 {
                return Err(std::io::Error::other("failed at first"));
            }
            // `Slow` goes on once `Ring` has rung again.
            if name == "Ring" {
                opens.open();
            }
            Ok(())
        };
        let (takes, gives) = ((TakeArc::new(from).named("x"),), (to.named("x"),));
        let mut made = if name == "Ring" && ring_async {
            b.transition_async(name, takes, gives, move |x: Loan<u32>| {
                let done = once();
                async move { done.map(|()| (*x,)) }
            })
        } else {
            b.transition(name, takes, gives, move |x: Lent<u32>| {
                once().map(|()| (*x,))
            })
        };
        made.tries(2)
            .wait_between_tries(Timing::after(Duration::from_secs(after)));
        if name == "Ring" {
            rang = Some(to);
            if !ring_async {
                made.inline();
            }
        }
    }
    let mut net = b.build().unwrap();
    net.set_thread_starter(refusing_starter);
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).unwrap();
    Desk {
        net,
        rang: rang.expect("Ring"),
        gate,
        hand,
        by_hand,
    }
}

impl Desk {
    /// Every try failed once, each next one due, and `Slow` in flight.
    fn all_due_beside_slow(&mut self, ring_async: bool) {
        for name in TRIED {
            let returns = Returns::of(&mut self.net);
            let transition = self.net.transition_named(name).unwrap();
            let firing = self.net.fire(transition).unwrap().expect("named");
            if name == "Ring" && ring_async {
                self.by_hand.run_until_stalled();
            }
            if name != "Ring" {
                returns.next();
            }
            self.net.catch_up().unwrap();
            assert!(firing.is_between_tries(), "{name}");
        }
        let slow = self.net.transition_named("Slow").unwrap();
        self.net.fire(slow).unwrap();
        self.gate.arrivals(1);
        self.hand.move_on(Duration::from_secs(5));
    }

    /// The transitions with a firing between tries.
    fn waiting(&self) -> Vec<String> {
        self.net
            .firings_between_tries()
            .iter()
            .map(|each| {
                let (_, info) = self
                    .net
                    .transitions()
                    .find(|(id, _)| *id == each.transition)
                    .unwrap();
                info.name.to_owned()
            })
            .collect()
    }
}

#[test]
fn a_call_launches_a_due_try_that_needs_no_thread_after_one_refused_a_thread() {
    for ring_async in [false, true] {
        for call in ["catch_up", "catch_up_deep", "step", "fire"] {
            let case = format!("{call}, async {ring_async}");
            let mut desk = desk(ring_async);
            desk.all_due_beside_slow(ring_async);
            REFUSING.set(true);
            match call {
                "catch_up" => drop(desk.net.catch_up().unwrap()),
                "catch_up_deep" => drop(desk.net.catch_up_deep().unwrap()),
                "step" => drop(desk.net.step().unwrap()),
                _ => drop(desk.net.fire(None).unwrap()),
            }
            REFUSING.set(false);
            assert_eq!(desk.waiting(), ["Charge", "Print"], "{case}");
            assert!(desk.net.thread_refused(), "{case}");
            if ring_async {
                desk.by_hand.run_until_stalled();
                desk.net.catch_up().unwrap();
            }
            assert_eq!(desk.net.count(desk.rang.id()), 1, "{case}");
        }
    }
}

/// `Slow` goes on until `Ring` has rung again, so the run would wait for
/// good if the try refused a thread held `Ring`'s back. A sequential run's
/// threads are its net's; the drivers' own tests hold a concurrent run,
/// whose threads are its workers.
#[test]
fn a_run_launches_a_due_try_that_needs_no_thread_after_one_refused_a_thread() {
    let mut desk = desk(false);
    desk.all_due_beside_slow(false);
    let rang = desk.rang;
    let signal = RunSignal::new();
    REFUSING.set(true);
    drivers::run_indefinitely(&mut desk.net, Mode::Sequential, None, &signal, |net| {
        if net.count(rang.id()) == 1 {
            REFUSING.set(false);
            signal.stop();
        }
    })
    .unwrap();
    drivers::run(&mut desk.net, Mode::Sequential, Limits::default()).unwrap();
    for name in TRIED {
        let out = desk.net.place_named(&format!("{name} out")).unwrap();
        assert_eq!(desk.net.count(out), 1, "{name}");
    }
}
