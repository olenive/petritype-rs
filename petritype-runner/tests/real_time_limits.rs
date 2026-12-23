//! The runner and the real-time limits (PROTOCOL.md §5.1, §6.3, §7.1): a
//! firing out of time fails `timed_out` once the earliest limit is up and a
//! tick lets the owner notice it; while its abandoned function runs, every
//! launch is refused `function_still_running`, in the net a `reset` builds
//! too; the function's return is told `function_returned`, then the
//! `enabled` its tokens being free brings; an inline transition function
//! runs where the owner's caller starts it; and a launch no thread can be
//! had for is refused `thread_unavailable`, taking nothing, which stops a
//! running net when the run meets it itself and not when a request sent
//! meanwhile does.
//!
//! A function that must still run when the test looks is held at a gate,
//! and a return is awaited through the owner's wake, so that no line
//! depends on which thread gets somewhere first: the kilns read real time
//! from a `ManualTime`, which the test moves past the limit only once the
//! function has come to the gate, and so has begun, and the function it
//! times out cannot return until the test opens the gate.

use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use petritype::control::Control;
use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

/// The real-time limit of `Dry` in `kiln`.
const LIMIT: Duration = Duration::from_millis(10);

/// The real-time limit of `Dry` in `patient-kiln`: longer than any test.
const PATIENT: Duration = Duration::from_secs(300);

/// `Rack -Dry-> Shelf`, whose transition function waits at `gate` and whose
/// real-time limit is `limit`, `pot` on the rack; `Clay -Pour-> Shelf`,
/// inline, which writes the name of the thread its function ran on into the
/// pot it pours; a control `pour` that fires `Pour`. Pots come in at
/// `Rack`, its port. `Dry` panics, once through the gate, for a pot whose
/// text begins with `"Cracked"`. Real time is read from `hand`.
fn kiln(limit: Duration, gate: &Gate, hand: &ManualTime, pot: &str) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let rack = b.place::<String>("Rack");
    let clay = b.place::<String>("Clay");
    let shelf = b.place::<String>("Shelf");
    for place in [rack, clay, shelf] {
        b.serializable(place);
    }
    b.port(rack);
    b.seed(rack, [pot.to_owned()]);
    b.seed(clay, ["Jug".to_owned()]);
    let gate = gate.clone();
    b.transition(
        "Dry",
        (TakeArc::new(rack).named("pot"),),
        (shelf.named("pot").passing_on("pot"),),
        move |pot: Lent<String>| {
            gate.pass();
            if pot.starts_with("Cracked") {
                panic!("{} broke as it cooled", *pot);
            }
            (pot.pass_on(),)
        },
    )
    .real_time_limit(limit);
    let pour = b
        .transition(
            "Pour",
            (TakeArc::new(clay).named("pot"),),
            (shelf.named("pot"),),
            |pot: Lent<String>| (thread::current().name().unwrap_or("").to_owned() + "/" + &pot,),
        )
        .inline()
        .id();
    b.control(Control::fire("pour", "Pour", pour));
    Ok(b.build()?)
}

/// No thread for a transition function.
fn no_thread(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    Err(std::io::Error::other("no threads here"))
}

/// `Clay -Pour-> Shelf`, inline and declared first, so chosen first, and
/// `Rack -Dry-> Shelf`, not inline; a control `dry` that fires `Dry`. `Clay`
/// is empty and its port; `Rack` holds a teapot. No thread can be had for a
/// transition function here.
fn studio(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let clay = b.place::<String>("Clay");
    let rack = b.place::<String>("Rack");
    let shelf = b.place::<String>("Shelf");
    for place in [clay, rack, shelf] {
        b.serializable(place);
    }
    b.port(clay);
    b.seed(rack, ["Teapot".to_owned()]);
    b.transition(
        "Pour",
        (TakeArc::new(clay).named("pot"),),
        (shelf.named("pot").passing_on("pot"),),
        |pot: Lent<String>| (pot.pass_on(),),
    )
    .inline();
    let dry = b
        .transition(
            "Dry",
            (TakeArc::new(rack).named("pot"),),
            (shelf.named("pot").passing_on("pot"),),
            |pot: Lent<String>| (pot.pass_on(),),
        )
        .id();
    b.control(Control::fire("dry", "Dry", dry));
    let mut net = b.build()?;
    net.set_thread_starter(no_thread);
    Ok(net)
}

