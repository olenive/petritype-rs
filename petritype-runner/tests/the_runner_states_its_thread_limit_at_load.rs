//! The runner states `load`'s `threads` as the thread limit of the loaded
//! net's tree as it installs the net (`Net::set_thread_limit`), and again
//! at a `reset`: the limit is in force before anything launches, and every
//! request and wake that can launch is judged by it, stating none itself
//! (PROTOCOL.md §6.3, `rules/firing.md` 15).
//!
//! Loaded with one thread, each way of launching is shown the same way:
//! while one transition function runs on the thread, a state tells
//! `threads` as 1 with 1 in use, and a second function does not start until
//! the first has landed. The ways: `fire` naming a transition and naming
//! none, `step`, `launch`, in the loaded net and in a net inside it, a
//! press of a fire control and of a launch control, a run's turn, and the
//! tries due that a tick, a return fed back, a `cancel` and the told return
//! of an abandoned function launch. `advance` launches nothing.
//!
//! Transition functions wait at gates the test opens, and the clock stands
//! still. No test waits by time.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::control::Control;
use petritype::{Lent, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params, StatusCell};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

/// A clock that stands still.
const STILL: &str = "2030-01-01T00:00:00.000Z";

/// What a function on a thread that needs the gate shares with the test:
/// the gate, and how many calls have started.
#[derive(Clone, Default)]
struct Held {
    gate: Gate,
    started: Arc<AtomicUsize>,
}

impl Held {
    /// What a transition function calls: counted as started, then waits at
    /// the gate.
    fn pass(&self) {
        self.started.fetch_add(1, Ordering::SeqCst);
        self.gate.pass();
    }

    /// How many calls have started, once `calls` have come to the gate.
    fn started(&self, calls: usize) -> usize {
        self.gate.arrivals(calls);
        self.started.load(Ordering::SeqCst)
    }
}

/// `Work`, on a thread at the gate, up to three at once as far as its
/// auto-concurrency goes, and `Booked`, on a thread at the gate too, which
/// waits for its launch; a control fires the one and a control launches
/// the other. `booked` seeds `Booked`'s tokens and none of `Work`'s.
fn works(held: &Held, booked: bool) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let bookings = b.place::<u32>("Bookings");
    let out = b.place::<u32>("Out");
    b.seed(if booked { bookings } else { inbox }, [1, 2, 3]);
    let at_gate = held.clone();
    let work = b
        .transition(
            "Work",
            (TakeArc::new(inbox).named("x"),),
            (out.named("y"),),
            move |x: Lent<u32>| {
                at_gate.pass();
                (*x,)
            },
        )
        .auto_concurrency(3)
        .id();
    let at_gate = held.clone();
    let go = b
        .transition(
            "Booked",
            (TakeArc::new(bookings).named("x"),),
            (out.named("y"),),
            move |x: Lent<u32>| {
                at_gate.pass();
                (*x,)
            },
        )
        .auto_concurrency(3)
        .waits_for_launch()
        .id();
    b.control(Control::fire("work", "Work", work));
    b.control(Control::launch("go", "Go", go));
    Ok(b.build()?)
}

/// `Work` as in [`works`], with one token, beside a subnet `Annex` whose
/// `Booked` waits for its launch and holds at no gate.
fn annex(held: &Held) -> Result<Net, LoadError> {
    let mut inner = NetBuilder::new();
    let bookings = inner.place::<u32>("Bookings");
    let seen = inner.place::<u32>("Seen");
    inner.seed(bookings, [7]);
    inner
        .transition(
            "Booked",
            (TakeArc::new(bookings).named("x"),),
            (seen.named("y"),),
            |x: Lent<u32>| (*x,),
        )
        .waits_for_launch();
    let mut b = NetBuilder::new();
    b.subnet_place("Annex", inner.build()?);
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.serializable(inbox);
    b.port(inbox);
    let at_gate = held.clone();
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("x"),),
        (out.named("y"),),
        move |x: Lent<u32>| {
            at_gate.pass();
            (*x,)
        },
    );
    Ok(b.build()?)
}

