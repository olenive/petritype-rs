//! A firing whose cancel was asked and that has not ended carries
//! `cancel_asked: true` wherever the wire lists one, the key absent otherwise
//! (PROTOCOL.md §5, §5.2, §5.3, §6.3, §7.1). A program that hosts the runner
//! asks it: its cancel of all under way leaves a firing reserved or between
//! tries in a net that an abandoned function keeps, until the first call that
//! lands once the function has returned. The next try of one so left is due
//! nowhere. No test sleeps: the clock stands still, and a function waits at a
//! gate.

use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, Lent, Net, NetBuilder, ReadArc, Stepping, TakeArc, Timing};
use petritype_runner::Host;
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, PATIENCE};

const MINUTE: Duration = Duration::from_secs(60);

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

/// The van's net: `Hold` reads the car in `Bay`, two at once, each firing
/// reserved, or, where not `reserved`, `Tow` reads it between tries, its
/// deadline half a minute on and its next try a minute; and the
/// car has a bell to ring.
fn depot(reserved: bool) -> Net {
    let mut car = exposed();
    let bells = car.place::<u32>("Bells");
    car.seed(bells, [1]);
    let take = (TakeArc::new(bells).named("bell"),);
    car.transition("Ring", take, (), |_: Lent<u32>| {});
    let mut b = exposed();
    let bay = b.place_nested::<Net>("Bay");
    b.seed(bay, [car.build().unwrap()]);
    if reserved {
        let read = (ReadArc::new(bay).named("car"),);
        b.transition("Hold", read, (), |_: &Net| {})
            .waits_for_launch()
            .auto_concurrency(2);
    } else {
        let read = (ReadArc::new(bay).named("car"),);
        let declined = |_: &Net| Err::<(), _>(std::io::Error::other("declined"));
        b.transition("Tow", read, (), declined)
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(MINUTE))
            .net_time_deadline(Timing::after(MINUTE / 2));
    }
    b.build().unwrap()
}

/// A city that a program hosts, whose `Move` reads the van, its function at
/// the gate.
struct City {
    host: Host,
    gate: Gate,
    returns: Receiver<()>,
    depot: String,
}

impl City {
    /// `name` fired `times` in the van's net, and `Move` in flight.
    fn new(reserved: bool, name: &str, times: usize) -> City {
        let mut b = exposed();
        b.clock(Clock::simulated(UNIX_EPOCH));
        let vans = b.place_nested::<Net>("Vans");
        b.stepping(vans, Stepping::Passive);
        b.seed(vans, [depot(reserved)]);
        let gate = Gate::new();
        let held = gate.clone();
        let read = (ReadArc::new(vans).named("van"),);
        b.transition("Move", read, (), move |_: &Net| held.pass());
        let mut net = b.build().unwrap();
        let (tell, returns) = mpsc::channel();
        net.wake_on_return(move || {
            let _ = tell.send(());
        });
        let token = net.tokens(vans.id()).next().unwrap().0;
        let depot = net.nested(vans.id(), token).unwrap()[0].1.id().to_string();
        let mut host = Host::new("city", net);
        host.change(|net| {
            net.nested_scope(vans.id(), token, |nets| {
                let transition = nets[0].1.transition_named(name).unwrap();
                for _ in 0..times {
                    nets[0].1.fire(transition).unwrap();
                }
            })
            .unwrap();
            let moves = net.transition_named("Move").unwrap();
            net.fire(moves).unwrap();
        });
        gate.arrivals(1);
        City {
            host,
            gate,
            returns,
            depot,
        }
    }

    fn state(&mut self, nested_id: Option<&str>) -> Value {
        let params = nested_id.map_or_else(|| json!({}), |id| json!({"nested_id": id}));
        let request = json!({"id": "q", "method": "get_state", "params": params});
        let lines = self.host.request(&request.to_string());
        let answer: Value = serde_json::from_str(&lines[0]).unwrap();
        assert!(answer["error"].is_null(), "{answer:#}");
        answer["result"].clone()
    }
}