/// A subnet place `Kiln` holding `Rack -Fire-> Shelf`, a vase on its rack,
/// where no thread can be had for a transition function.
fn annex(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let rack = b.place::<String>("Rack");
    let shelf = b.place::<String>("Shelf");
    b.seed(rack, ["Vase".to_owned()]);
    b.transition(
        "Fire",
        (TakeArc::new(rack).named("pot"),),
        (shelf.named("pot").passing_on("pot"),),
        |pot: Lent<String>| (pot.pass_on(),),
    );
    let mut kiln = b.build()?;
    kiln.set_thread_starter(no_thread);
    let mut b = NetBuilder::new();
    b.subnet_place("Kiln", kiln);
    Ok(b.build()?)
}

/// An owner over `kiln`, `patient-kiln`, `cracked-kiln` (a kiln whose pot
/// is cracked), `studio` or `annex`, the gate the
/// kilns' `Dry` waits at, and the returns of the functions heard through
/// the owner's wake, and the real time the kilns read. Each request is
/// followed while a firing is in flight unless `follow` is off, for a test
/// that holds a transition function at the gate for longer than its limit.
struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    hand: ManualTime,
    next: u64,
    follow: bool,
}

impl H {
    fn new() -> H {
        H::loading("kiln")
    }

    fn loading(net: &str) -> H {
        let gate = Gate::new();
        let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
        let (quick, patient) = ((gate.clone(), hand.clone()), (gate.clone(), hand.clone()));
        let cracked = (gate.clone(), hand.clone());
        let mut owner = Owner::new(
            vec![
                NetEntry::new("kiln", move |_: &Params| {
                    kiln(LIMIT, &quick.0, &quick.1, "Teapot")
                }),
                NetEntry::new("patient-kiln", move |_: &Params| {
                    kiln(PATIENT, &patient.0, &patient.1, "Teapot")
                }),
                NetEntry::new("cracked-kiln", move |_: &Params| {
                    kiln(LIMIT, &cracked.0, &cracked.1, "Cracked teapot")
                }),
                NetEntry::new("studio", studio),
                NetEntry::new("annex", annex),
            ],
            Default::default(),
            Duration::from_secs(30),
        );
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            hand,
            next: 0,
            follow: true,
        };
        let lines = h.send("load", json!({"net": net, "threads": 4}));
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
        h
    }

    /// Every line `input` causes, and, while `follow` is on, those that
    /// follow while a firing is in flight: each transition function's
    /// return as the wake tells it, or, once the earliest limit is up and
    /// no return has come, a tick; and the ticks a running net asks for.
    fn feed(&mut self, input: Input) -> Vec<Value> {
        lines(settle(&mut self.owner, &self.wakes, input, self.follow))
    }

    /// Every line `input` causes, and nothing more: no tick a running net
    /// asks for is fed.
    fn handle(&mut self, input: Input) -> Vec<Value> {
        lines(self.owner.handle(input))
    }

    fn request(&mut self, method: &str, params: Value) -> Input {
        self.next += 1;
        Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        })
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        let request = self.request(method, params);
        self.feed(request)
    }

    /// Waits for `Dry`'s transition function to come to the gate, so that
    /// it has begun, moves real time on to `Dry`'s limit in `kiln`, and
    /// feeds the tick that fails its firing.
    fn time_out(&mut self) -> Vec<Value> {
        self.gate.arrivals(1);
        self.hand.move_on(LIMIT);
        self.feed(Input::Tick)
    }

    /// Opens the gate, waits for the one transition function held there to
    /// return, and feeds its return.
    fn let_go(&mut self) -> Vec<Value> {
        self.wakes.all_taken();
        self.gate.open();
        self.wakes.take(1);
        self.feed(Input::Returned)
    }

    /// The code of the error `method` is answered with, the one line it
    /// causes.
    fn error(&mut self, method: &str, params: Value) -> String {
        let lines = self.send(method, params);
        assert_eq!(lines.len(), 1, "{lines:#?}");
        lines[0]["error"]["code"].as_str().unwrap().to_owned()
    }

    fn state(&mut self) -> Value {
        let lines = self.send("get_state", json!({}));
        lines[0]["result"].clone()
    }

    /// The methods of `lines`, a response as `"result"` or its error code.
    fn methods(lines: &[Value]) -> Vec<String> {
        lines
            .iter()
            .map(|line| match line.get("method") {
                Some(method) => method.as_str().unwrap().to_owned(),
                None if line.get("error").is_some() => {
                    line["error"]["code"].as_str().unwrap().to_owned()
                }
                None => "result".to_owned(),
            })
            .collect()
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

/// An `enabled` entry in a net with no priorities, where firable is enabled.
fn degree(enabling_degree: u32, waiting_for_free_token: bool) -> Value {
    json!({"enabling_degree": enabling_degree, "waiting_for_free_token": waiting_for_free_token,
           "firable": enabling_degree > 0 || waiting_for_free_token, "waiting_for_thread": false})
}

#[test]
fn a_firing_out_of_time_fails_and_its_function_keeps_the_net_until_it_returns() {
    let mut h = H::new();
    assert_eq!(h.owner.wake_in(), None, "nothing in flight");
    let request = h.request("fire", json!({"wait": true}));
    let lines = h.handle(request);
    assert_eq!(
        H::methods(&lines),
        ["launched", "enabled"],
        "Dry is declared first; the answer waits for it to end"
    );
    assert_eq!(lines[0]["params"]["transition"], "Dry");
    let wake = h.owner.wake_in().expect("a firing in flight");
    assert!(wake <= LIMIT, "{wake:?}");

    // The transition function begins and is held, real time passes the
    // limit, and the tick that follows fails the firing, which answers the
    // `fire`.
    let lines = h.time_out();
    assert_eq!(H::methods(&lines), ["failed", "enabled", "result"]);
    assert_eq!(lines[0]["params"]["kind"], "timed_out");
    assert_eq!(
        lines[0]["params"]["abandoned"], true,
        "its function runs on"
    );
    assert_eq!(lines[0]["params"]["put_back"][0]["place"], "Rack");
    let teapot = lines[0]["params"]["put_back"][0]["id"].clone();
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Dry": degree(0, true)}),
        "the teapot is back, and still in the hands of the function abandoned"
    );
    assert_eq!(
        lines[1]["params"].get("threads"),
        None,
        "the function abandoned keeps its thread until its return is told"
    );
    let fired = &lines[2]["result"]["firings"][0];
    assert_eq!(
        (&fired["transition"], &fired["status"], &fired["kind"]),
        (&json!("Dry"), &json!("failed"), &json!("timed_out"))
    );
    assert_eq!(h.owner.wake_in(), None, "nothing in flight");
    assert!(
        h.owner.functions_running(),
        "the function abandoned runs on"
    );

    let state = h.state();
    assert_ne!(state["threads"]["in_use"], json!([]), "{state:#}");
    let mut abandoned = state["abandoned"].clone();
    assert!(abandoned[0]["launched_at"].is_string(), "{abandoned}");
    abandoned[0]["launched_at"] = json!("<time>");
    assert_eq!(
        abandoned,
        json!([{"firing": 1, "transition": "Dry", "kind": "timed_out", "launched_at": "<time>"}])
    );
    let rack = &state["marking"]["places"]["Rack"]["tokens"];
    let held = rack
        .as_array()
        .unwrap()
        .iter()
        .find(|token| token["id"] == teapot)
        .expect("the teapot is back");
    assert_eq!(
        held["held_by"],
        json!([{"firing": 1, "transition": "Dry"}]),
        "put back, and held by the function until it returns"
    );
    assert_eq!(h.error("fire", json!({})), "function_still_running");
    assert_eq!(
        h.error("fire", json!({"transition": "Pour"})),
        "function_still_running"
    );
    assert_eq!(h.error("step", json!({})), "function_still_running");
    assert_eq!(h.error("start", json!({})), "function_still_running");
    assert_eq!(
        h.error("press", json!({"control": "pour"})),
        "function_still_running"
    );
    // Reads work, and so does putting a pot in.
    let lines = h.send("inject", json!({"place": "Rack", "token": "Vase"}));
    assert_eq!(H::methods(&lines).last().unwrap(), "result");

    // A reset builds the net anew, and keeps the refusal: the abandoned
    // firing is of the generation before, and says so.
    let lines = h.send("reset", json!({}));
    assert_eq!(lines.last().unwrap()["result"]["status"], "reset");
    assert_eq!(h.error("fire", json!({})), "function_still_running");
    let mut abandoned = h.state()["abandoned"].clone();
    abandoned[0]["launched_at"] = json!("<time>");
    assert_eq!(
        abandoned,
        json!([{"firing": 1, "transition": "Dry", "generation": 1, "kind": "timed_out",
                "launched_at": "<time>"}])
    );

    // The function comes home: its result goes nowhere, its return is
    // told, and its share of a thread is free.
    let lines = h.let_go();
    assert_eq!(
        H::methods(&lines),
        ["function_returned", "enabled"],
        "{lines:#?}"
    );
    assert_eq!(lines[1]["params"]["threads"]["in_use"], json!([]));
    assert_eq!(
        (
            &lines[0]["params"]["firing"],
            &lines[0]["params"]["transition"],
            &lines[0]["params"]["generation"]
        ),
        (&json!(1), &json!("Dry"), &json!(1))
    );
    assert!(!h.owner.functions_running());
    assert_eq!(h.state()["abandoned"], json!([]));
    let lines = h.send("press", json!({"control": "pour"}));
    assert_eq!(
        lines.last().unwrap()["result"]["status"],
        "pressed",
        "{lines:#?}"
    );
}

