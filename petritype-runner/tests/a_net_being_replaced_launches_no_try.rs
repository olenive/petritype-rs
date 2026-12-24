//! A `reset`, or a `load`, is done with the net it replaces at once
//! (PROTOCOL.md §6.3): what has returned lands and every firing still
//! reserved, between tries or in flight is cancelled (`rules/firing.md` 23).
//! No due try launches, to be cancelled at once. The clock stands still, or
//! reads a source moved by hand.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, request, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }
}

/// `Charge`, inline, its next try due, and `Note`, in flight on a thread:
/// both are cancelled, and `Charge`'s second try is never made.
#[test]
fn a_due_try_of_the_net_replaced_is_cancelled_and_not_launched() {
    for (method, params) in [("reset", json!({})), ("load", json!({"net": "till"}))] {
        for moving in [false, true] {
            let case = format!("{method}, moving {moving}");
            let hand = ManualTime::new(UNIX_EPOCH);
            let (source, gate) = (hand.clone(), Gate::new());
            let (calls, held) = (Arc::new(AtomicUsize::new(0)), gate.clone());
            let counted = Arc::clone(&calls);
            let entry = NetEntry::new("till", move |_: &Params| -> Result<Net, LoadError> {
                let mut b = NetBuilder::new();
                b.exposed();
                b.clock(Clock::real().source(source.clone()));
                let orders = b.place::<u32>("Orders");
                let notes = b.place::<u32>("Notes");
                b.seed(orders, [7]);
                b.seed(notes, [1]);
                let counted = Arc::clone(&counted);
                b.transition(
                    "Charge",
                    (TakeArc::new(orders).named("order"),),
                    (),
                    move |_: Lent<u32>| {
                        counted.fetch_add(1, Ordering::SeqCst);
                        Err::<(), _>(std::io::Error::other("declined"))
                    },
                )
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(Duration::from_secs(5)));
                let held = held.clone();
                b.transition(
                    "Note",
                    (TakeArc::new(notes).named("note"),),
                    (),
                    move |_: Lent<u32>| held.pass(),
                );
                Ok(b.build()?)
            });
            let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
            let wakes = Wakes::of(&mut owner);
            let mut h = H {
                owner,
                wakes,
                next: 0,
            };
            let clock = json!({
                "kind": "simulated",
                "start": "2026-12-12T09:00:00.000Z",
                "rate": i32::from(moving),
            });
            h.send("load", json!({"net": "till", "clock": clock}));
            h.send("fire", json!({"transition": "Charge"}));
            h.send("fire", json!({"transition": "Note"}));
            gate.arrivals(1);
            if moving {
                hand.move_on(Duration::from_secs(6));
            } else {
                h.send("advance", json!({}));
            }

            let lines = h.send(method, params.clone());
            let told: Vec<(&str, &Value)> = lines
                .iter()
                .filter_map(|line| Some((line["method"].as_str()?, &line["params"]["kind"])))
                .filter(|(method, _)| !["enabled", "load_progress"].contains(method))
                .collect();
            let cancelled = json!("cancelled");
            assert_eq!(
                told,
                [
                    ("failed", &cancelled),
                    ("failed", &cancelled),
                    ("reloaded", &Value::Null)
                ],
                "{case}: {lines:#?}"
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{case}");
            gate.open();
            h.wakes.take(1);
        }
    }
}
