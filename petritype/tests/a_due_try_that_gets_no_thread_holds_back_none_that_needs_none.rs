//! Where the system gives no thread for a due try while a call on a thread
//! counts, that try waits, and so does every other whose function needs a
//! thread; a try due after it whose function needs none, inline or async,
//! launches in the same call (`rules/firing.md` 15, 27). With no call
//! counting, the call ends with the refusal, and every try due after the one
//! refused waits behind it, one that needs no thread included. The clock
//! reads a source moved by hand, and the function that counts waits at a
//! gate.

use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::{
    Clock, Event, Firing, Launch, Lent, Loan, ManualTime, Net, NetBuilder, NetError, PlaceRef,
    TakeArc, Timing,
};

use crate::support;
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
/// thread, `Ring`, inline or async, and `Print` on a thread; and `Book`,
/// inline, which waits for its launch, with no token.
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
    let bookings = b.place::<u32>("Bookings");
    b.transition(
        "Book",
        (TakeArc::new(bookings).named("booking"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .waits_for_launch();
    b.exposed();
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
        self.all_fail_once(ring_async);
        let slow = self.net.transition_named("Slow").unwrap();
        self.net.fire(slow).unwrap();
        self.gate.arrivals(1);
        self.hand.move_on(Duration::from_secs(5));
    }

    /// Every try failed once, the first due next in a second: the firings.
    fn all_fail_once(&mut self, ring_async: bool) -> [Firing; 3] {
        TRIED.map(|name| {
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
            firing
        })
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

/// With no call counting, each call that would launch the tries due ends
/// with the refusal of `Charge`, due first, as often as it is made, and
/// launches nothing: neither `Ring`, which needs no thread, nor `Print`, nor
/// anything of its own. Once a thread can be had, the next call launches all
/// three, the earliest due first. The drivers' own tests hold a run.
#[test]
fn with_no_call_counting_the_tries_due_after_one_refused_a_thread_wait_behind_it() {
    for ring_async in [false, true] {
        for call in [
            "catch_up",
            "catch_up_deep",
            "step",
            "fire",
            "fire by name",
            "fire of a turn",
            "launch",
            "cancel",
            "wait",
        ] {
            let case = format!("{call}, async {ring_async}");
            let mut desk = desk(ring_async);
            let bookings = desk.net.place_ref::<u32>("Bookings").unwrap();
            desk.net.put(bookings, 1);
            let named = |net: &Net, name: &str| net.transition_named(name).unwrap();
            let (slow, book) = (named(&desk.net, "Slow"), named(&desk.net, "Book"));
            let booked = desk.net.fire(book).unwrap().expect("reserved");
            let [charge, ..] = desk.all_fail_once(ring_async);
            desk.hand.move_on(Duration::from_secs(5));
            let told = Arc::new(Mutex::new(Vec::new()));
            let tells = Arc::clone(&told);
            desk.net.observe(move |event, _, _| match event {
                Event::TryLaunched { transition, .. } | Event::Launched { transition, .. } => {
                    tells.lock().unwrap().push(*transition);
                }
                _ => {}
            });

            let net = &mut desk.net;
            REFUSING.set(true);
            for _ in 0..2 {
                let refused = match call {
                    "catch_up" => net.catch_up().map(drop),
                    "catch_up_deep" => net.catch_up_deep().map(drop),
                    "step" => net.step().map(drop),
                    "fire" => net.fire(None).map(drop),
                    "fire by name" => net.fire(slow).map(drop),
                    "fire of a turn" => net.fire_turn_with(Launch::default(), |_, _| {}).map(drop),
                    "launch" => net.launch(book, Value::None).map(drop),
                    "cancel" => net.cancel(book).map(drop),
                    _ => net.wait(std::slice::from_ref(&charge)).map(drop),
                };
                let Err(NetError::ThreadUnavailable(refused)) = refused else {
                    panic!("{case}: {refused:?}");
                };
                assert_eq!(refused.name, "Charge", "{case}");
                assert!(booked.is_reserved(), "{case}");
                assert!(told.lock().unwrap().is_empty(), "{case}");
                assert_eq!(net.firings_between_tries().len(), 3, "{case}");
            }
            REFUSING.set(false);
            net.catch_up().unwrap();
            let order = TRIED.map(|name| named(net, name));
            assert_eq!(*told.lock().unwrap(), order, "{case}");
        }
    }
}