/// The card was declined.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// A function on a thread that is declined the first time it is called,
/// then hands its order on.
fn declined_first() -> impl Fn(Lent<u32>) -> Result<(u32,), Declined> {
    let calls = Arc::new(Mutex::new(0));
    move |order: Lent<u32>| {
        let mut calls = calls.lock().unwrap();
        *calls += 1;
        if *calls == 1 {
            return Err(Declined);
        }
        Ok((*order,))
    }
}

/// `Work` and `Slow`, each on half a thread, `Work` at `held`, twice at
/// once as far as its auto-concurrency goes, and `Slow` at `slow` with a
/// net-time deadline five seconds after its launch; `Charge`, on a whole
/// thread, whose first call is declined and whose next try is due five
/// seconds after; and `Booked`, which waits for its launch.
fn kiln(held: &Held, slow: &Held) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let jobs = b.place::<u32>("Jobs");
    let orders = b.place::<u32>("Orders");
    let bookings = b.place::<u32>("Bookings");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    b.seed(jobs, [5]);
    b.seed(orders, [9]);
    b.seed(bookings, [7]);
    let at_gate = held.clone();
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("x"),),
        (out.named("y"),),
        move |x: Lent<u32>| {
            at_gate.pass();
            (*x,)
        },
    )
    .auto_concurrency(2)
    .per_thread(2);
    let at_gate = slow.clone();
    b.transition(
        "Slow",
        (TakeArc::new(jobs).named("x"),),
        (out.named("y"),),
        move |x: Lent<u32>| {
            at_gate.pass();
            (*x,)
        },
    )
    .per_thread(2)
    .net_time_deadline(Timing::after(Duration::from_secs(5)));
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (out.named("y"),),
        declined_first(),
    )
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(5)));
    b.transition(
        "Booked",
        (TakeArc::new(bookings).named("x"),),
        (out.named("y"),),
        |x: Lent<u32>| (*x,),
    )
    .waits_for_launch();
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    /// What `Work` and `Booked` wait at.
    held: Held,
    /// What `Slow` waits at.
    slow: Held,
    next: u64,
}

impl H {
    /// A runner that carries `works`, `two` (`works` with a thread limit
    /// of 2 stated by its factory), `booked` (`works` with `Booked`'s
    /// tokens), `annex` and `kiln`, none loaded.
    fn new() -> H {
        let (held, slow) = (Held::default(), Held::default());
        let entry = |name: &'static str, build: fn(&Held, &Held) -> Result<Net, LoadError>| {
            let (held, slow) = (held.clone(), slow.clone());
            NetEntry::new(name, move |_: &Params| build(&held, &slow))
        };
        let nets = vec![
            entry("works", |held, _| works(held, false)),
            entry("two", |held, _| {
                let mut net = works(held, false)?;
                net.set_thread_limit(NonZeroUsize::new(2).expect("not 0"));
                Ok(net)
            }),
            entry("booked", |held, _| works(held, true)),
            entry("annex", |held, _| annex(held)),
            entry("kiln", kiln),
        ];
        let mut owner = Owner::new(nets, StatusCell::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        H {
            owner,
            wakes,
            held,
            slow,
            next: 0,
        }
    }

    /// A runner with `net` loaded with one thread on a clock that stands
    /// still.
    fn loaded(net: &str) -> H {
        let mut h = H::new();
        h.load(net, Some(1));
        h
    }

    /// Loads `net` on a clock that stands still, stating `threads` where
    /// given.
    fn load(&mut self, net: &str, threads: Option<u64>) {
        let mut params = json!({"net": net, "clock": {"kind": "simulated", "start": STILL}});
        if let Some(threads) = threads {
            params["threads"] = json!(threads);
        }
        self.result("load", params);
    }

