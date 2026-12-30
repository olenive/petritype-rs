//! A firing in a net inside, on the wire: a `fire` that leaves the choice to
//! the net, and a `launch` addressed to a net inside, are answered at launch
//! unless they ask for `wait`; the runner answers other requests while the
//! function runs; and a started net waits for the firing it launched there
//! (`rules/firing.md` 2 and 4, `rules/nets-inside-nets.md` 22).
//!
//! The net is a scrapyard. Each test but the last is named as the Python
//! library's test of the same case is.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate::{Gate, Wakes, settle};

/// What `Remove radio` declares.
#[derive(Clone, Copy, PartialEq)]
enum Radio {
    Plain,
    WaitsForLaunch,
    /// Its first try fails, and the next is due a minute later.
    TriesTwice,
}

/// A yard with one car and `operators` operators. The car's net has `Remove
/// radio`, whose function waits at `gate` but on a try that fails, and `Drain
/// oil`, inline. `Crush` takes a car and an operator, who comes back; `Lunch`,
/// declared after it, takes an operator who does not.
fn scrapyard(gate: &Gate, radio: Radio, operators: u32) -> NetEntry {
    let gate = gate.clone();
    NetEntry::new("scrapyard", move |_: &Params| {
        let mut b = NetBuilder::new();
        b.exposed();
        let radios = b.place::<u32>("Radio");
        let oil = b.place::<u32>("Oil");
        b.seed(radios, [1]);
        b.seed(oil, [1]);
        let (held, calls) = (gate.clone(), AtomicU32::new(0));
        let mut remove = b.transition(
            "Remove radio",
            (TakeArc::new(radios).named("radio"),),
            (),
            move |_: Lent<u32>| {
                if radio == Radio::TriesTwice && calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Err(std::io::Error::other("the bolt is stuck"));
                }
                held.pass();
                Ok(())
            },
        );
        match radio {
            Radio::Plain => {}
            Radio::WaitsForLaunch => {
                remove.waits_for_launch();
            }
            Radio::TriesTwice => {
                let minute = Timing::after(Duration::from_secs(60));
                remove.tries(2).wait_between_tries(minute);
            }
        }
        let drain = (TakeArc::new(oil).named("oil"),);
        b.transition("Drain oil", drain, (), |_: Lent<u32>| {})
            .inline();
        let car = b.build()?;

        let mut b = NetBuilder::new();
        b.exposed();
        let cars = b.place_nested::<Net>("Cars");
        let free = b.place::<u32>("Operators");
        b.port(free);
        b.serializable(free);
        b.seed(cars, [car]);
        b.seed(free, 0..operators);
        b.transition(
            "Crush",
            (
                TakeArc::new(cars).named("car"),
                TakeArc::new(free).named("operator"),
            ),
            (free.named("free").passing_on("operator"),),
            |_: Lent<Net>, operator: Lent<u32>| (operator.pass_on(),),
        )
        .inline();
        let lunch = (TakeArc::new(free).named("operator"),);
        b.transition("Lunch", lunch, (), |_: Lent<u32>| {}).inline();
        Ok(b.build()?)
    })
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    /// The car's net, as the wire names it.
    car: Value,
    path: Value,
    next: u64,
}