/// Each place in `line` that carries `cancel_asked`, as the keys that lead to
/// it.
fn says_so(line: &Value) -> Vec<String> {
    fn look(value: &Value, at: &str, found: &mut Vec<String>) {
        match value {
            Value::Object(entries) => {
                if let Some(asked) = entries.get("cancel_asked") {
                    assert_eq!(asked, true, "present only as true");
                    found.push(at.to_owned());
                }
                for (key, each) in entries {
                    let dot = if at.is_empty() { "" } else { "." };
                    look(each, &format!("{at}{dot}{key}"), found);
                }
            }
            Value::Array(each) => each.iter().for_each(|each| look(each, at, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    look(line, "", &mut found);
    found.sort();
    found.dedup();
    found
}

#[test]
fn a_state_says_so_of_who_the_net_waits_for_and_names_no_try_that_will_not_come() {
    let mut city = City::new(false, "Tow", 1);
    let depot = city.depot.clone();
    for nested_id in [None, Some(depot.as_str())] {
        let state = city.state(nested_id);
        assert_eq!(says_so(&state), [""; 0]);
        assert_eq!(state["clock"]["next_due"], "1970-01-01T00:00:30.000Z");
    }
    city.host.change(Net::cancel_in_flight);
    let state = city.state(None);
    assert_eq!(says_so(&state), [""; 0], "`Move` has ended");
    assert!(state["clock"].get("next_due").is_none());
    let state = city.state(Some(&depot));
    assert!(state["clock"].get("next_due").is_none());
    assert_eq!(
        says_so(&state),
        [
            "marking.places.Bay.tokens.held_by",
            "transitions.Tow.between_tries",
            "transitions.Tow.between_tries.tokens.held_by",
            "waiting.holder",
        ]
    );
    assert_eq!(state["waiting"]["kind"], "held");
    assert_eq!(state["waiting"]["holder"]["transition"], "Tow");
    let tow = &state["transitions"]["Tow"]["between_tries"][0];
    assert_eq!(tow["next_try_at"], "1970-01-01T00:01:00.000Z");
    assert_eq!(tow["deadline_at"], "1970-01-01T00:00:30.000Z");
    let car = state["marking"]["places"]["Bay"]["tokens"][0]["nets"][0]["nested_id"].clone();
    let state = city.state(car.as_str());
    assert_eq!(state["held_by"].as_array().unwrap().len(), 1);
    assert!(says_so(&state).contains(&"held_by".to_owned()));
    city.gate.open();
}

/// Two firings reserved read one token. The call that ends both tells the
/// car's holders as each lets go: after the first, the second, its cancel
/// asked and not yet ended.
#[test]
fn a_held_line_says_so_of_a_firing_that_still_holds_the_net() {
    let mut city = City::new(true, "Hold", 2);
    let depot = city.depot.clone();
    city.host.change(Net::cancel_in_flight);
    let state = city.state(Some(&depot));
    assert_eq!(
        says_so(&state),
        [
            "marking.places.Bay.tokens.held_by",
            "transitions.Hold.reserved",
            "transitions.Hold.reserved.tokens.held_by",
            "waiting.holder",
        ]
    );
    // Neither waits for its launch: the car they hold is what is told.
    assert_eq!(state["waiting"]["kind"], "held");
    assert_eq!(state["waiting"]["holder"]["transition"], "Hold");
    city.gate.open();
    city.returns.recv_timeout(PATIENCE).expect("it returns");
    let (_, lines) = city.host.change(|net| net.catch_up_deep().unwrap());
    let holders: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter_map(|mut line| {
            while line["method"] == "nested" {
                line = line["params"]["event"].take();
            }
            (line["method"] == "held").then(|| line["params"]["held_by"].take())
        })
        .collect();
    let second = json!([{
        "firing": 2, "transition": "Hold", "nested_id": depot, "reserved": true,
        "cancel_asked": true,
    }]);
    // The van is let go of first, then the car by each `Hold`.
    assert_eq!(holders, [json!([]), second, json!([])]);
    assert_eq!(says_so(&city.state(Some(&depot))), [""; 0]);
}