    /// What `input` makes the owner do, and, where `follow`, what follows
    /// while a firing is in flight.
    fn raw(&mut self, input: Input, follow: bool) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, follow)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    /// Every line the request causes, nothing in flight followed.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        self.raw(request, false)
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("result").is_some(), "{method}: {last}");
        last["result"].clone()
    }

    fn state(&mut self) -> Value {
        self.result("get_state", json!({}))
    }

    /// `threads` as a state tells it.
    fn threads(&mut self) -> Value {
        self.state()["threads"].clone()
    }

    /// Feeds the next return heard, and what follows it where `follow`.
    fn returned(&mut self, follow: bool) -> Vec<Value> {
        self.wakes.take(1);
        self.raw(Input::Returned, follow)
    }

    /// Lets one function held at `Work`'s gate through, and feeds its
    /// return.
    fn let_one(&mut self) -> Vec<Value> {
        self.wakes.all_taken();
        self.held.gate.let_one();
        self.returned(false)
    }
}

/// One thread, one call on a thread of its own in use.
fn one_in_use() -> Value {
    json!({"limit": 1, "in_use": [[1, 1]]})
}

/// One thread, so many calls at two to a thread in use.
fn halves(count: u64) -> Value {
    json!({"limit": 1, "in_use": [[2, count]]})
}

/// The firings `lines` tell as `method`.
fn told(lines: &[Value], method: &str) -> Vec<u64> {
    lines
        .iter()
        .filter(|line| line["method"] == method)
        .map(|line| line["params"]["firing"].as_u64().expect("a firing"))
        .collect()
}

/// The firings `lines` tell launched, a try's launch included.
fn launched(lines: &[Value]) -> Vec<u64> {
    lines
        .iter()
        .filter(|line| line["method"] == "launched" || line["method"] == "try_launched")
        .map(|line| line["params"]["firing"].as_u64().expect("a firing"))
        .collect()
}

/// Before any request launches, the tree's limit is the one `load` stated,
/// 16 where it stated none, and a state tells it; a `reset` states it on
/// the net it builds.
#[test]
fn the_limit_is_in_force_from_the_load_and_again_from_a_reset() {
    for threads in [Some(1), Some(3), None] {
        let mut h = H::new();
        h.load("works", threads);
        let told = json!({"limit": threads.unwrap_or(16), "in_use": []});
        assert_eq!(h.threads(), told, "{threads:?}: from the load");
        let reset = h.result("reset", json!({}));
        assert_eq!(reset["status"], "reset", "{reset}");
        assert_eq!(h.threads(), told, "{threads:?}: from the reset");
    }
}

/// A `load` that states no `threads` states no limit: the one the net's
/// factory stated stands, a state tells it, and a request that launches
/// is judged by it and states none. A `reset` builds the net again, with
/// the factory's limit. `load`'s `threads`, stated once the factory has
/// built the net, stands over the factory's.
#[test]
fn a_load_that_states_no_threads_leaves_the_limit_the_factory_stated() {
    let mut h = H::new();
    h.load("two", None);
    assert_eq!(h.threads(), json!({"limit": 2, "in_use": []}));
    for firing in [1, 2] {
        assert_eq!(
            launched(&h.send("fire", json!({"transition": "Work"}))),
            [firing]
        );
    }
    let lines = h.send("fire", json!({"transition": "Work"}));
    let error = &lines.last().unwrap()["error"];
    assert_eq!(error["code"], "waiting_for_thread", "{lines:#?}");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("2 of the thread limit of 2 is in use"),
        "{message}"
    );
    assert_eq!(h.threads(), json!({"limit": 2, "in_use": [[1, 2]]}));
    assert_eq!(h.held.started(2), 2, "no third function has started");
    h.held.gate.open();
    h.returned(false);
    h.returned(false);

    h.result("reset", json!({}));
    assert_eq!(h.threads(), json!({"limit": 2, "in_use": []}));
    h.load("two", Some(1));
    assert_eq!(h.threads(), json!({"limit": 1, "in_use": []}));
    h.result("reset", json!({}));
    assert_eq!(h.threads(), json!({"limit": 1, "in_use": []}));
}