impl H {
    fn loaded(radio: Radio, operators: u32) -> H {
        let gate = Gate::new();
        let nets = vec![scrapyard(&gate, radio, operators)];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            car: Value::Null,
            path: Value::Null,
            next: 0,
        };
        let clock = json!({"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"});
        h.result(
            "load",
            json!({"net": "scrapyard", "threads": 4, "clock": clock}),
        );
        let state = h.result("get_state", json!({}));
        let car = &state["marking"]["places"]["Cars"]["tokens"][0]["nets"][0];
        (h.car, h.path) = (car["nested_id"].clone(), car["path"].clone());
        h
    }

    fn input(&mut self, input: Input) -> Vec<Value> {
        let told = settle(&mut self.owner, &self.wakes, input, false);
        let lines = told.into_iter().filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
            Outgoing::Exit => None,
        });
        lines.collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    /// The result of a request that is answered at once.
    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        answer(&lines, self.next)
    }

    /// Lets the function at the gate return, and has the runner hear it.
    fn let_go(&mut self) -> Vec<Value> {
        self.gate.open();
        self.returned()
    }

    fn returned(&mut self) -> Vec<Value> {
        self.wakes.take(1);
        self.input(Input::Returned)
    }

    /// The firing `Remove radio`, 1 in the car's net, as an answer lists it
    /// while it has not ended.
    fn removing(&self) -> Value {
        json!({"firing": 1, "transition": "Remove radio",
               "path": self.path, "nested_id": self.car})
    }

    /// The same once it has landed.
    fn removed(&self) -> Value {
        let mut removed = self.removing();
        removed["status"] = json!("landed");
        removed["produced"] = json!([]);
        removed
    }

    /// The stamp of the loaded net, or of the net `at`.
    fn stamp(&mut self, at: Value) -> Value {
        self.result("get_state", at)["marking_stamp"].clone()
    }
}

/// The result that `lines` answer request `id` with.
fn answer(lines: &[Value], id: u64) -> Value {
    let id = id.to_string();
    let answer = lines.iter().find(|line| line["id"] == id.as_str());
    let answer = answer.unwrap_or_else(|| panic!("request {id} is answered: {lines:#?}"));
    assert!(answer.get("result").is_some(), "{answer}");
    answer["result"].clone()
}

/// Each moment of a firing that `lines` tell, a net inside's among them, and
/// each answer, in order.
fn story(lines: &[Value]) -> Vec<String> {
    let mut told = Vec::new();
    for line in lines {
        if let Some(id) = line["id"].as_str() {
            told.push(format!("answer {id}"));
        }
        let event = match line["method"].as_str() {
            Some("nested") => &line["params"]["event"],
            _ => line,
        };
        let method = event["method"].as_str().unwrap_or_default();
        if [
            "reserved",
            "launched",
            "try_launched",
            "try_failed",
            "landed",
        ]
        .contains(&method)
        {
            let name = event["params"]["transition"].as_str().expect("a name");
            told.push(format!("{name} {method}"));
        }
        if method == "execution_stopped" {
            told.push(method.to_owned());
        }
    }
    told
}

#[test]
fn a_fire_on_the_wire_that_launches_in_a_net_inside_is_answered_at_launch() {
    let mut h = H::loaded(Radio::Plain, 1);
    let lines = h.send("fire", json!({}));
    assert_eq!(story(&lines), ["Remove radio launched", "answer 3"]);
    let removing = h.removing();
    assert_eq!(
        answer(&lines, 3),
        json!({"firings": [removing], "marking_stamp": 0, "running": false, "running_stamp": 0})
    );
    h.gate.arrivals(1);
    assert_eq!(story(&h.let_go()), ["Remove radio landed"]);
}

#[test]
fn a_fire_on_the_wire_that_asks_for_wait_is_answered_when_the_firing_inside_has_ended() {
    let mut h = H::loaded(Radio::Plain, 1);
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(story(&lines), ["Remove radio launched"]);
    assert_eq!(story(&h.send("get_state", json!({}))), ["answer 4"]);
    let lines = h.let_go();
    assert_eq!(story(&lines), ["Remove radio landed", "answer 3"]);
    let removed = h.removed();
    assert_eq!(
        answer(&lines, 3),
        json!({"firings": [removed], "marking_stamp": 0, "running": false, "running_stamp": 0})
    );
}