/// An abandoned function's return is told by the owner's wake, never found
/// by looking: no wake is asked for while it runs, and the tokens it was
/// handed are in use until it returns.
#[test]
fn an_abandoned_function_s_return_is_told_and_frees_its_tokens() {
    let mut h = H::new();
    h.follow = false;
    let mut lines = h.send("fire", json!({"transition": "Dry"}));
    h.follow = true;
    lines.extend(h.time_out());
    assert_eq!(
        H::methods(&lines),
        ["launched", "enabled", "result", "failed", "enabled"],
        "answered at launch, failed once its time is up: {lines:#?}"
    );
    assert_eq!(lines[3]["params"]["kind"], "timed_out");
    assert_eq!(
        lines[4]["params"]["transitions"],
        json!({"Dry": degree(0, true)}),
        "the teapot is back, and still in the hands of the function abandoned"
    );
    assert_eq!(h.owner.wake_in(), None, "no limit to wait for");
    assert!(
        h.owner.functions_running(),
        "the function abandoned runs on"
    );
    let state = h.state();
    assert_eq!(state["transitions"]["Dry"]["waiting_for_free_token"], true);

    let lines = h.let_go();
    assert_eq!(H::methods(&lines), ["function_returned", "enabled"]);
    assert_eq!(
        lines[0]["params"],
        json!({"firing": 1, "transition": "Dry", "marking_stamp": lines[0]["params"]["marking_stamp"],
               "running": false, "running_stamp": 0}),
        "a firing of this generation: no generation"
    );
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Dry": degree(1, false)}),
        "the teapot is free once the function has returned"
    );
    assert_eq!(h.owner.wake_in(), None);
    assert!(!h.owner.functions_running());
}

