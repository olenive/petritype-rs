//! An async function on the wire: the runner hands each net it loads or
//! resets the spawner its host gave it (`Owner::set_spawner`), and a launch
//! no executor takes is refused `no_spawner`. Over the workshop's `Ship`
//! (PROTOCOL.md §11), whose function passes a pot on at once.

use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype_runner::protocol::Request;
use petritype_runner::{Input, Outgoing, Owner};
use serde_json::{Value, json};

#[path = "../examples/parcel_runner/nets.rs"]
#[allow(
    dead_code,
    reason = "the conformance nets, of which this uses the workshop"
)]
mod nets;

/// An owner of the workshop alone, and what tells it a transition function
/// returned.
struct Wire {
    owner: Owner,
    returns: Receiver<()>,
    next: u64,
}

impl Wire {
    fn new(steps: &nets::executor::Steps) -> Wire {
        let mut owner = Owner::new(
            nets::workshop_registry(steps),
            Default::default(),
            Duration::from_secs(30),
        );
        let (tell, returns) = mpsc::channel();
        owner.wake_on_return(move || {
            let _ = tell.send(());
        });
        Wire {
            owner,
            returns,
            next: 0,
        }
    }

    /// Every line one request causes, and those of the returns that follow
    /// while a firing is in flight.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let mut lines = Vec::new();
        let mut input = Some(Input::Request(Request {
            id: self.next.to_string(),
            method: method.to_owned(),
            params,
        }));
        while let Some(next) = input.take() {
            for outgoing in self.owner.handle(next) {
                if let Outgoing::Line(line) = outgoing {
                    lines.push(serde_json::from_str(&line).expect("every line is JSON"));
                }
            }
            if self.owner.wake_in().is_some() {
                input = Some(match self.returns.recv_timeout(Duration::from_secs(20)) {
                    Ok(()) => Input::Returned,
                    Err(_) => Input::Tick,
                });
            }
        }
        lines
    }

    /// Every line one request causes, waiting for no firing.
    fn send_alone(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.to_owned(),
            params,
        });
        self.owner
            .handle(request)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("JSON")),
                Outgoing::Exit => None,
            })
            .collect()
    }

    /// The answer to the request just sent.
    fn answer(lines: &[Value]) -> &Value {
        lines.last().expect("an answer")
    }
}

/// Ships a vase and says what the `fire` was answered.
fn ship_a_vase(wire: &mut Wire) -> Value {
    wire.send("inject", json!({"place": "Crate", "token": "Vase"}));
    let lines = wire.send("fire", json!({"transition": "Ship", "wait": true}));
    Wire::answer(&lines).clone()
}

#[test]
fn a_loaded_and_a_reset_net_go_by_the_host_s_spawner() {
    let pool = nets::executor::Pool::new(1);
    let mut wire = Wire::new(&pool.steps());
    wire.send("load", json!({"net": "workshop"}));

    let refused = ship_a_vase(&mut wire);
    assert_eq!(refused["error"]["code"], "no_spawner", "{refused}");

    wire.owner.set_spawner(pool.spawner());
    let shipped = wire.send("fire", json!({"transition": "Ship", "wait": true}));
    let answer = Wire::answer(&shipped);
    assert_eq!(
        answer["result"]["firings"][0]["status"], "landed",
        "{answer}"
    );
    assert!(
        shipped
            .iter()
            .any(|line| line["method"] == "landed" && line["params"]["transition"] == "Ship"),
        "{shipped:?}"
    );

    wire.send("reset", json!({}));
    let again = ship_a_vase(&mut wire);
    assert_eq!(again["result"]["firings"][0]["status"], "landed", "{again}");
}

/// A `reset` cancels what is in flight, and its `failed` says what became
/// of the async function it stopped, here one no step of its task had
/// begun.
#[test]
fn a_reset_says_what_became_of_the_async_function_it_stopped() {
    let pool = nets::executor::Pool::new(1);
    let mut wire = Wire::new(&pool.steps());
    let tasks = Arc::new(Mutex::new(Vec::new()));
    let keeps = Arc::clone(&tasks);
    wire.owner
        .set_spawner(petritype::Spawner::on_own_threads(move |task| {
            keeps.lock().unwrap().push(task);
            Ok(())
        }));
    wire.send("load", json!({"net": "workshop"}));
    wire.send("inject", json!({"place": "Crate", "token": "Vase"}));
    wire.send_alone("fire", json!({"transition": "Ship"}));
    assert_eq!(tasks.lock().unwrap().len(), 1, "in flight");
    let lines = wire.send_alone("reset", json!({}));
    let failed: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "failed")
        .collect();
    let [failed] = failed[..] else {
        panic!("one `failed`: {lines:?}");
    };
    assert_eq!(failed["params"]["kind"], "cancelled", "{failed}");
    assert_eq!(failed["params"].get("abandoned"), None, "{failed}");
    assert_eq!(
        failed["params"]["error"],
        "the firing was cancelled before it landed: its transition function had not begun, and \
         never runs"
    );
}
