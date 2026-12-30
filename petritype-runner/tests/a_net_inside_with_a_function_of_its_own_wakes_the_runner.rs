//! The runner lands a transition function of a net inside as it returns,
//! also where the designer gave that net a `wake_on_return` of its own,
//! whichever way the function was launched: by a `fire` that leaves the
//! choice to the net, by a `launch` addressed to the net inside, by a
//! started net, or as a later try. The designer's function is called as
//! well.
//!
//! The runner waits for its own wake alone, and so would land it at its
//! real-time limit, minutes later, were it not woken. Nothing sleeps or
//! polls.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, PATIENCE, Wakes, settle};

/// The real-time limit of every firing, far past [`PATIENCE`].
const LIMIT: Duration = Duration::from_secs(300);

/// How the function of the car's `Charge` is launched.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Launched {
    ByTheNetsChoice,
    ByALaunchInside,
    ByAStartedNet,
    AsALaterTry,
}

/// What a declined charge fails with.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// A yard with a car at `Lot`, the car's net telling `designer` of each
/// return. The car's `Charge` waits at `gate`; its first call declines
/// where the way asks for a later try, and it waits for its launch where
/// the way launches it.
fn yard(way: Launched, gate: &Gate, designer: &Sender<()>) -> Result<Net, LoadError> {
    let mut car = NetBuilder::new();
    let orders = car.place::<u32>("Orders");
    let paid = car.place::<u32>("Paid");
    car.seed(orders, [1]);
    let declined = AtomicBool::new(way != Launched::AsALaterTry);
    let held = gate.clone();
    let mut charge = car.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid"),),
        move |order: Lent<u32>| {
            if !declined.swap(true, Ordering::SeqCst) {
                return Err(Declined);
            }
            held.pass();
            Ok((*order,))
        },
    );
    match way {
        Launched::ByALaunchInside => {
            charge.waits_for_launch();
        }
        Launched::AsALaterTry => {
            charge
                .tries(2)
                .wait_between_tries(Timing::after(Duration::ZERO));
        }
        Launched::ByTheNetsChoice | Launched::ByAStartedNet => {}
    }
    let mut car = car.build()?;
    let tell = designer.clone();
    car.wake_on_return(move || {
        let _ = tell.send(());
    });
    let mut b = NetBuilder::new();
    let lot = b.place_nested::<Net>("Lot");
    b.seed(lot, [car]);
    Ok(b.build()?)
}

struct Runner {
    owner: Owner,
    wakes: Wakes,
}

impl Runner {
    /// What `input` has the owner tell, each line parsed.
    fn handle(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    /// What request `method` has it tell, an answer that is a result among
    /// it.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        let told = self.handle(Input::Request(Request {
            id: "1".to_owned(),
            method: method.into(),
            params,
        }));
        assert!(
            told.iter().any(|line| line.get("result").is_some()),
            "{method}: {told:#?}"
        );
        told
    }
}

/// How often `lines` tell the event `method` of the net inside.
fn inside(lines: &[Value], method: &str) -> usize {
    lines
        .iter()
        .filter(|line| line["method"] == "nested" && line["params"]["event"]["method"] == method)
        .count()
}

/// The result that answers the request `told` tells of.
fn result(told: &[Value]) -> &Value {
    let answer = told.iter().find(|line| line.get("result").is_some());
    &answer.expect("an answer")["result"]
}

#[test]
fn a_function_of_a_net_inside_with_its_own_wake_lands_as_it_returns() {
    for way in [
        Launched::ByTheNetsChoice,
        Launched::ByALaunchInside,
        Launched::ByAStartedNet,
        Launched::AsALaterTry,
    ] {
        let gate = Gate::new();
        let (designer, told_designer): (Sender<()>, Receiver<()>) = mpsc::channel();
        let held = gate.clone();
        let entry = NetEntry::new("yard", move |_| yard(way, &held, &designer));
        let mut owner = Owner::new(vec![entry], Default::default(), LIMIT);
        let wakes = Wakes::of(&mut owner);
        let mut runner = Runner { owner, wakes };
        runner.send(
            "load",
            json!({"net": "yard",
                   "clock": {"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"}}),
        );
        match way {
            Launched::ByTheNetsChoice => {
                runner.send("fire", json!({}));
            }
            Launched::ByALaunchInside => {
                runner.send("fire", json!({}));
                let state = runner.send("get_state", json!({}));
                let car = &result(&state)["marking"]["places"]["Lot"]["tokens"][0]["nets"][0];
                let nested_id = &car["nested_id"];
                runner.send(
                    "launch",
                    json!({"transition": "Charge", "nested_id": nested_id}),
                );
            }
            Launched::ByAStartedNet => {
                runner.send("start", json!({}));
            }
            Launched::AsALaterTry => {
                runner.send("fire", json!({}));
                runner.wakes.take(1);
                let told = runner.handle(Input::Returned);
                assert_eq!(inside(&told, "try_launched"), 1, "{told:#?}");
            }
        }
        gate.arrivals(1);
        assert!(
            runner.owner.wake_in() > Some(PATIENCE),
            "{way:?}: it looks at its real-time limit, unless it is woken"
        );
        gate.open();
        // The runner's own wake, and then the request that comes next lands
        // what returned.
        runner.wakes.take(1);
        let told = runner.send("get_state", json!({}));
        assert_eq!(inside(&told, "landed"), 1, "{way:?}: {told:#?}");
        let car = result(&told)["marking"]["places"]["Lot"]["tokens"][0]["nets"][0].clone();
        let told = runner.send("get_state", json!({"nested_id": car["nested_id"]}));
        let paid = &result(&told)["marking"]["places"]["Paid"];
        assert_eq!(paid["count"], 1, "{way:?}: {told:#?}");
        assert!(!runner.owner.functions_running(), "{way:?}");
        // One call for each function that returned, the designer's told
        // first.
        runner.wakes.all_taken();
        let returned = if way == Launched::AsALaterTry { 2 } else { 1 };
        assert_eq!(told_designer.try_iter().count(), returned, "{way:?}");
    }
}