/// Each way a request launches in the loaded net: the request, its
/// parameters, and whether the net is loaded with `Booked`'s tokens, each
/// reserved first.
const WAYS: [(&str, &str, &str, bool); 6] = [
    (
        "a fire naming a transition",
        "fire",
        r#"{"transition": "Work"}"#,
        false,
    ),
    ("a fire naming none", "fire", "{}", false),
    ("a step", "step", "{}", false),
    (
        "a press of a fire control",
        "press",
        r#"{"control": "work"}"#,
        false,
    ),
    ("a launch", "launch", r#"{"transition": "Booked"}"#, true),
    (
        "a press of a launch control",
        "press",
        r#"{"control": "go"}"#,
        true,
    ),
];

/// The request launches one firing, whose function runs on the one thread,
/// though three could launch but for the limit; asked again, it launches
/// nothing, and no second function starts; and once the first has landed
/// it launches the next.
#[test]
fn a_request_that_launches_is_judged_by_the_one_thread() {
    for (way, method, params, booked) in WAYS {
        let params: Value = serde_json::from_str(params).unwrap();
        let mut h = H::loaded(if booked { "booked" } else { "works" });
        if booked {
            for _ in 0..3 {
                h.result("fire", json!({"transition": "Booked"}));
            }
            assert_eq!(
                h.threads(),
                json!({"limit": 1, "in_use": []}),
                "{way}: a reservation takes no thread"
            );
        }

        let lines = h.send(method, params.clone());
        assert_eq!(launched(&lines), [1], "{way}: {lines:#?}");
        assert!(lines.last().unwrap().get("result").is_some(), "{way}");
        assert_eq!(h.threads(), one_in_use(), "{way}");

        let lines = h.send(method, params.clone());
        assert_eq!(launched(&lines), [0_u64; 0], "{way}: {lines:#?}");
        let answer = lines.last().unwrap();
        match answer.get("error") {
            Some(error) => {
                assert_eq!(error["code"], "waiting_for_thread", "{way}: {error}");
                let message = error["message"].as_str().unwrap();
                assert!(
                    message.contains("1 of the thread limit of 1 is in use"),
                    "{way}: {message}"
                );
            }
            None => assert_eq!(answer["result"]["firings"], json!([]), "{way}: {answer}"),
        }
        let state = h.state();
        assert_eq!(state["threads"], one_in_use(), "{way}");
        let name = if booked { "Booked" } else { "Work" };
        assert_eq!(
            state["transitions"][name]["in_flight"]
                .as_array()
                .unwrap()
                .len(),
            1,
            "{way}"
        );
        assert_eq!(
            h.held.started(1),
            1,
            "{way}: a second function cannot start while the first runs"
        );

        assert_eq!(told(&h.let_one(), "landed"), [1], "{way}");
        assert_eq!(h.threads(), json!({"limit": 1, "in_use": []}), "{way}");
        let lines = h.send(method, params);
        assert_eq!(launched(&lines), [2], "{way}: the thread is free");
        assert_eq!(h.threads(), one_in_use(), "{way}");
        assert_eq!(h.held.started(2), 2, "{way}");
        h.held.gate.open();
        h.returned(true);
    }
}

/// A launch in a net inside the loaded one is judged by the one thread of
/// the loaded tree: while `Work` runs on it in the loaded net, the launch
/// of `Booked`, reserved in the subnet, is refused for want of a thread,
/// and it launches once `Work` has landed. The thread is free again once the
/// function of `Booked` has returned too.
#[test]
fn a_launch_in_a_net_inside_is_judged_by_the_one_thread() {
    let mut h = H::loaded("annex");
    let subnet = h.state()["marking"]["places"]["Annex"]["subnet"].clone();
    let fired = h.result("fire", json!({}));
    assert_eq!(fired["reserved"][0]["transition"], "Booked", "{fired}");
    h.result("inject", json!({"place": "In", "token": 1}));
    assert_eq!(
        launched(&h.send("fire", json!({"transition": "Work"}))),
        [1]
    );

    let launch = json!({"firing": 1, "path": subnet["path"]});
    let lines = h.send("launch", launch.clone());
    assert_eq!(launched(&lines), [0_u64; 0], "{lines:#?}");
    let error = &lines.last().unwrap()["error"];
    assert_eq!(error["code"], "waiting_for_thread", "{error}");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("1 of the thread limit of 1 is in use"),
        "{message}"
    );
    assert_eq!(h.threads(), one_in_use());
    let inner = h.result("get_state", json!({"nested_id": subnet["nested_id"]}));
    assert_eq!(inner["threads"], one_in_use(), "the tree's, in every state");

    assert_eq!(told(&h.let_one(), "landed"), [1]);
    let answer = h.result("launch", launch);
    assert_eq!(answer["firings"][0]["transition"], "Booked", "{answer}");
    h.returned(false);
    assert_eq!(h.threads(), json!({"limit": 1, "in_use": []}));
}

