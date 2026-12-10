//! Priority on the wire: the topology's `priority`, a transition's `firable`
//! and the priority of its binding in the state, `firable` in each `enabled`
//! entry, a press of an outranked transition refused as `outranked`, and a
//! priority function that fails answered `net_function_failed`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::control::Control;
use petritype::{Lent, NetBuilder, Priority, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(1_791_020_102_413)
}

/// An owner over `ranks` or `broken-rank`, `High`'s body held at `gate`
/// until the test lets it go, and the returns of the bodies heard through
/// the owner's wake. Nothing is fed but what the test sends and the returns
/// it waits for.
struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    next: u64,
}

impl H {
    fn loaded() -> H {
        H::loading("ranks")
    }

    fn loading(net: &str) -> H {
        let gate = Gate::new();
        let held = gate.clone();
        let nets = vec![
            NetEntry::new("ranks", move |params: &Params| ranks(params, &held)),
            NetEntry::new("broken-rank", broken_rank),
        ];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            next: 0,
        };
        let lines = h.send("load", json!({"net": net, "threads": 4}));
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
        h
    }

    fn feed(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, now(), false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.feed(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    /// Lets the body held at the gate go, waits for its return, and feeds
    /// it: the lines of its landing.
    fn let_go(&mut self) -> Vec<Value> {
        self.wakes.forget();
        self.gate.open();
        self.wakes.take(1);
        self.feed(Input::Returned)
    }

    /// The loaded net's firing counts, as its progress gives them.
    fn counts(&mut self) -> Value {
        let lines = self.send("get_state", json!({}));
        lines[0]["result"]["progress"]["counts"].clone()
    }
}

/// `Low`, at 0, and `High`, at 2, each taking from a place of its own
/// holding one token, `Low` fired by the control `low`, `High`'s body
/// waiting at `gate`; and `Urgent`, ranked by its function `urgency`, with
/// nothing to take.
fn ranks(_: &Params, gate: &Gate) -> Result<petritype::Net, LoadError> {
    let mut b = NetBuilder::new();
    let lows = b.place::<u32>("Lows");
    let highs = b.place::<u32>("Highs");
    let calls = b.place::<u32>("Calls");
    b.seed(lows, [1]);
    b.seed(highs, [1]);
    let low = b
        .transition(
            "Low",
            (TakeArc::new(lows).named("low"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let gate = gate.clone();
    b.transition(
        "High",
        (TakeArc::new(highs).named("high"),),
        (),
        move |_: Lent<u32>| gate.pass(),
    )
    .priority(2.0);
    b.transition(
        "Urgent",
        (TakeArc::new(calls).named("call"),),
        (),
        |_: Lent<u32>| (),
    )
    .priority(Priority::function("urgency", ("call",), |call: &u32| {
        f64::from(*call)
    }));
    b.control(Control::fire("low", "Low", low));
    Ok(b.build()?)
}

#[test]
fn the_topology_carries_each_priority_and_the_state_tells_firable_and_the_binding_s_priority() {
    let mut h = H::loaded();
    let s = h.send("get_state", json!({}))[0]["result"].clone();
    let priorities: Vec<&Value> = s["topology"]["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["priority"])
        .collect();
    assert_eq!(priorities, [&json!(0.0), &json!(2.0), &json!("urgency")]);
    let t = &s["transitions"];
    assert_eq!(
        (&t["High"]["firable"], &t["High"]["priority"]),
        (&json!(true), &json!(2.0))
    );
    assert_eq!(
        (
            &t["Low"]["enabled"],
            &t["Low"]["firable"],
            &t["Low"]["priority"]
        ),
        (&json!(true), &json!(false), &json!(0.0)),
        "enabled, and held back"
    );
    assert_eq!(
        t["Low"]["outranked_by"],
        json!({"transition": "High", "priority": 2.0}),
        "what holds it back, as the refusal names it"
    );
    assert!(t["High"].get("outranked_by").is_none(), "{}", t["High"]);
    assert!(
        t["Urgent"].get("outranked_by").is_none(),
        "not enabled, so nothing outranks it: {}",
        t["Urgent"]
    );
    assert_eq!(t["Urgent"]["firable"], false);
    assert!(
        t["Urgent"].get("priority").is_none(),
        "no binding, no priority: {}",
        t["Urgent"]
    );
}

#[test]
fn a_press_of_an_outranked_transition_is_refused_as_outranked() {
    let mut h = H::loaded();
    let lines = h.send("press", json!({"control": "low"}));
    assert_eq!(lines.len(), 1, "the answer alone: {lines:?}");
    let error = &lines[0]["error"];
    assert_eq!(error["code"], "outranked", "{lines:?}");
    assert_eq!(
        error["message"],
        "a press of \"low\" is refused: transition \"Low\" is outranked: transition \"High\", \
         of priority 2, is firable; a priority holds the transitions of lower priority in its \
         net back"
    );
    assert_eq!(
        h.counts(),
        json!({"launched": 0, "landed": 0, "failed": 0}),
        "nothing launched"
    );
}

/// High, chosen, is held at its gate: its `enabled` says it has no more to
/// give, and Low, held back now by High's firing rather than by High, is
/// sent with what outranks it, its degree unchanged. Once High lands, Low
/// is sent firable, outranked by nothing.
#[test]
fn an_enabled_entry_tells_firable_and_is_sent_when_it_changes() {
    let mut h = H::loaded();
    let lines = h.send("fire", json!({}));
    let methods: Vec<&Value> = lines.iter().map(|line| &line["method"]).collect();
    assert_eq!(
        methods,
        [&json!("launched"), &json!("enabled"), &Value::Null],
        "answered at launch, the body held: {lines:#?}"
    );
    assert_eq!(lines[0]["params"]["transition"], "High");
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"High": {"enabling_degree": 0, "waiting_for_free_token": false, "firable": false,
                        "waiting_for_thread": false},
               "Low": {"enabling_degree": 1, "waiting_for_free_token": false, "firable": false,
                       "waiting_for_thread": false,
                       "outranked_by": {"transition": "High", "priority": 2.0, "firing": 1}}}),
        "High's one firing is in flight; Low is held back by that firing"
    );
    assert_eq!(
        lines[2]["result"]["firings"],
        json!([{"firing": 1, "transition": "High"}]),
        "no status: the body runs on"
    );

    let lines = h.let_go();
    let methods: Vec<&Value> = lines.iter().map(|line| &line["method"]).collect();
    assert_eq!(methods, [&json!("landed"), &json!("enabled")], "{lines:#?}");
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Low": {"enabling_degree": 1, "waiting_for_free_token": false, "firable": true,
                       "waiting_for_thread": false}}),
        "High has landed: Low is firable, its degree unchanged"
    );
}