/// An abandoned function that panics once abandoned: its return is told
/// with the panic as `error`, worded as a `failed`'s, and frees its tokens
/// as any return does.
#[test]
fn an_abandoned_function_s_panic_is_told_with_its_return() {
    let mut h = H::loading("cracked-kiln");
    h.follow = false;
    let mut lines = h.send("fire", json!({"transition": "Dry"}));
    h.follow = true;
    lines.extend(h.time_out());
    assert_eq!(
        H::methods(&lines),
        ["launched", "enabled", "result", "failed", "enabled"]
    );
    assert_eq!(lines[3]["params"]["kind"], "timed_out");
    let lines = h.let_go();
    assert_eq!(H::methods(&lines), ["function_returned", "enabled"]);
    assert_eq!(
        lines[0]["params"],
        json!({"firing": 1, "transition": "Dry",
               "error": "panicked: Cracked teapot broke as it cooled",
               "marking_stamp": lines[0]["params"]["marking_stamp"], "running": false, "running_stamp": 0})
    );
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Dry": degree(1, false)}),
        "the pot is free once the function has returned"
    );
    assert!(!h.owner.functions_running());
}

/// A tick before a firing's time is up changes nothing, and the firing
/// lands when its transition function returns.
#[test]
fn a_tick_before_the_limit_changes_nothing() {
    let mut h = H::loading("patient-kiln");
    h.follow = false;
    let lines = h.send("fire", json!({"transition": "Dry"}));
    assert_eq!(H::methods(&lines), ["launched", "enabled", "result"]);
    let wake = h.owner.wake_in().expect("a firing in flight");
    assert!(wake > LIMIT && wake <= PATIENT, "{wake:?}");
    assert_eq!(h.handle(Input::Tick), Vec::<Value>::new());
    assert_eq!(h.state()["transitions"]["Dry"]["in_flight"][0]["firing"], 1);

    let lines = h.let_go();
    assert_eq!(H::methods(&lines), ["landed", "enabled"], "{lines:#?}");
    assert_eq!(h.owner.wake_in(), None);
}

