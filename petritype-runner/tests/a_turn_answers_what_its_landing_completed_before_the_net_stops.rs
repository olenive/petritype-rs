//! Where a turn of a started net lands a firing a request waits for, or a
//! wake does, and the net then stops, the answer comes before the
//! `execution_stopped`, with `running: true`, whatever stops it: a choice
//! that fails, nothing left to fire, something it waits for, its `until`,
//! or a firing that failed, the request's own or another (PROTOCOL.md
//! §6.3). `Pack` waits at a gate; the clock reads a source moved by hand.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, Guard, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, PATIENCE, no_core_id};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// What stops the net once `Pack` has ended.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stops {
    /// `Ship`'s guard, asked of what was packed, panics.
    AChoice,
    /// Nothing is left to fire.
    AtRest,
    /// `Approve`'s firing, reserved, waits for its launch.
    Waiting,
    /// The clock reads its `until`.
    AtUntil,
    /// `Pack` fails.
    ItsFailure,
    /// `Spill`, whose function returns with `Pack`'s, fails.
    AnothersFailure,
}

const STOPS: [Stops; 6] = [
    Stops::AChoice,
    Stops::AtRest,
    Stops::Waiting,
    Stops::AtUntil,
    Stops::ItsFailure,
    Stops::AnothersFailure,
];

/// Which call of the runner's own lands `Pack`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LandedBy {
    /// The wake its return makes.
    AWake,
    /// The first turn's own fire: `Pack` returns as the turn launches the
    /// tries due before it.
    ATurn,
}