/// `Broken`, at a function that panics, and `Plain`, at 0, each taking
/// from a place of its own holding one token.
fn broken_rank(_: &Params) -> Result<petritype::Net, LoadError> {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    b.seed(a, [1]);
    b.seed(c, [1]);
    b.transition(
        "Broken",
        (TakeArc::new(a).named("a"),),
        (),
        |_: Lent<u32>| (),
    )
    .priority(Priority::function("broken", ("a",), |_: &u32| -> f64 {
        panic!("no rank today")
    }));
    b.transition(
        "Plain",
        (TakeArc::new(c).named("c"),),
        (),
        |_: Lent<u32>| (),
    );
    Ok(b.build()?)
}

#[test]
fn a_priority_function_that_fails_is_left_out_of_the_state_and_holds_nothing_back() {
    let mut h = H::loading("broken-rank");
    let s = h.send("get_state", json!({}))[0]["result"].clone();
    let broken = &s["transitions"]["Broken"];
    assert_eq!(
        (&broken["enabled"], &broken["firable"]),
        (&json!(true), &json!(false))
    );
    assert!(broken.get("priority").is_none(), "{broken}");
    assert_eq!(broken["priority_failed"], true, "{broken}");
    assert!(broken.get("outranked_by").is_none(), "{broken}");
    let plain = &s["transitions"]["Plain"];
    assert_eq!(
        (&plain["firable"], &plain["priority"]),
        (&json!(true), &json!(0.0)),
        "nothing held back in this reading"
    );
    assert!(plain.get("priority_failed").is_none(), "{plain}");
    // A launch meets it: the net's choice and a step are answered
    // `net_function_failed`, and nothing fired.
    for (method, act) in [("fire", "a firing"), ("step", "a step")] {
        let lines = h.send(method, json!({}));
        assert_eq!(lines.len(), 1, "the answer alone: {lines:?}");
        let error = &lines[0]["error"];
        assert_eq!(error["code"], "net_function_failed", "{lines:?}");
        let message = error["message"].as_str().unwrap();
        assert!(
            message.starts_with(&format!("{act} met an error before any launch"))
                && message.contains("no rank today"),
            "{message}"
        );
    }
    assert_eq!(h.counts(), json!({"launched": 0, "landed": 0, "failed": 0}));
}