#[test]
fn an_inline_transition_function_runs_where_the_owner_s_caller_starts_it() {
    let mut h = H::new();
    let state = h.state();
    let transitions = &state["topology"]["transitions"];
    assert_eq!(transitions[0]["runs"], "thread");
    assert_eq!(transitions[0]["real_time_limit"], 0.01);
    assert_eq!(transitions[1]["runs"], "inline");
    assert_eq!(transitions[1]["real_time_limit"], 300.0);

    let lines = h.send("press", json!({"control": "pour"}));
    assert_eq!(
        H::methods(&lines),
        ["launched", "landed", "enabled", "result"],
        "an inline function lands before the answer: {lines:#?}"
    );
    let answer = &lines[3]["result"];
    assert_eq!(answer["status"], "pressed");
    assert_eq!(answer["firings"][0]["status"], "landed");
    let shelf = h.send("get_place_tokens", json!({"place": "Shelf"}));
    let here = thread::current().name().unwrap_or("").to_owned();
    let label = shelf[0]["result"]["tokens"][0]["label"].as_str().unwrap();
    assert!(
        label.contains(&format!("{here}/Jug")),
        "the press's inline function ran on the owner's thread: {label}"
    );
}

/// Where no thread can be had for a transition function, a step, the net's
/// choice, a named `fire` and a press that fires are refused
/// `thread_unavailable` before anything is taken: nothing is told but the
/// answer, the state is as it was, and no firing id is spent.
#[test]
fn without_a_thread_a_launch_is_refused_and_takes_nothing() {
    let mut h = H::loading("studio");
    // All of it but the real clock's reading, which moves by itself.
    let state = |h: &mut H| {
        let mut state = h.state();
        state.as_object_mut().expect("a state").remove("clock");
        state
    };
    let before = state(&mut h);
    for (method, params) in [
        ("step", json!({})),
        ("fire", json!({})),
        ("fire", json!({"transition": "Dry"})),
        ("press", json!({"control": "dry"})),
    ] {
        let lines = h.send(method, params);
        assert_eq!(H::methods(&lines), ["thread_unavailable"], "{method}");
        let message = lines[0]["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("\"Dry\"") && message.contains("no threads here"),
            "{message}"
        );
    }
    assert_eq!(
        state(&mut h),
        before,
        "the marking, the counts and the stamp as they were"
    );

    // The first firing that launches is the first: no id was spent.
    h.send("inject", json!({"place": "Clay", "token": "Jug"}));
    let lines = h.send("fire", json!({}));
    assert_eq!(
        H::methods(&lines),
        ["launched", "landed", "enabled", "result"]
    );
    assert_eq!(lines[0]["params"]["transition"], "Pour");
    assert_eq!(lines[0]["params"]["firing"], 1);
}

/// A running net stops when its own launch is refused for want of a
/// thread, and not when a request sent meanwhile is: a refusal changes
/// nothing.
#[test]
fn without_a_thread_a_running_net_stops_on_its_own_refusal_alone() {
    let mut h = H::loading("studio");
    let lines = h.send("start", json!({}));
    assert_eq!(H::methods(&lines), ["result", "execution_stopped"]);
    let message = lines[1]["params"]["message"].as_str().unwrap();
    assert!(
        message.contains("\"Dry\"") && message.contains("no threads here"),
        "{message}"
    );
    assert_eq!(
        lines[1]["params"],
        json!({
            "reason": "transition_failed",
            "error_type": "error",
            "message": message,
            "marking_stamp": lines[0]["result"]["marking_stamp"],
            "running": false, "running_stamp": 2,
        })
    );

    // Two pots to pour: the run pours one, inline, and asks for a tick to
    // go on. A press of `dry` sent before that tick is refused, and the run
    // goes on: the input that brings the press lets it take its next turn,
    // the second pot. Its own turn after that meets the refusal itself, and
    // stops it.
    h.send("inject", json!({"place": "Clay", "token": "Jug"}));
    h.send("inject", json!({"place": "Clay", "token": "Cup"}));
    let request = h.request("start", json!({}));
    let lines = h.handle(request);
    assert_eq!(
        H::methods(&lines),
        ["result", "launched", "landed"],
        "Pour can fire again: no entry changed"
    );
    assert!(h.owner.wants_tick(), "the run asks to go on");
    let request = h.request("press", json!({"control": "dry"}));
    let lines = h.handle(request);
    assert_eq!(
        H::methods(&lines),
        ["thread_unavailable", "launched", "landed", "enabled"],
        "refused, and the run pours the second pot"
    );
    assert_eq!(lines[1]["params"]["transition"], "Pour");
    assert!(h.owner.wants_tick(), "the run goes on");
    let lines = h.handle(Input::Tick);
    assert_eq!(H::methods(&lines), ["execution_stopped"]);
    let stopped = &lines[0]["params"];
    assert_eq!(stopped["reason"], "transition_failed");
    let message = stopped["message"].as_str().unwrap();
    assert!(
        message.starts_with("the run's next firing is refused")
            && message.contains("no threads here"),
        "{message}"
    );
    assert_eq!(h.state()["running"], false);
}