#[test]
fn a_launch_on_the_wire_of_a_reservation_in_a_net_inside_is_answered_at_launch() {
    for wait in [false, true] {
        let mut h = H::loaded(Radio::WaitsForLaunch, 1);
        let removing = h.removing();
        // No answer waits for a reservation.
        let reserved = h.result("fire", json!({"wait": true}));
        assert_eq!(reserved["reserved"], json!([removing]));
        let (car, path) = (h.car.clone(), h.path.clone());
        let launch = json!({"firing": 1, "nested_id": car, "wait": wait});
        let mut lines = h.send("launch", launch);
        let answered = |firing: Value, stamp: Value| {
            json!({"firings": [firing], "marking_stamp": stamp, "running": false,
                   "running_stamp": 0, "path": path, "nested_id": car})
        };
        if wait {
            assert_eq!(story(&lines), ["Remove radio launched"]);
            lines = h.let_go();
            assert_eq!(story(&lines), ["Remove radio landed", "answer 4"]);
            let expected = answered(h.removed(), h.stamp(json!({"nested_id": car})));
            assert_eq!(answer(&lines, 4), expected);
        } else {
            assert_eq!(story(&lines), ["Remove radio launched", "answer 4"]);
            let expected = answered(removing, h.stamp(json!({"nested_id": car})));
            assert_eq!(answer(&lines, 4), expected);
            assert_eq!(story(&h.let_go()), ["Remove radio landed"]);
        }
    }
}

/// No request waits for a firing that an earlier request launched, so the
/// firing is read where it is in flight instead of waited for.
#[test]
fn a_runner_answers_requests_while_a_function_of_a_net_inside_runs() {
    let mut h = H::loaded(Radio::Plain, 1);
    h.result("fire", json!({}));
    h.gate.arrivals(1);
    let lunch = h.send("fire", json!({"transition": "Lunch", "wait": true}));
    assert_eq!(
        story(&lunch),
        ["Lunch launched", "Lunch landed", "answer 4"]
    );
    let car = h.car.clone();
    let in_flight = |h: &mut H| {
        let state = h.result("get_state", json!({"nested_id": car}));
        let firings = state["transitions"]["Remove radio"]["in_flight"].as_array();
        firings.map_or(0, Vec::len)
    };
    assert_eq!(in_flight(&mut h), 1);
    let crush = h.send("fire", json!({"transition": "Crush"}));
    assert!(crush[0].get("error").is_some(), "no operator: {crush:#?}");
    assert_eq!(story(&h.let_go()), ["Remove radio landed"]);
    assert_eq!(in_flight(&mut h), 0);
}

#[test]
fn a_started_net_waits_for_the_firing_it_launched_inside() {
    let mut h = H::loaded(Radio::Plain, 2);
    let lines = h.send("start", json!({}));
    assert_eq!(story(&lines), ["answer 3", "Remove radio launched"]);
    assert_eq!(story(&h.send("get_state", json!({}))), ["answer 4"]);
    assert_eq!(story(&h.input(Input::Tick)), Vec::<String>::new());
    assert_eq!(
        story(&h.let_go()),
        [
            "Remove radio landed",
            "Drain oil launched",
            "Drain oil landed",
            "Crush launched",
            "Crush landed",
            "Lunch launched",
            "Lunch landed",
            "Lunch launched",
            "Lunch landed",
            "execution_stopped",
        ]
    );
}

/// The run launched the firing, so a later try of it is the run's to wait for
/// too: an operator who comes meanwhile goes to no lunch until it has landed.
#[test]
fn a_started_net_waits_for_a_later_try_of_a_firing_it_launched_inside() {
    let mut h = H::loaded(Radio::TriesTwice, 0);
    let lines = h.send("start", json!({"until": "2027-01-15T08:01:00.000Z"}));
    assert_eq!(story(&lines), ["answer 3", "Remove radio launched"]);
    assert_eq!(
        story(&h.returned()),
        [
            "Remove radio try_failed",
            "Drain oil launched",
            "Drain oil landed",
            "Remove radio try_launched",
        ]
    );
    let lines = h.send("inject", json!({"place": "Operators", "token": 9}));
    assert_eq!(story(&lines), ["answer 4"]);
    assert_eq!(
        story(&h.let_go())[..3],
        ["Remove radio landed", "Crush launched", "Crush landed"]
    );
}