/// `Work` holds the one thread, fired by name; the net is then started.
/// The run's turn launches nothing while that function runs, and its next
/// turn, once it has landed, launches one.
#[test]
fn a_run_s_turn_is_judged_by_the_one_thread() {
    let mut h = H::loaded("works");
    assert_eq!(
        launched(&h.send("fire", json!({"transition": "Work"}))),
        [1]
    );
    let lines = h.send("start", json!({}));
    assert!(lines.last().unwrap().get("result").is_some(), "{lines:#?}");
    assert_eq!(launched(&lines), [0_u64; 0], "the turn launched nothing");
    let state = h.state();
    assert_eq!(
        (&state["running"], &state["threads"]),
        (&json!(true), &one_in_use())
    );
    let work = &state["transitions"]["Work"];
    assert_eq!(work["waiting_for_thread"], true, "{work}");
    assert_eq!(work["in_flight"].as_array().unwrap().len(), 1, "{work}");
    assert_eq!(h.held.started(1), 1, "no second function has started");

    let lines = h.let_one();
    assert_eq!(told(&lines, "landed"), [1]);
    assert_eq!(launched(&lines), [2], "the next turn has the thread");
    assert_eq!(h.threads(), one_in_use());
    assert_eq!(h.held.started(2), 2);
    h.result("stop", json!({}));
    h.held.gate.open();
    h.returned(true);
}

/// `Charge` is between tries and two calls of `Work` have half the one
/// thread each. An `advance` to the try's instant launches nothing, and
/// neither does a tick: the try, which needs a whole thread, waits. One
/// `Work` returns, and its return fed back lands it and launches no try,
/// half the thread still in use; the try launches at the return that lands
/// the other.
#[test]
fn the_tries_a_tick_and_a_return_launch_are_judged_by_the_one_thread() {
    let mut h = H::loaded("kiln");
    assert_eq!(
        launched(&h.send("fire", json!({"transition": "Charge"}))),
        [1]
    );
    assert_eq!(told(&h.returned(false), "try_failed"), [1], "declined");
    for firing in [2, 3] {
        assert_eq!(
            launched(&h.send("fire", json!({"transition": "Work"}))),
            [firing]
        );
    }
    assert_eq!(h.threads(), halves(2));
    assert_eq!(h.held.started(2), 2);

    let lines = h.send("advance", json!({"by": 5}));
    assert!(lines.last().unwrap().get("result").is_some(), "{lines:#?}");
    assert_eq!(launched(&lines), [0_u64; 0], "an advance launches nothing");
    let lines = h.raw(Input::Tick, false);
    assert_eq!(
        launched(&lines),
        [0_u64; 0],
        "the try due waits for the thread"
    );
    let state = h.state();
    assert_eq!(state["threads"], halves(2));
    let charge = &state["transitions"]["Charge"];
    assert_eq!(
        charge["between_tries"].as_array().unwrap().len(),
        1,
        "{charge}"
    );

    let lines = h.let_one();
    let first = told(&lines, "landed");
    assert_eq!(first.len(), 1, "{lines:#?}");
    assert_eq!(
        launched(&lines),
        [0_u64; 0],
        "half a thread is free, and the try needs a whole one"
    );
    assert_eq!(h.threads(), halves(1));

    h.wakes.all_taken();
    h.held.gate.open();
    let lines = h.returned(true);
    assert_eq!(
        launched(&lines),
        [1],
        "the try launches once the thread is given back"
    );
    let other = if first == [2] { 3 } else { 2 };
    assert_eq!(told(&lines, "landed"), [other, 1]);
}