/// No thread for a transition function inside: the net's choice, which
/// falls to the net inside, is refused `thread_unavailable`, nothing told,
/// and a running net stops, as for its own launch. A step, of the loaded
/// net's own transitions alone, launches nothing.
#[test]
fn without_a_thread_inside_the_net_s_choice_is_refused_and_a_run_stops() {
    let mut h = H::loading("annex");
    let lines = h.send("fire", json!({}));
    assert_eq!(H::methods(&lines), ["thread_unavailable"]);
    let refused = lines[0]["error"]["message"].as_str().unwrap().to_owned();
    assert!(refused.contains("\"Fire\""), "{refused}");
    let lines = h.send("step", json!({}));
    assert_eq!(H::methods(&lines), ["result"]);
    assert_eq!(lines[0]["result"]["firings"], json!([]));
    let lines = h.send("start", json!({}));
    assert_eq!(H::methods(&lines), ["result", "execution_stopped"]);
    assert_eq!(lines[1]["params"]["error_type"], "error");
    let stopped = lines[1]["params"]["message"].as_str().unwrap();
    assert!(
        stopped.contains("\"Fire\"") && stopped.contains("no threads here"),
        "{stopped}"
    );
}

/// A net whose place `Desk`, inner-first, holds a kiln, its `Dry` held at
/// `gate` and of the real-time limit [`LIMIT`], and whose own `Other`
/// takes the one token of `OtherIn` at once: each on a thread, real time
/// read from `hand`.
fn office(gate: &Gate, hand: &ManualTime) -> Result<Net, LoadError> {
    let mut kiln = NetBuilder::new();
    let rack = kiln.place::<String>("Rack");
    let shelf = kiln.place::<String>("Shelf");
    kiln.seed(rack, ["Teapot".to_owned()]);
    let gate = gate.clone();
    kiln.transition(
        "Dry",
        (TakeArc::new(rack).named("pot"),),
        (shelf.named("pot").passing_on("pot"),),
        move |pot: Lent<String>| {
            gate.pass();
            (pot.pass_on(),)
        },
    )
    .real_time_limit(LIMIT);
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let desk = b.place_nested::<Net>("Desk");
    let other_in = b.place::<u32>("OtherIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [kiln.build()?]);
    b.seed(other_in, [1]);
    b.transition(
        "Other",
        (TakeArc::new(other_in).named("job"),),
        (out.named("done"),),
        |job: Lent<u32>| (*job,),
    );
    Ok(b.build()?)
}

/// The runner's wake tells the return of a function abandoned in a net
/// inside, whose only work it is, and frees its share of the thread limit.
/// Loaded with one thread, an unnamed `fire` runs `Dry` in the net at
/// `Desk` within the request, past its real-time limit, so that it fails
/// and its function runs on, holding the thread. Once the function
/// returns, the wake its return brings tells `function_returned` there,
/// with nothing in use, and `Other` launches.
#[test]
fn the_wake_tells_the_return_of_a_function_abandoned_inside() {
    let gate = Gate::new();
    let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
    let (held, read) = (gate.clone(), hand.clone());
    let mut owner = Owner::new(
        vec![NetEntry::new("office", move |_: &Params| {
            office(&held, &read)
        })],
        Default::default(),
        Duration::from_secs(30),
    );
    let wakes = Wakes::of(&mut owner);
    let mut next = 0;
    let mut send = |owner: &mut Owner, method: &str, params: Value| {
        next += 1;
        lines(owner.handle(Input::Request(Request {
            id: next.to_string(),
            method: method.into(),
            params,
        })))
    };
    let loaded = send(&mut owner, "load", json!({"net": "office", "threads": 1}));
    assert_eq!(loaded.last().unwrap()["result"]["status"], "loaded");

    // Real time passes the limit once `Dry`'s function has begun, while the
    // fire runs it within the request.
    let (arrived, moved) = (gate.clone(), hand.clone());
    let timer = thread::spawn(move || {
        arrived.arrivals(1);
        moved.move_on(LIMIT);
    });
    let fired = send(&mut owner, "fire", json!({}));
    timer.join().unwrap();
    let failed = fired
        .iter()
        .find(|line| line["method"] == "nested" && line["params"]["event"]["method"] == "failed")
        .unwrap_or_else(|| panic!("Dry failed inside: {fired:#?}"));
    assert_eq!(failed["params"]["event"]["params"]["kind"], "timed_out");
    assert_eq!(failed["params"]["event"]["params"]["abandoned"], true);
    let refused = send(&mut owner, "fire", json!({"transition": "Other"}));
    assert_eq!(
        refused[0]["error"]["code"], "function_still_running",
        "{refused:#?}"
    );

    wakes.all_taken();
    gate.open();
    wakes.take(1);
    let woken = lines(owner.handle(Input::Returned));
    assert!(
        woken.iter().any(|line| line["method"] == "nested"
            && line["params"]["event"]["method"] == "function_returned"),
        "the wake tells the return inside: {woken:#?}"
    );
    let state = send(&mut owner, "get_state", json!({}));
    assert_eq!(
        state[0]["result"]["threads"]["in_use"],
        json!([]),
        "{state:#?}"
    );
    let launched = send(&mut owner, "fire", json!({"transition": "Other"}));
    assert_eq!(
        launched[0]["method"], "launched",
        "Other launches on the thread the return freed: {launched:#?}"
    );
}

/// What [`drying_office`]'s try in flight inside runs into, and where.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drying {
    /// Its real-time limit, [`LIMIT`], in the net at `Desk`, inner-first,
    /// on a net clock that stands still.
    Limit,
    /// The same, in the net at `Shelf`, a passive place.
    Passive,
    /// Its net-time deadline, five seconds after its first launch, in the
    /// net at `Desk`, on a net clock that moves with real time; its
    /// real-time limit is [`PATIENT`].
    Deadline,
}

