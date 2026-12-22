//! A started net whose turn lands a failing firing inside its own fire
//! chooses and launches nothing after it, and stops on that failure, the
//! first told (PROTOCOL.md §6.3): it launched what it chose, stopped on an
//! error its choice met, or as at rest or at its `until`. `Mix`, launched by
//! a request, returns as the turn launches `Open`'s due try, once its
//! catch-up has landed what had returned. No test sleeps or polls: `Mix`
//! waits at a gate, and the clock reads a source moved by hand.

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

/// What the turn's choice would come to once `Mix` has failed.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Choice {
    /// `Look`'s guard panics.
    Raises,
    /// Nothing is firable, `Mix` switched off.
    FindsNothing,
    /// `Mix`, its token back, would launch again.
    WouldLaunchIt,
}

/// `Mix`, on a thread, which waits at `gate` and fails; `Open`, inline,
/// whose first try is declined and whose second, 5 seconds later, opens the
/// gate and hears `Mix` return at `returned`; and what `choice` needs.
fn shop(b: &mut NetBuilder, choice: Choice, gate: &Gate, returned: &Arc<Mutex<Receiver<()>>>) {
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    let held = gate.clone();
    b.transition(
        "Mix",
        (TakeArc::new(jobs).named("job"),),
        (),
        move |_: Lent<u32>| {
            held.pass();
            Err::<(), _>(std::io::Error::other("the oven is cold"))
        },
    )
    .real_time_limit(secs(600));
    let keys = b.place::<u32>("Keys");
    b.seed(keys, [1]);
    let (opens, heard, tried) = (gate.clone(), Arc::clone(returned), AtomicBool::new(false));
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
            heard.recv_timeout(PATIENCE).expect("Mix returns");
            Ok(())
        },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(secs(5)));
    if choice == Choice::Raises {
        let skies = b.place::<u32>("Skies");
        b.seed(skies, [1]);
        b.transition(
            "Look",
            (TakeArc::new(skies).named("sky"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .guard(Guard::function("clear", ("sky",), |_: &u32| -> bool {
            panic!("no light")
        }));
    }
}

struct H {
    owner: Owner,
    next: u64,
}

impl H {
    /// The lines of `method` and of each tick the owner then wants, but the
    /// `enabled` ones.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let mut lines = Vec::new();
        let mut next = Some(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }));
        while let Some(input) = next.take() {
            for outgoing in self.owner.handle(input) {
                if let Outgoing::Line(line) = outgoing {
                    no_core_id(&line);
                    lines.push(serde_json::from_str::<Value>(&line).unwrap());
                }
            }
            next = self.owner.wants_tick().then_some(Input::Tick);
        }
        lines.retain(|line| line["method"] != "enabled");
        lines
    }
}

#[test]
fn a_turn_that_lands_a_failure_within_its_fire_stops_on_it() {
    for choice in [Choice::Raises, Choice::FindsNothing, Choice::WouldLaunchIt] {
        for last in [false, true] {
            let case = format!("{choice:?}, its last turn {last}");
            let (gate, hand) = (Gate::new(), ManualTime::new(UNIX_EPOCH));
            let (tell, returned) = mpsc::channel();
            let hears = Arc::new(Mutex::new(returned));
            let (held, source) = (gate.clone(), hand.clone());
            let entry = NetEntry::new("shop", move |_: &Params| -> Result<Net, LoadError> {
                let mut b = NetBuilder::new();
                b.clock(Clock::real().source(source.clone()));
                shop(&mut b, choice, &held, &hears);
                Ok(b.build()?)
            });
            let mut owner = Owner::new(vec![entry], Default::default(), secs(30));
            owner.wake_on_return(move || {
                let _ = tell.send(());
            });
            let mut h = H { owner, next: 0 };
            let clock =
                json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z", "rate": 1});
            h.send("load", json!({"net": "shop", "threads": 4, "clock": clock}));
            h.send("fire", json!({"transition": "Open"}));
            h.send("fire", json!({"transition": "Mix"}));
            gate.arrivals(1);
            if choice == Choice::FindsNothing {
                h.send("switch_off", json!({"transition": "Mix"}));
            }
            hand.move_on(secs(5));
            let params = if last {
                json!({"until": "2026-12-12T09:00:05.000Z"})
            } else {
                json!({})
            };
            let lines = h.send("start", params);
            let methods: Vec<&str> = lines
                .iter()
                .map(|line| line["method"].as_str().unwrap_or("answer"))
                .collect();
            assert_eq!(
                methods,
                [
                    "answer",
                    "try_launched",
                    "landed",
                    "failed",
                    "execution_stopped"
                ],
                "{case}: {lines:#?}"
            );
            let stop = &lines[4]["params"];
            assert_eq!(
                (&stop["reason"], &stop["error_type"], &stop["message"]),
                (
                    &json!("transition_failed"),
                    &json!("error"),
                    &json!("the oven is cold")
                ),
                "{case}"
            );
        }
    }
}