/// `Orders -(Pack)-> Packed`, on a thread, at `gate`; `Open`, inline, whose
/// first try is declined and whose second, 5 seconds later, opens the gate
/// and hears each function return at `returned`; and what `stops` needs.
fn shop(b: &mut NetBuilder, stops: Stops, gate: &Gate, returned: &Arc<Mutex<Receiver<()>>>) {
    let orders = b.place::<u32>("Orders");
    let packed = b.place::<u32>("Packed");
    b.seed(orders, [7]);
    let held = gate.clone();
    b.transition(
        "Pack",
        (TakeArc::new(orders).named("order"),),
        (packed.named("order").passing_on("order"),),
        move |order: Lent<u32>| {
            held.pass();
            if stops == Stops::ItsFailure {
                return Err(std::io::Error::other("the box tore"));
            }
            Ok((order.pass_on(),))
        },
    )
    .real_time_limit(secs(600));

    let keys = b.place::<u32>("Keys");
    b.seed(keys, [1]);
    let (opens, heard) = (gate.clone(), Arc::clone(returned));
    let tried = AtomicBool::new(false);
    b.transition(
        "Open",
        (TakeArc::new(keys).named("key"),),
        (),
        move |_: Lent<u32>| {
            if !tried.swap(true, Ordering::SeqCst) {
                return Err(std::io::Error::other("jammed"));
            }
            opens.open();
            let heard = heard.lock().unwrap();
            for _ in 0..calls(stops) {
                heard.recv_timeout(PATIENCE).expect("a function returns");
            }
            Ok(())
        },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(secs(5)));

    let cups = b.place::<u32>("Cups");
    b.seed(cups, [1]);
    match stops {
        Stops::AChoice => {
            b.transition(
                "Ship",
                (TakeArc::new(packed).named("parcel"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .guard(Guard::function("fits", ("parcel",), |_: &u32| -> bool {
                panic!("the scale broke")
            }));
        }
        Stops::Waiting => {
            b.transition(
                "Approve",
                (TakeArc::new(cups).named("cup"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .waits_for_launch();
        }
        Stops::AnothersFailure => {
            let held = gate.clone();
            b.transition(
                "Spill",
                (TakeArc::new(cups).named("cup"),),
                (),
                move |_: Lent<u32>| {
                    held.pass();
                    Err::<(), _>(std::io::Error::other("spilt"))
                },
            )
            .real_time_limit(secs(600));
        }
        Stops::AtRest | Stops::AtUntil | Stops::ItsFailure => {}
    }
}

/// How many functions wait at the gate.
fn calls(stops: Stops) -> usize {
    if stops == Stops::AnothersFailure {
        2
    } else {
        1
    }
}

struct H {
    owner: Owner,
    returned: Arc<Mutex<Receiver<()>>>,
    next: u64,
}

impl H {
    /// The lines of `input` alone, and of each tick the owner then wants.
    fn input(&mut self, input: Input) -> Vec<Value> {
        let mut lines = Vec::new();
        let mut next = Some(input);
        while let Some(input) = next.take() {
            for outgoing in self.owner.handle(input) {
                if let Outgoing::Line(line) = outgoing {
                    no_core_id(&line);
                    lines.push(serde_json::from_str(&line).unwrap());
                }
            }
            next = self.owner.wants_tick().then_some(Input::Tick);
        }
        lines
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }
}

#[test]
fn an_answer_a_landing_completes_comes_before_the_stop_that_follows() {
    for landed_by in [LandedBy::AWake, LandedBy::ATurn] {
        for stops in STOPS {
            let case = format!("{landed_by:?}, {stops:?}");
            let (gate, hand) = (Gate::new(), ManualTime::new(UNIX_EPOCH));
            let (tell, returned) = mpsc::channel();
            let returned = Arc::new(Mutex::new(returned));
            let (held, source, hears) = (gate.clone(), hand.clone(), Arc::clone(&returned));
            let entry = NetEntry::new("shop", move |_: &Params| -> Result<Net, LoadError> {
                let mut b = NetBuilder::new();
                b.clock(Clock::real().source(source.clone()));
                shop(&mut b, stops, &held, &hears);
                Ok(b.build()?)
            });
            let mut owner = Owner::new(vec![entry], Default::default(), secs(30));
            owner.wake_on_return(move || {
                let _ = tell.send(());
            });
            let mut h = H {
                owner,
                returned,
                next: 0,
            };
            let clock =
                json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z", "rate": 1});
            h.send("load", json!({"net": "shop", "threads": 4, "clock": clock}));
            if stops == Stops::Waiting {
                h.send("fire", json!({"transition": "Approve"}));
            }
            h.send("fire", json!({"transition": "Open"}));
            if stops == Stops::AnothersFailure {
                h.send("fire", json!({"transition": "Spill"}));
            }
            let lines = h.send("fire", json!({"transition": "Pack", "wait": true}));
            assert!(
                lines.iter().all(|line| line.get("id").is_none()),
                "{case}: it waits"
            );
            let asked = h.next.to_string();
            gate.arrivals(calls(stops));

            let params = if stops == Stops::AtUntil {
                json!({"until": "2026-12-12T09:00:05.000Z"})
            } else {
                json!({})
            };
            let lines = match landed_by {
                LandedBy::ATurn => {
                    hand.move_on(secs(5));
                    h.send("start", params)
                }
                LandedBy::AWake => {
                    let started = h.send("start", params);
                    assert_eq!(started.len(), 1, "{case}: {started:#?}");
                    // `Open`'s try lets `Pack` go as this wake launches it,
                    // and `Pack` lands at the next.
                    hand.move_on(secs(5));
                    h.input(Input::Tick)
                }
            };
            let [.., answer, stop] = &lines[..] else {
                panic!("{case}: {lines:#?}");
            };
            assert_eq!(answer["id"], json!(asked), "{case}: {lines:#?}");
            assert_eq!(answer["result"]["running"], true, "{case}");
            let status = if stops == Stops::ItsFailure {
                "failed"
            } else {
                "landed"
            };
            assert_eq!(answer["result"]["firings"][0]["status"], status, "{case}");
            assert_eq!(stop["method"], "execution_stopped", "{case}: {lines:#?}");
            let stop = &stop["params"];
            assert_eq!(stop["running"], false, "{case}");
            let (reason, says) = match stops {
                Stops::AChoice => ("transition_failed", Some("the scale broke")),
                Stops::AtRest => ("no_enabled_transitions", None),
                Stops::Waiting => ("waiting", None),
                Stops::AtUntil => ("until_reached", None),
                Stops::ItsFailure => ("transition_failed", Some("the box tore")),
                Stops::AnothersFailure => ("transition_failed", Some("spilt")),
            };
            assert_eq!(stop["reason"], reason, "{case}");
            assert_eq!(
                stop["message"]
                    .as_str()
                    .map(|said| says.is_some_and(|says| said.ends_with(says))),
                says.map(|_| true),
                "{case}: {stop}"
            );
        }
    }
}
