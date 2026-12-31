//! Every request that reaches a call that can launch lands what has
//! returned in every net of the loaded tree before that call judges the
//! thread limit, its `landed` told before the request's own lines
//! (`firing.md` 2, PROTOCOL.md §6.3): a `fire`, named or not, a `step`, a
//! `launch` and a `cancel`, of the loaded net or of a net inside, and a
//! `start`.
//!
//! The result that holds the thread is back and the owner not yet told of
//! it, so that only the request lands it: its net inside has a
//! `wake_on_return` of its own, which is called before the owner's, and
//! which tells the test and then waits at a gate. Nothing sleeps or polls.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, PATIENCE, Wakes};

/// What a declined charge fails with.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// The loaded net: in the place `Tills`, a till whose `Charge`, of two
/// tries, declines its first call and holds its second at `gate`, its net
/// telling `returned` of each return and then waiting at `telling`, with the
/// owner's wake not yet called; and a till whose `Rest` waits for its
/// launch. Around them, `Other`, which runs at once, and `Approve`, which
/// waits for its launch. Every function runs on a thread, with one token.
fn tills(gate: &Gate, returned: &Sender<()>, telling: &Gate) -> Result<Net, LoadError> {
    let mut charging = NetBuilder::new();
    let orders = charging.place::<u32>("Orders");
    let paid = charging.place::<u32>("Paid");
    charging.seed(orders, [1]);
    let calls = std::sync::atomic::AtomicBool::new(false);
    let held = gate.clone();
    charging
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            move |order: Lent<u32>| {
                if calls.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    held.pass();
                    Ok((*order,))
                } else {
                    Err(Declined)
                }
            },
        )
        .tries(2);
    let mut charging = charging.build()?;
    let (tell, telling) = (returned.clone(), telling.clone());
    charging.wake_on_return(move || {
        let _ = tell.send(());
        telling.pass();
    });
    let mut resting = NetBuilder::new();
    let sofa = resting.place::<u32>("Sofa");
    let rested = resting.place::<u32>("Rested");
    resting.seed(sofa, [1]);
    resting
        .transition(
            "Rest",
            (TakeArc::new(sofa).named("guest"),),
            (rested.named("rested").passing_on("guest"),),
            |guest: Lent<u32>| (guest.pass_on(),),
        )
        .waits_for_launch();
    let resting = resting.build()?;
    let mut b = NetBuilder::new();
    let tills = b.place_nested::<Net>("Tills");
    let other_in = b.place::<u32>("OtherIn");
    let approve_in = b.place::<u32>("ApproveIn");
    let out = b.place::<u32>("Out");
    for place in [other_in, approve_in, out] {
        b.serializable(place);
    }
    b.seed(tills, [charging, resting]);
    b.seed(other_in, [2]);
    b.seed(approve_in, [3]);
    b.transition(
        "Other",
        (TakeArc::new(other_in).named("from"),),
        (out.named("to").passing_on("from"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.transition(
        "Approve",
        (TakeArc::new(approve_in).named("from"),),
        (out.named("to").passing_on("from"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .waits_for_launch();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// An owner loaded with [`tills`], with one thread, brought to where
/// `Charge`'s second try, in the first till, has returned and nobody has
/// landed it: the tree's one thread is its. The owner is told of that
/// return once `telling` opens.
struct Loaded {
    owner: Owner,
    /// The nested id of the till with `Rest`.
    resting: Value,
    next: u64,
}

impl Loaded {
    fn at_a_result_back(gate: &Gate, telling: &Gate) -> Loaded {
        let (returned, heard): (Sender<()>, Receiver<()>) = mpsc::channel();
        let (held, tells) = (gate.clone(), telling.clone());
        let mut owner = Owner::new(
            vec![NetEntry::new("tills", move |_| {
                tills(&held, &returned, &tells)
            })],
            Default::default(),
            Duration::from_secs(30),
        );
        let wakes = Wakes::of(&mut owner);
        let mut loaded = Loaded {
            owner,
            resting: Value::Null,
            next: 0,
        };
        let told = loaded.send(
            "load",
            json!({"net": "tills", "threads": 1,
                   "clock": {"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"}}),
        );
        assert_eq!(told.last().unwrap()["result"]["status"], "loaded");
        let told = loaded.send("fire", json!({"transition": "Approve"}));
        assert!(told.last().unwrap().get("result").is_some(), "{told:#?}");
        // The turn falls to the first till, whose `Charge` declines; then to
        // the second, whose `Rest` is reserved.
        loaded.send("fire", json!({}));
        heard
            .recv_timeout(PATIENCE)
            .expect("the first call's return");
        telling.let_one();
        wakes.take(1);
        let told = lines(loaded.owner.handle(Input::Tick));
        assert!(
            nested_methods(&told).contains(&"try_failed".to_owned()),
            "{told:#?}"
        );
        let told = loaded.send("fire", json!({}));
        assert!(
            nested_methods(&told).contains(&"reserved".to_owned()),
            "{told:#?}"
        );
        let advanced = loaded.send("advance", json!({}));
        assert!(advanced.last().unwrap().get("result").is_some());
        let woken = lines(loaded.owner.handle(Input::Tick));
        assert!(
            nested_methods(&woken).contains(&"try_launched".to_owned()),
            "{woken:#?}"
        );
        gate.open();
        heard
            .recv_timeout(PATIENCE)
            .expect("the second call's return");
        let state = loaded.send("get_state", json!({}));
        loaded.resting =
            state[0]["result"]["marking"]["places"]["Tills"]["tokens"][1]["nets"][0]["nested_id"]
                .clone();
        assert!(loaded.resting.is_string(), "{state:#?}");
        assert_eq!(
            state[0]["result"]["threads"]["in_use"],
            json!([[1, 1]]),
            "the try's call, returned and not landed: {state:#?}"
        );
        loaded
    }

    /// Handles request `method` with `params` alone, as one input: what it
    /// told, its answer last.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let told = lines(self.owner.handle(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        })));
        assert!(!self.owner.wants_tick());
        told
    }
}

fn lines(outgoing: Vec<Outgoing>) -> Vec<Value> {
    outgoing
        .into_iter()
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
            Outgoing::Exit => None,
        })
        .collect()
}

/// The methods of the `nested` lines of `lines`, as their events name them.
fn nested_methods(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .filter(|line| line["method"] == "nested")
        .map(|line| {
            line["params"]["event"]["method"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// The landings, launches and failures `lines` told, in order, each as
/// `"landed"`, `"launched"` or `"failed"`, those inside as `"nested
/// landed"` and so on.
fn ends_and_launches(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|line| match line["method"].as_str()? {
            "nested" => {
                let method = line["params"]["event"]["method"].as_str()?;
                matches!(method, "landed" | "launched" | "failed")
                    .then(|| format!("nested {method}"))
            }
            method @ ("landed" | "launched" | "failed") => Some(method.to_owned()),
            _ => None,
        })
        .collect()
}

/// With one thread, `Charge`'s call in the first till has returned and
/// nobody has landed it. Each request lands it, told first, and then does
/// what it does on the thread that gave back: `Other` or `Approve`
/// launched, `Approve` cancelled, or `Rest` launched, or cancelled, in the
/// second till.
#[test]
fn a_request_lands_a_result_anywhere_in_the_tree_before_it_judges_the_thread_limit() {
    let cases: [(&str, Value, &[&str]); 8] = [
        (
            "fire",
            json!({"transition": "Other"}),
            &["nested landed", "launched"],
        ),
        ("fire", json!({}), &["nested landed", "launched"]),
        ("step", json!({}), &["nested landed", "launched"]),
        (
            "launch",
            json!({"transition": "Approve"}),
            &["nested landed", "launched"],
        ),
        (
            "cancel",
            json!({"transition": "Approve"}),
            &["nested landed", "failed"],
        ),
        (
            "launch",
            json!({"transition": "Rest"}),
            &["nested landed", "nested launched"],
        ),
        (
            "cancel",
            json!({"transition": "Rest"}),
            &["nested landed", "nested failed"],
        ),
        ("start", json!({}), &["nested landed", "launched"]),
    ];
    for (method, mut params, expected) in cases {
        let (gate, telling) = (Gate::new(), Gate::new());
        let mut loaded = Loaded::at_a_result_back(&gate, &telling);
        if params.get("transition") == Some(&json!("Rest")) {
            params["nested_id"] = loaded.resting.clone();
        }
        let told = loaded.send(method, params.clone());
        let id = loaded.next.to_string();
        let answer = told
            .iter()
            .find(|line| line["id"] == id.as_str())
            .expect("an answer");
        assert!(
            answer.get("result").is_some(),
            "{method} {params}: answered {answer:#}"
        );
        let said = ends_and_launches(&told);
        assert_eq!(
            said.iter().take(expected.len()).collect::<Vec<_>>(),
            expected,
            "{method} {params}: {told:#?}"
        );
        telling.open();
    }
}