/// The real time between `Dry`'s first launch and its net-time deadline
/// with [`Drying::Deadline`].
const DRYING_BY: Duration = Duration::from_secs(5);

/// A net whose place `Desk` holds a kiln: its `Dry`, of 2 tries, declines
/// its first call and waits at `gate` in its second, limited as `drying`
/// says, real time read from `hand`, which a `load` that names a clock
/// keeps. With [`Drying::Passive`], `Dry` waits for its launch; `Shelve`,
/// once launched, passes the kiln on to `Shelf`, passive.
fn drying_office(gate: &Gate, hand: &ManualTime, drying: Drying) -> Result<Net, LoadError> {
    let mut kiln = NetBuilder::new();
    let rack = kiln.place::<String>("Rack");
    let kept = kiln.place::<String>("Kept");
    kiln.seed(rack, ["Teapot".to_owned()]);
    let gate = gate.clone();
    let calls = std::sync::atomic::AtomicBool::new(false);
    let mut dry = kiln.transition(
        "Dry",
        (TakeArc::new(rack).named("pot"),),
        (kept.named("pot").passing_on("pot"),),
        move |pot: Lent<String>| {
            if !calls.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return Err(std::io::Error::other("still wet"));
            }
            gate.pass();
            Ok((pot.pass_on(),))
        },
    );
    dry.tries(2);
    match drying {
        Drying::Limit => {
            dry.real_time_limit(LIMIT);
        }
        Drying::Passive => {
            dry.real_time_limit(LIMIT).waits_for_launch();
        }
        Drying::Deadline => {
            dry.real_time_limit(PATIENT)
                .net_time_deadline(petritype::Timing::after(DRYING_BY));
        }
    }
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let desk = b.place_nested::<Net>("Desk");
    let shelf = b.place_nested::<Net>("Shelf");
    b.seed(desk, [kiln.build()?]);
    b.transition(
        "Shelve",
        (TakeArc::new(desk).named("kiln"),),
        (shelf.named("kiln").passing_on("kiln"),),
        |kiln: Lent<Net>| (kiln.pass_on(),),
    )
    .waits_for_launch();
    let mut net = b.build()?;
    net.set_stepping(shelf.id(), petritype::Stepping::Passive)
        .unwrap();
    Ok(net)
}

