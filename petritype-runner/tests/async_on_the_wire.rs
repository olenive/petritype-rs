//! An async function on the wire: the runner hands each net it loads or
//! resets the spawner its host gave it (`Owner::set_spawner`), and a launch
//! no executor takes is refused `no_spawner`. Over the workshop's `Ship`
//! (PROTOCOL.md §11), whose function passes a pot on at once.

use std::sync::mpsc::{self, Receiver};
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