/// `Charge` is between tries, `Booked` reserved, and `Work` and `Slow`
/// have half the one thread each. Five seconds on, `Slow` is past its
/// deadline, its function abandoned, and the try is due. The told return
/// of `Slow`'s function gives half a thread back, which the try, needing a
/// whole one, does not fit: it launches neither then nor at the `cancel`
/// of `Booked`, and does at the return that lands `Work`.
#[test]
fn the_tries_a_told_return_and_a_cancel_launch_are_judged_by_the_one_thread() {
    let mut h = H::loaded("kiln");
    assert_eq!(
        launched(&h.send("fire", json!({"transition": "Charge"}))),
        [1]
    );
    assert_eq!(told(&h.returned(false), "try_failed"), [1], "declined");
    let booked = h.result("fire", json!({"transition": "Booked"}));
    assert_eq!(booked["reserved"][0]["firing"], 2, "{booked}");
    assert_eq!(
        launched(&h.send("fire", json!({"transition": "Work"}))),
        [3]
    );
    assert_eq!(
        launched(&h.send("fire", json!({"transition": "Slow"}))),
        [4]
    );
    assert_eq!(h.threads(), halves(2));
    assert_eq!((h.held.started(1), h.slow.started(1)), (1, 1));

    h.result("advance", json!({"by": 5}));
    let lines = h.raw(Input::Tick, false);
    let failed: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "failed")
        .map(|line| &line["params"])
        .collect();
    assert_eq!(failed.len(), 1, "{lines:#?}");
    assert_eq!(
        (&failed[0]["firing"], &failed[0]["kind"]),
        (&json!(4), &json!("deadline_passed"))
    );
    assert_eq!(
        launched(&lines),
        [0_u64; 0],
        "the try waits while Slow's function runs"
    );
    assert_eq!(h.threads(), halves(2), "abandoned, and still on its thread");

    h.wakes.all_taken();
    h.slow.gate.open();
    let lines = h.returned(false);
    assert_eq!(told(&lines, "function_returned"), [4], "{lines:#?}");
    assert_eq!(
        launched(&lines),
        [0_u64; 0],
        "half a thread is free, and the try needs a whole one"
    );
    assert_eq!(h.threads(), halves(1));

    let lines = h.send("cancel", json!({"transition": "Booked"}));
    assert!(lines.last().unwrap().get("result").is_some(), "{lines:#?}");
    assert_eq!(launched(&lines), [0_u64; 0], "nor does a cancel launch it");
    assert_eq!(h.threads(), halves(1));

    h.wakes.all_taken();
    h.held.gate.open();
    let lines = h.returned(true);
    assert_eq!(
        launched(&lines),
        [1],
        "the try launches once Work has landed"
    );
    assert_eq!(told(&lines, "landed"), [3, 1]);
}