/// The runner's timers cover a firing in flight in a net inside, a passive
/// place's net included, as they cover the loaded net's own, whether or not
/// the net is started: with nothing more sent, its wake comes at the try's
/// real-time limit, or at its net-time deadline on a clock that moves, and
/// the tick then fails it there; meanwhile a function runs. `Dry`'s first
/// call declines, and its second try, which the runner's wake launches,
/// waits at the gate past its limit. The test moves real time by the time
/// the runner asks to be woken after, as its loop would wait.
#[test]
fn the_runner_wakes_for_the_limits_of_a_firing_in_flight_inside() {
    for drying in [Drying::Limit, Drying::Passive, Drying::Deadline] {
        let gate = Gate::new();
        let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
        let (held, read) = (gate.clone(), hand.clone());
        let mut owner = Owner::new(
            vec![NetEntry::new("drying-office", move |_: &Params| {
                drying_office(&held, &read, drying)
            })],
            Default::default(),
            Duration::from_secs(30),
        );
        let wakes = Wakes::of(&mut owner);
        let mut next = 0;
        let mut send = |owner: &mut Owner, method: &str, params: Value| {
            next += 1;
            lines(owner.handle(Input::Request(Request {
                id: next.to_string(),
                method: method.into(),
                params,
            })))
        };
        let nested = |lines: &[Value], method: &str| {
            lines
                .iter()
                .find(|line| {
                    line["method"] == "nested" && line["params"]["event"]["method"] == method
                })
                .map(|line| line["params"]["event"]["params"].clone())
        };
        let loaded = if drying == Drying::Deadline {
            send(
                &mut owner,
                "load",
                json!({"net": "drying-office", "threads": 4}),
            )
        } else {
            send(
                &mut owner,
                "load",
                json!({"net": "drying-office", "threads": 4,
                       "clock": {"kind": "simulated", "start": "2030-01-01T00:00:00.000Z"}}),
            )
        };
        assert_eq!(loaded.last().unwrap()["result"]["status"], "loaded");

        // Dry's first call declines.
        let tried = if drying == Drying::Passive {
            let reserved = send(&mut owner, "fire", json!({}));
            assert!(nested(&reserved, "reserved").is_some(), "{reserved:#?}");
            let shelved = send(&mut owner, "fire", json!({"transition": "Shelve"}));
            assert_eq!(shelved[0]["method"], "reserved", "{shelved:#?}");
            let shelved = send(&mut owner, "launch", json!({"transition": "Shelve"}));
            assert_eq!(shelved[0]["method"], "launched", "{shelved:#?}");
            wakes.take(1);
            let state = send(&mut owner, "get_state", json!({}));
            let state = state
                .iter()
                .find_map(|line| line.get("result"))
                .expect("the state, once Shelve has landed");
            let kiln =
                state["marking"]["places"]["Shelf"]["tokens"][0]["nets"][0]["nested_id"].clone();
            let launched = send(
                &mut owner,
                "launch",
                json!({"transition": "Dry", "nested_id": kiln}),
            );
            // The first call's thread tells of its return after the launch
            // landed it.
            wakes.take(1);
            launched
        } else {
            let fired = send(&mut owner, "fire", json!({}));
            // The first call's thread tells of its return after the fire
            // landed it.
            wakes.take(1);
            fired
        };
        assert!(
            nested(&tried, "try_failed").is_some(),
            "{drying:?}: {tried:#?}"
        );

        // The wake at the next try launches it, and its call waits at the
        // gate.
        if drying == Drying::Deadline {
            let left = owner.wake_in().expect("woken at the next try");
            hand.move_on(left);
        } else {
            let advanced = send(&mut owner, "advance", json!({}));
            assert!(
                advanced.last().unwrap().get("result").is_some(),
                "{drying:?}: {advanced:#?}"
            );
        }
        let woken = lines(owner.handle(Input::Tick));
        assert!(
            nested(&woken, "try_launched").is_some(),
            "{drying:?}: {woken:#?}"
        );
        gate.arrivals(1);
        assert!(
            owner.functions_running(),
            "{drying:?}: Dry's second call runs"
        );

        let left = owner
            .wake_in()
            .unwrap_or_else(|| panic!("{drying:?}: the runner wakes for the try in flight inside"));
        let by = if drying == Drying::Deadline {
            DRYING_BY - Duration::from_secs(1)
        } else {
            LIMIT
        };
        assert_eq!(left, by, "{drying:?}");
        hand.move_on(left);
        assert_eq!(owner.wake_in(), Some(Duration::ZERO), "{drying:?}");
        let failed = lines(owner.handle(Input::Tick));
        let failed = nested(&failed, "failed")
            .unwrap_or_else(|| panic!("{drying:?}: the wake fails the try: {failed:#?}"));
        let kind = if drying == Drying::Deadline {
            "deadline_passed"
        } else {
            "timed_out"
        };
        assert_eq!(failed["kind"], kind, "{drying:?}");
        assert_eq!(failed["abandoned"], true, "{drying:?}");

        wakes.all_taken();
        gate.open();
        wakes.take(1);
        let returned = lines(owner.handle(Input::Returned));
        assert!(
            nested(&returned, "function_returned").is_some(),
            "{drying:?}: {returned:#?}"
        );
        assert!(!owner.functions_running(), "{drying:?}");
        assert_eq!(
            owner.wake_in(),
            None,
            "{drying:?}: nothing left to wake for"
        );
    }
}
