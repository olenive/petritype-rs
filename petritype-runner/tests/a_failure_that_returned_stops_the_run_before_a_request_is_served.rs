//! A firing of a running net whose function has returned, failing, lands
//! before a request that comes ahead of its wake is served, and the run
//! stops on it then (PROTOCOL.md §6.3): the request, of whatever method, is
//! served on a net that no longer runs, as after the wake, and a `start`
//! begins a run of its own rather than clear a failure not told. No test
//! sleeps or polls: `Mix` waits at a gate, and the clock is moved by hand.

use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, no_core_id};

/// Whose firing fails.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Whose {
    /// The run's own.
    TheRuns,
    /// One a `fire` launched beside the run, which finds nothing to fire.
    ARequests,
}

/// `Mix`, on a thread, which waits at `gate` and fails on its first job
/// alone.
fn shop(source: ManualTime, gate: Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(source));
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1, 2]);
    b.transition(
        "Mix",
        (TakeArc::new(jobs).named("job"),),
        (),
        move |job: Lent<u32>| {
            gate.pass();
            match *job {
                1 => Err(std::io::Error::other("the oven is cold")),
                _ => Ok(()),
            }
        },
    )
    .real_time_limit(Duration::from_secs(600));
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    next: u64,
}

impl H {
    /// A shop that runs, its first `Mix`, `whose` launch it was, returned
    /// and not yet landed.
    fn with_a_failure_returned(whose: Whose) -> H {
        let (gate, hand) = (Gate::new(), ManualTime::new(UNIX_EPOCH));
        let held = gate.clone();
        let entry = NetEntry::new("shop", move |_: &Params| shop(hand.clone(), held.clone()));
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            next: 0,
        };
        h.send("load", json!({"net": "shop", "threads": 4}));
        if whose == Whose::ARequests {
            h.send("fire", json!({"transition": "Mix"}));
        }
        h.send("start", json!({}));
        h.gate.arrivals(1);
        h.gate.let_one();
        h.wakes.take(1);
        h
    }

    /// The lines `input` makes, and each tick the owner then wants.
    fn give(&mut self, input: Input) -> Vec<Value> {
        let mut lines = Vec::new();
        let mut next = Some(input);
        while let Some(input) = next.take() {
            for outgoing in self.owner.handle(input) {
                if let Outgoing::Line(line) = outgoing {
                    no_core_id(&line);
                    lines.push(serde_json::from_str::<Value>(&line).unwrap());
                }
            }
            next = self.owner.wants_tick().then_some(Input::Tick);
        }
        lines
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.give(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }
}

/// `lines` without what differs from one owner to another: the instants a
/// real clock read, and how long a function took.
fn settled(lines: Vec<Value>) -> Vec<Value> {
    fn strip(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(strip),
            Value::Object(fields) => {
                fields.remove("duration_ms");
                fields.values_mut().for_each(strip);
            }
            _ => {}
        }
    }
    let mut lines = lines;
    lines.iter_mut().for_each(strip);
    lines
}

/// Every method that a loaded net serves, and one there is not.
fn requests() -> Vec<(&'static str, Value)> {
    vec![
        ("describe", json!({})),
        ("load", json!({"net": "shop", "threads": 4})),
        ("get_state", json!({})),
        ("get_place_tokens", json!({"place": "Jobs"})),
        ("get_token", json!({"token": "1"})),
        ("fire", json!({"transition": "Mix"})),
        ("fire", json!({})),
        ("step", json!({})),
        ("launch", json!({"firing": 1})),
        ("cancel", json!({"firing": 1})),
        ("start", json!({})),
        ("stop", json!({})),
        ("reset", json!({})),
        ("inject", json!({"place": "Jobs", "value": 3})),
        ("press", json!({"control": "none"})),
        ("switch_off", json!({"transition": "Mix"})),
        ("switch_on", json!({"transition": "Mix"})),
        ("set_param", json!({"param": "none", "value": 1})),
        ("get_log", json!({})),
        ("query", json!({"place": "Jobs"})),
        ("distinct", json!({"place": "Jobs", "path": ""})),
        ("set_filter", json!({"place": "Jobs"})),
        ("advance", json!({"by": 1})),
        ("set_clock_rate", json!({"rate": 1})),
        ("no_such_method", json!({})),
    ]
}

#[test]
fn a_request_of_any_method_is_served_once_the_run_has_stopped() {
    for whose in [Whose::TheRuns, Whose::ARequests] {
        for (method, params) in requests() {
            let case = format!("{whose:?}, {method} {params}");
            let mut woken = H::with_a_failure_returned(whose);
            let mut first = woken.give(Input::Returned);
            first.extend(woken.send(method, params.clone()));
            let mut asked = H::with_a_failure_returned(whose);
            let lines = asked.send(method, params);
            assert_eq!(settled(lines.clone()), settled(first), "{case}");

            let told: Vec<_> = lines
                .iter()
                .take(3)
                .map(|line| line["method"].as_str().unwrap_or("answer"))
                .collect();
            assert_eq!(told, ["failed", "enabled", "execution_stopped"], "{case}");
            assert_eq!(
                (
                    &lines[2]["params"]["reason"],
                    &lines[2]["params"]["message"]
                ),
                (&json!("transition_failed"), &json!("the oven is cold")),
                "{case}"
            );
            woken.gate.open();
            asked.gate.open();
        }
    }
}

/// What the run stopped on is told, and what the `start` begins is another
/// run, which goes on.
#[test]
fn a_start_begins_a_run_of_its_own_after_the_failure_is_told() {
    let mut h = H::with_a_failure_returned(Whose::TheRuns);
    h.gate.open();
    let lines = h.send("start", json!({}));
    let runs: Vec<_> = lines
        .iter()
        .filter_map(|line| {
            let told = match line.get("result") {
                Some(result) => result,
                None if line["method"] == "execution_stopped" => &line["params"],
                None => return None,
            };
            Some((told["running"].clone(), told["running_stamp"].clone()))
        })
        .collect();
    assert_eq!(
        runs,
        [(json!(false), json!(2)), (json!(true), json!(3))],
        "{lines:#?}"
    );
    let after = lines
        .iter()
        .skip_while(|line| line.get("id").is_none())
        .filter(|line| line["method"] == "launched");
    assert_eq!(after.count(), 1, "the new run fires: {lines:#?}");
}
