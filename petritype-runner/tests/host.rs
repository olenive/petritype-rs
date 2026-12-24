//! A net the host program owns: `Host` driven directly with a fixed clock,
//! and `HostServer` over a real TCP connection.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use petritype::{
    Firing, Lent, Nested, Net, NetBuilder, NetError, NetId, Outcome, TakeArc, TransitionId,
};
use petritype_runner::{Host, HostServer, HostServerConfig};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, PATIENCE};

// ----- the nets ----------------------------------------------------------------

#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// `Inbox -Double-> Out`, holding 1 and 2, and `Bad -Fail->`, empty.
/// `Inbox` and `Bad` are its ports, where the program puts numbers in.
fn doubler() -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let bad = b.place::<u32>("Bad");
    b.serializable(inbox);
    b.port(inbox);
    b.port(bad);
    b.seed(inbox, [1, 2]);
    b.transition(
        "Double",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        |n: Lent<u32>| (*n * 2,),
    );
    b.transition(
        "Fail",
        (TakeArc::new(bad).named("bad"),),
        (out.named("out"),),
        |_: Lent<u32>| -> Result<(u32,), Refused> { Err(Refused) },
    );
    b.build().expect("the net builds")
}

/// `In -Move-> Out`, holding `items`, both places its ports, where the
/// program puts numbers in.
fn bin(items: &[u32]) -> Net {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.port(input);
    b.port(output);
    b.seed(input, items.iter().copied());
    b.transition(
        "Move",
        (TakeArc::new(input).named("input"),),
        (output.named("output").passing_on("input"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.build().expect("the bin builds")
}

/// A net with nothing of its own to fire, whose `Shelf`, its port, holds
/// one bin with 7 in it.
fn shelf() -> Net {
    let mut b = NetBuilder::new();
    let shelf = b.place_nested::<Net>("Shelf");
    b.port(shelf);
    b.seed(shelf, [bin(&[7])]);
    b.build().expect("the shelf builds")
}

// ----- the harness -------------------------------------------------------------

fn parsed(lines: Vec<String>) -> Vec<Value> {
    lines
        .iter()
        .map(|line| serde_json::from_str(line).expect("every line is JSON"))
        .collect()
}

/// Fires `transition`, or the net's choice for `None`, and waits for it to
/// end, as a program does in one change: the transition that fired, `None`
/// when nothing could, and a transition function's failure as the error.
fn fire_and_wait(
    net: &mut Net,
    transition: impl Into<Option<TransitionId>>,
) -> Result<Option<TransitionId>, NetError> {
    let Some(firing) = net.fire_with(transition, petritype::Launch::WAIT)? else {
        return Ok(None);
    };
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => Err(NetError::FiringFailed(failed.clone())),
        _ => Ok(Some(firing.transition())),
    }
}

/// Waits for `firing` to end.
///
/// # Panics
///
/// Unless it lands.
fn land(net: &mut Net, firing: &Firing) {
    let outcomes = net
        .wait(std::slice::from_ref(firing))
        .expect("a firing of this net");
    assert!(outcomes[0].landed(), "{outcomes:?}");
}

/// What `change` did, as the lines that told of it.
fn changed<R>(host: &mut Host, change: impl FnOnce(&mut Net) -> R) -> (R, Vec<Value>) {
    let (result, lines) = host.change(change);
    (result, parsed(lines))
}

/// The one line that answers `method`.
fn ask(host: &mut Host, method: &str, params: Value) -> Value {
    let request = json!({"id": "q", "method": method, "params": params}).to_string();
    let mut lines = parsed(host.request(&request));
    assert_eq!(lines.len(), 1, "{lines:#?}");
    lines.remove(0)
}

fn result(host: &mut Host, method: &str, params: Value) -> Value {
    let line = ask(host, method, params);
    assert!(line.get("result").is_some(), "{line}");
    line["result"].clone()
}

/// Takes the `duration_ms` out of a notification's params and returns it:
/// the time a transition function took, read off a real clock, which a test
/// bounds from below and never pins.
fn took(params: &mut Value) -> f64 {
    let ms = params
        .as_object_mut()
        .and_then(|params| params.remove("duration_ms"))
        .and_then(|ms| ms.as_f64())
        .unwrap_or_else(|| panic!("no duration_ms in {params}"));
    assert!(ms >= 0.0, "{ms}");
    ms
}

/// Takes the `launched_at` out of a `launched` line's params and returns it:
/// the time the library launched the firing, by the wall clock, which a
/// test does not set.
fn launched_at(params: &mut Value) -> String {
    params
        .as_object_mut()
        .and_then(|params| params.remove("launched_at"))
        .and_then(|at| at.as_str().map(str::to_owned))
        .unwrap_or_else(|| panic!("no launched_at in {params}"))
}

/// `line` with the `duration_ms` of a `landed`, lifted or not, written as
/// `0`: the time a transition function took, read off a real clock, differs
/// between two runs of the same firing.
fn timeless(line: &str) -> String {
    let mut value: Value = serde_json::from_str(line).expect("every line is JSON");
    for at in ["/params/duration_ms", "/params/event/params/duration_ms"] {
        if let Some(ms) = value.pointer_mut(at) {
            *ms = json!(0);
        }
    }
    value.to_string()
}

/// Each line's method.
fn methods(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .map(|line| line["method"].as_str().expect("a notification"))
        .collect()
}

// ----- Host --------------------------------------------------------------------

#[test]
fn the_net_is_loaded_from_the_start_and_running() {
    let mut host = Host::new("doubler", doubler());
    let state = result(&mut host, "get_state", json!({}));
    assert_eq!(state["net"], "doubler");
    assert_eq!(state["generation"], 1);
    assert_eq!(state["marking_stamp"], 0);
    assert_eq!(state["running"], true);
    assert_eq!(state["marking"]["places"]["Inbox"]["count"], 2);

    let described = result(&mut host, "describe", json!({}));
    assert_eq!(described["nets"][0]["name"], "doubler");
}

#[test]
fn what_the_host_fires_is_told_logged_and_counted() {
    let mut host = Host::new("doubler", doubler());
    let (fired, lines) = changed(&mut host, |net| fire_and_wait(net, None));
    assert!(fired.expect("the function does not fail").is_some());
    // The enabled set is compared once, after the change: Double is in
    // flight between the two lines, and enabled again at the end.
    assert_eq!(methods(&lines), ["launched", "landed"]);
    let mut launched = lines[0]["params"].clone();
    let first_launched = launched_at(&mut launched);
    assert_eq!(
        launched,
        json!({"firing": 1, "transition": "Double",
               "tokens": [{"arc": "inbox", "place": "Inbox", "id": "0", "does": "take"}],
               "marking_stamp": 1, "running": true, "running_stamp": 1})
    );
    let mut landed = lines[1]["params"].clone();
    took(&mut landed);
    assert_eq!(
        landed,
        json!({"firing": 1, "transition": "Double",
               "produced": [{"arc": "out", "place": "Out", "id": "2", "label": "2"}],
               "marking_stamp": 2, "running": true, "running_stamp": 1})
    );

    // The second firing empties Inbox, so nothing is enabled any more.
    let (_, lines) = changed(&mut host, |net| fire_and_wait(net, None));
    assert_eq!(methods(&lines), ["launched", "landed", "enabled"]);
    assert_eq!(lines[0]["params"]["firing"], 2);
    assert_eq!(lines[1]["params"]["firing"], 2);
    assert_eq!(
        lines[2]["params"]["transitions"],
        json!({"Double": degree(0, false)})
    );

    let state = result(&mut host, "get_state", json!({}));
    assert_eq!(state["marking_stamp"], 4);
    assert_eq!(state["marking"]["places"]["Out"]["count"], 2);
    assert_eq!(
        state["progress"]["counts"],
        json!({"reserved": 2, "launched": 2, "landed": 2, "failed": 0})
    );
    assert_eq!(state["progress"]["last_landed"], "Double");

    let log = result(&mut host, "get_log", json!({}));
    let entries = log["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["firing"], 1);
    assert_eq!(entries[1]["firing"], 2);
    assert_eq!(entries[0]["transition"], "Double");
    assert_eq!(entries[0]["outcome"], "landed");
    assert_eq!(entries[0]["consumed"].as_array().map(Vec::len), Some(1));
    assert_eq!(entries[0]["produced"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        entries[0]["started_at"], first_launched,
        "it started when the library launched it"
    );
}

#[test]
fn several_firings_in_one_change_are_told_in_order() {
    let mut host = Host::new("doubler", doubler());
    let (count, lines) = changed(&mut host, |net| {
        let mut count = 0;
        while fire_and_wait(net, None)
            .expect("the function does not fail")
            .is_some()
        {
            count += 1;
        }
        count
    });
    assert_eq!(count, 2);
    assert_eq!(
        methods(&lines),
        ["launched", "landed", "launched", "landed", "enabled"]
    );
    let told: Vec<(&Value, &Value)> = lines[..4]
        .iter()
        .map(|line| (&line["params"]["firing"], &line["params"]["marking_stamp"]))
        .collect();
    assert_eq!(
        told,
        [
            (&json!(1), &json!(1)),
            (&json!(1), &json!(2)),
            (&json!(2), &json!(3)),
            (&json!(2), &json!(4)),
        ]
    );
}

#[test]
fn a_change_that_does_nothing_tells_nothing() {
    let mut host = Host::new("doubler", doubler());
    let (count, lines) = changed(&mut host, |net| {
        net.count(net.place_named("Inbox").expect("Inbox"))
    });
    assert_eq!(count, 2);
    assert!(lines.is_empty(), "{lines:#?}");
    assert_eq!(
        result(&mut host, "get_state", json!({}))["marking_stamp"],
        0
    );
}

#[test]
fn a_token_the_host_puts_in_is_told_as_added() {
    let mut host = Host::new("doubler", doubler());
    let (_, lines) = changed(&mut host, |net| {
        let inbox = net.place_ref::<u32>("Inbox").expect("Inbox holds numbers");
        net.put(inbox, 9)
    });
    assert_eq!(methods(&lines), ["added"]);
    assert_eq!(lines[0]["params"]["place"], "Inbox");
    assert_eq!(
        host.net().count(host.net().place_named("Inbox").unwrap()),
        3
    );
}

#[test]
fn a_launched_firing_is_logged_when_it_lands_with_what_it_took() {
    let mut host = Host::new("doubler", doubler());
    let (firing, lines) = changed(&mut host, |net| {
        let double = net.transition_named("Double").expect("Double");
        net.fire(double)
            .expect("Double is enabled")
            .expect("named, so launched")
    });
    // Double is in flight, and not enabled until it lands.
    assert_eq!(methods(&lines), ["launched", "enabled"]);
    assert_eq!(lines[0]["params"]["firing"], 1);
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Double": degree(0, false)})
    );
    assert_eq!(
        result(&mut host, "get_log", json!({}))["entries"],
        json!([])
    );

    let (_, lines) = changed(&mut host, |net| land(net, &firing));
    assert_eq!(methods(&lines), ["landed", "enabled"]);
    assert_eq!(lines[0]["params"]["firing"], 1);
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Double": degree(1, false)})
    );

    let log = result(&mut host, "get_log", json!({}));
    let entry = &log["entries"][0];
    assert_eq!(entry["firing"], 1);
    assert_eq!(entry["transition"], "Double");
    assert_eq!(entry["outcome"], "landed");
    assert_eq!(entry["consumed"].as_array().map(Vec::len), Some(1));
    assert_eq!(entry["produced"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        result(&mut host, "get_state", json!({}))["progress"]["counts"]["landed"],
        1
    );
}

/// `Inbox -Double-> Out`, holding 1 and 2, `Inbox` its port, each
/// transition function of `Double` waiting at `gate` until the test lets it
/// through.
fn held_doubler(gate: &Gate) -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(inbox, [1, 2]);
    let gate = gate.clone();
    b.transition(
        "Double",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        move |n: Lent<u32>| {
            gate.pass();
            (*n * 2,)
        },
    );
    b.build().expect("the net builds")
}

/// Whether the system refuses a thread to the one test that has it so.
static REFUSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Starts a thread for a transition function, unless [`REFUSING`] says the
/// system refuses one.
fn refusing_starter(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    if REFUSING.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(std::io::Error::other("no threads here"));
    }
    std::thread::spawn(work);
    Ok(())
}

/// The program's step that the system refuses a thread while a call counts
/// launches nothing and logs nothing, and the host tells the refusal it
/// began by the loaded net's `enabled`: `threads` refused, and `Wash`
/// waiting for a thread. The landing of `Cook`, whose function counted,
/// ends it (`rules/firing.md` 15).
#[test]
fn a_thread_the_system_refuses_the_program_is_told_as_the_refusal_begins_and_ends() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let dishes = b.place::<u32>("Dishes");
    let done = b.place::<u32>("Done");
    b.seed(orders, [1]);
    b.seed(dishes, [2]);
    let held = gate.clone();
    let cook = b
        .transition(
            "Cook",
            (TakeArc::new(orders).named("order"),),
            (done.named("done"),),
            move |n: Lent<u32>| {
                held.pass();
                (*n,)
            },
        )
        .id();
    b.transition(
        "Wash",
        (TakeArc::new(dishes).named("dish"),),
        (done.named("done"),),
        |n: Lent<u32>| (*n,),
    );
    let mut net = b.build().expect("the kitchen builds");
    net.set_thread_starter(refusing_starter);
    let mut host = Host::new("kitchen", net);
    let (tell, returns) = mpsc::channel();
    changed(&mut host, |net| {
        net.wake_on_return(move || {
            let _ = tell.send(());
        });
    });
    changed(&mut host, |net| net.fire(cook).expect("Cook launches"));
    gate.arrivals(1);

    REFUSING.store(true, std::sync::atomic::Ordering::SeqCst);
    let (stepped, lines) = changed(&mut host, |net| net.step().expect("a step is a wait"));
    REFUSING.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(stepped.is_empty(), "nothing launched");
    assert_eq!(methods(&lines), ["enabled"], "{lines:#?}");
    assert_eq!(
        lines[0]["params"]["threads"],
        json!({"limit": 16, "in_use": [[1, 1]], "refused": true})
    );
    assert_eq!(
        lines[0]["params"]["transitions"]["Wash"]["waiting_for_thread"],
        true
    );
    let (_, again) = changed(&mut host, |net| net.step().expect("a step is a wait"));
    assert!(again.is_empty(), "the refusal holds, and nothing changed");

    gate.open();
    returns
        .recv_timeout(PATIENCE)
        .expect("Cook's function returned");
    let (_, lines) = changed(&mut host, Net::catch_up);
    assert_eq!(methods(&lines), ["landed", "enabled"], "{lines:#?}");
    assert_eq!(
        lines[1]["params"]["threads"],
        json!({"limit": 16, "in_use": []})
    );
    assert_eq!(
        lines[1]["params"]["transitions"]["Wash"]["waiting_for_thread"],
        false
    );
}

/// A firing the program cancels with `Net::cancel_in_flight` while its
/// transition function runs is a failed firing, of kind `cancelled`: the
/// host tells it with the tokens put back, logs it and counts it as failed,
/// leaving `last_landed` where the last landing put it. Its function runs
/// on, abandoned, the token it was handed in use until it returns; its
/// return is told `function_returned` at the program's next change after
/// it.
#[test]
fn a_firing_the_program_cancels_is_told_as_cancelled_and_its_return_later() {
    let gate = Gate::new();
    let mut host = Host::new("doubler", held_doubler(&gate));
    let (tell, returns) = mpsc::channel();
    changed(&mut host, |net| {
        net.wake_on_return(move || {
            let _ = tell.send(());
        });
    });
    gate.let_one();
    changed(&mut host, |net| fire_and_wait(net, None).expect("fires"));
    returns
        .recv_timeout(PATIENCE)
        .expect("the first function returned");

    let (_, lines) = changed(&mut host, |net| {
        let double = net.transition_named("Double").expect("Double");
        net.fire(double)
            .expect("enabled")
            .expect("named, so launched")
    });
    assert_eq!(methods(&lines), ["launched", "enabled"]);
    gate.arrivals(2);
    let state = result(&mut host, "get_state", json!({}));
    assert_eq!(
        state["transitions"]["Double"]["counts"],
        json!({"reserved": 2, "launched": 2, "landed": 1, "failed": 0}),
        "in flight while its function is held"
    );
    assert_eq!(state["transitions"]["Double"]["in_flight"][0]["firing"], 2);

    let (cancelled, lines) = changed(&mut host, Net::cancel_in_flight);
    assert_eq!(cancelled.len(), 1);
    assert_eq!(methods(&lines), ["failed", "enabled"]);
    assert_eq!(
        lines[0]["params"],
        json!({"firing": 2, "transition": "Double", "kind": "cancelled",
               "error": "the firing was cancelled before it landed", "abandoned": true,
               "put_back": [{"arc": "inbox", "place": "Inbox", "id": "1"}],
               "marking_stamp": 4, "running": true, "running_stamp": 1})
    );
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Double": degree(0, true)}),
        "the token is back, and still in use by the function abandoned"
    );
    let state = result(&mut host, "get_state", json!({}));
    assert_eq!(
        state["progress"]["counts"],
        json!({"reserved": 2, "launched": 2, "landed": 1, "failed": 1})
    );
    assert_eq!(state["progress"]["last_landed"], "Double");
    assert_eq!(state["transitions"]["Double"]["in_flight"], json!([]));
    assert_eq!(state["marking"]["places"]["Inbox"]["count"], 1);
    let mut abandoned = state["abandoned"].clone();
    assert!(abandoned[0]["launched_at"].is_string(), "{abandoned}");
    abandoned[0]["launched_at"] = json!("<time>");
    assert_eq!(
        abandoned,
        json!([{"firing": 2, "transition": "Double", "kind": "cancelled",
                "launched_at": "<time>"}])
    );
    let log = result(&mut host, "get_log", json!({}));
    assert_eq!(log["entries"][1]["firing"], 2);
    assert_eq!(log["entries"][1]["outcome"], "failed");

    gate.open();
    returns
        .recv_timeout(PATIENCE)
        .expect("the abandoned function returned");
    let (_, lines) = changed(&mut host, |net| net.catch_up().unwrap());
    assert_eq!(methods(&lines), ["function_returned", "enabled"]);
    assert_eq!(
        lines[0]["params"],
        json!({"firing": 2, "transition": "Double", "marking_stamp": 5, "running": true, "running_stamp": 1})
    );
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Double": degree(1, false)}),
        "the token is free once the function has returned"
    );
    let state = result(&mut host, "get_state", json!({}));
    assert_eq!(state["abandoned"], json!([]));
    assert_eq!(
        state["progress"]["counts"],
        json!({"reserved": 2, "launched": 2, "landed": 1, "failed": 1}),
        "a return lands nothing"
    );
}

#[test]
fn a_failed_firing_is_told_and_logged_and_not_counted() {
    let mut host = Host::new("doubler", doubler());
    let (failed, lines) = changed(&mut host, |net| {
        let bad = net.place_ref::<u32>("Bad").expect("Bad holds numbers");
        net.put(bad, 1);
        let fail = net.transition_named("Fail").expect("Fail");
        fire_and_wait(net, fail)
    });
    assert!(
        matches!(failed, Err(NetError::FiringFailed(_))),
        "{failed:?}"
    );
    assert!(methods(&lines).contains(&"failed"), "{lines:#?}");

    let log = result(&mut host, "get_log", json!({}));
    assert_eq!(log["entries"][0]["outcome"], "failed");
    let state = result(&mut host, "get_state", json!({}));
    assert_eq!(
        state["progress"]["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 0, "failed": 1}),
        "a failure counts as failed, not as landed"
    );
    assert_eq!(state["progress"]["last_landed"], Value::Null);
}

#[test]
fn the_wire_cannot_load_drive_or_change_the_net() {
    let mut host = Host::new("doubler", doubler());
    for (method, params) in [
        ("load", json!({"net": "doubler"})),
        ("reset", json!({})),
        ("shutdown", json!({})),
        ("step", json!({})),
        ("start", json!({})),
        ("stop", json!({})),
        ("inject", json!({"place": "Inbox", "token": 5})),
        ("switch_on", json!({"transition": "Double"})),
        ("switch_off", json!({"transition": "Double"})),
        ("set_param", json!({"param": "limit", "value": 1})),
        ("press", json!({"control": "go"})),
        ("set_filter", json!({})),
    ] {
        let line = ask(&mut host, method, params);
        assert_eq!(line["error"]["code"], "unsupported", "{method}: {line}");
    }
    assert_eq!(
        ask(&mut host, "dance", json!({}))["error"]["code"],
        "unknown_method"
    );
    let state = result(&mut host, "get_state", json!({}));
    assert_eq!(state["marking_stamp"], 0);
    assert_eq!(state["marking"]["places"]["Inbox"]["count"], 2);
}

/// The program orders what drives its net, so a viewer's numbers are never
/// looked at: a driving request is `unsupported` whatever it carries of them
/// (PROTOCOL.md §6.7), and a read ignores both.
#[test]
fn a_host_looks_at_no_viewer_s_number() {
    let mut host = Host::new("doubler", doubler());
    for method in [
        "load",
        "reset",
        "start",
        "stop",
        "fire",
        "step",
        "launch",
        "cancel",
        "inject",
        "switch_on",
        "switch_off",
        "set_param",
        "press",
        "advance",
        "set_clock_rate",
    ] {
        for params in [
            json!({"viewer": "anna", "request_number": 2}),
            json!({"viewer": "anna", "request_number": 1}),
            json!({"viewer": "anna"}),
            json!({"viewer": 7, "request_number": "x"}),
        ] {
            let line = ask(&mut host, method, params.clone());
            assert_eq!(line["error"]["code"], "unsupported", "{method} {params}");
            assert_eq!(line["error"].get("data"), None, "{method} {params}");
        }
    }
    result(&mut host, "get_state", json!({"viewer": "anna"}));
}

#[test]
fn a_read_never_fires_the_net() {
    // `running` is true, and a runner's own net would take a firing after
    // answering. The host's is the program's to fire.
    let mut host = Host::new("doubler", doubler());
    for _ in 0..3 {
        result(&mut host, "get_state", json!({}));
    }
    assert_eq!(host.net().count(host.net().place_named("Out").unwrap()), 0);
}

#[test]
fn a_line_that_is_not_a_request_is_invalid_params() {
    let mut host = Host::new("doubler", doubler());
    let lines = parsed(host.request("not json"));
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["error"]["code"], "invalid_params");
}

#[test]
fn set_running_changes_what_every_later_line_says() {
    let mut host = Host::new("doubler", doubler());
    host.set_running(false);
    assert_eq!(result(&mut host, "get_state", json!({}))["running"], false);
    let (_, lines) = changed(&mut host, |net| fire_and_wait(net, None));
    assert_eq!(methods(&lines), ["launched", "landed"]);
    assert_eq!(lines[0]["params"]["running"], false);
    assert_eq!(lines[1]["params"]["running"], false);
    let heartbeat: Value = serde_json::from_str(&host.heartbeat()).expect("JSON");
    assert_eq!(heartbeat["method"], "heartbeat");
    assert_eq!(heartbeat["params"]["running"], false);
    assert_eq!(heartbeat["params"]["marking_stamp"], 2);
}

/// `running_stamp` rises as the program says otherwise than before, and
/// stays where it says the same again (PROTOCOL.md §4).
#[test]
fn set_running_raises_running_stamp_only_where_it_changes_running() {
    let mut host = Host::new("doubler", doubler());
    let mut told = Vec::new();
    for running in [true, false, false, true] {
        host.set_running(running);
        let heartbeat: Value = serde_json::from_str(&host.heartbeat()).expect("JSON");
        for said in [
            &heartbeat["params"],
            &result(&mut host, "get_state", json!({})),
        ] {
            assert_eq!(said["running"], running);
            told.push(said["running_stamp"].as_u64().expect("a stamp"));
        }
    }
    assert_eq!(told, [1, 1, 2, 2, 2, 2, 3, 3], "running from the start: 1");
}

#[test]
fn a_firing_inside_a_token_is_told_nested_and_its_net_can_be_read() {
    let mut host = Host::new("shelf", shelf());
    let state = result(&mut host, "get_state", json!({}));
    let held = &state["marking"]["places"]["Shelf"]["tokens"][0]["nets"][0];
    let nested_id = held["nested_id"].as_str().expect("a nested id").to_owned();

    let (step, lines) = changed(&mut host, |net| fire_and_wait(net, None));
    assert!(step.expect("the function does not fail").is_some());
    // Both moments of the firing, then the bin's enabled set: its `In` is
    // empty.
    assert_eq!(
        methods(&lines),
        ["nested", "nested", "nested"],
        "{lines:#?}"
    );
    let mut events: Vec<Value> = lines
        .iter()
        .map(|line| {
            assert_eq!(line["params"]["nested_id"], nested_id.as_str());
            // The outer net's stamp does not move for what happens inside.
            assert_eq!(line["params"]["marking_stamp"], 0);
            line["params"]["event"].clone()
        })
        .collect();
    took(&mut events[1]["params"]);
    let launched = launched_at(&mut events[0]["params"]);
    assert_eq!(
        events[0],
        json!({"method": "launched", "params": {"firing": 1, "transition": "Move",
               "tokens": [{"arc": "input", "place": "In", "id": "0", "does": "take"}],
               "marking_stamp": 1, "running": true, "running_stamp": 1}})
    );
    assert_eq!(
        events[1],
        json!({"method": "landed", "params": {"firing": 1, "transition": "Move",
               "produced": [{"arc": "output", "place": "Out", "id": "0", "label": "7"}],
               "marking_stamp": 2, "running": true, "running_stamp": 1}})
    );
    assert_eq!(
        events[2],
        json!({"method": "enabled", "params": {"transitions": {"Move": degree(0, false)},
               "marking_stamp": 2, "running": true, "running_stamp": 1}})
    );

    let inner = result(&mut host, "get_state", json!({"nested_id": nested_id}));
    assert_eq!(inner["marking"]["places"]["Out"]["count"], 1);
    assert_eq!(inner["marking_stamp"], 2);
    assert_eq!(inner["progress"]["counts"]["landed"], 1);

    // Progress is per net (PROTOCOL.md §5.4): the outer net does not count
    // the firing, and the log, which is one for the process, holds it.
    let outer = result(&mut host, "get_state", json!({}));
    assert_eq!(
        outer["progress"]["counts"],
        json!({"reserved": 0, "launched": 0, "landed": 0, "failed": 0})
    );
    assert_eq!(outer["progress"]["last_landed"], Value::Null);
    let log = result(&mut host, "get_log", json!({}));
    assert_eq!(log["entries"][0]["transition"], "Move");
    assert_eq!(log["entries"][0]["firing"], 1, "the bin's own count");
    assert_eq!(log["entries"][0]["nested_id"], nested_id.as_str());
    assert_eq!(
        log["entries"][0]["started_at"], launched,
        "it started when the bin launched it"
    );
}

/// A bin like [`bin`] holding 7, whose `Move` waits at `gate`.
fn held_bin(gate: &Gate) -> Net {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.port(input);
    b.port(output);
    b.seed(input, [7]);
    let gate = gate.clone();
    b.transition(
        "Move",
        (TakeArc::new(input).named("input"),),
        (output.named("output").passing_on("input"),),
        move |n: Lent<u32>| {
            gate.pass();
            (n.pass_on(),)
        },
    );
    b.build().expect("the bin builds")
}

/// A firing inside a token that the program launches in one change and
/// lands in a later one is logged as one that ends within a change: with
/// what it took, kept from its launch, and from the time the library
/// launched it.
#[test]
fn a_firing_inside_that_lands_in_a_later_change_is_logged_from_its_launch() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let shelf = b.place_nested::<Net>("Shelf");
    b.port(shelf);
    b.seed(shelf, [held_bin(&gate)]);
    let mut host = Host::new("shelf", b.build().expect("the shelf builds"));
    let in_the_bin = |net: &mut Net, act: &mut dyn FnMut(&mut Net) -> Option<Firing>| {
        let shelf = net.place_named("Shelf").expect("Shelf");
        let (token, _) = net.tokens(shelf).next().expect("a bin");
        net.nested_scope(shelf, token, |nets| act(&mut *nets[0].1))
            .expect("the program reaches in")
    };
    let launch = petritype::Launch {
        threads: std::num::NonZeroUsize::new(2),
        wait: false,
    };
    let (firing, lines) = changed(&mut host, |net| {
        in_the_bin(net, &mut |bin| {
            let work = bin.transition_named("Move").expect("Move");
            bin.fire_with(work, launch).expect("Move is enabled")
        })
    });
    let firing = firing.expect("named");
    gate.arrivals(1);
    let mut launched = lines
        .iter()
        .find(|line| line["params"]["event"]["method"] == "launched")
        .unwrap_or_else(|| panic!("no launched in {lines:#?}"))["params"]["event"]["params"]
        .clone();
    let at = launched_at(&mut launched);

    gate.open();
    let (_, lines) = changed(&mut host, |net| {
        in_the_bin(net, &mut |bin| {
            land(bin, &firing);
            None
        })
    });
    assert!(
        lines
            .iter()
            .any(|line| line["params"]["event"]["method"] == "landed"),
        "{lines:#?}"
    );
    let log = result(&mut host, "get_log", json!({}));
    let entry = &log["entries"][0];
    assert_eq!(entry["started_at"], at, "from its launch");
    assert_eq!(
        entry["consumed"],
        json!([{"arc": "input", "place": "In", "id": "0"}]),
        "kept from its launch"
    );
}

#[test]
fn a_net_inside_a_token_the_host_puts_in_is_known_at_once() {
    let mut host = Host::new("shelf", shelf());
    let (_, lines) = changed(&mut host, |net| {
        let shelf = net.place_ref::<Net>("Shelf").expect("Shelf holds nets");
        net.put(shelf, bin(&[1, 2]))
    });
    assert_eq!(methods(&lines), ["added"]);
    let state = result(&mut host, "get_state", json!({}));
    let tokens = state["marking"]["places"]["Shelf"]["tokens"]
        .as_array()
        .expect("tokens");
    assert_eq!(tokens.len(), 2);
    let nested_id = tokens[1]["nets"][0]["nested_id"].as_str().expect("an id");
    let inner = result(&mut host, "get_state", json!({"nested_id": nested_id}));
    assert_eq!(inner["marking"]["places"]["In"]["count"], 2);
}

// ----- a host nobody is listening to ---------------------------------------------

/// A token carrying one bin. It prints as `crate` and nothing more: a net's
/// own `Debug` prints its id, which is unique in the process, and two yards
/// built alike must label their crates alike.
struct Crate(Net);

impl std::fmt::Debug for Crate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("crate")
    }
}

impl Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("bin", &self.0)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("bin", &mut self.0)]
    }
}

/// `Inbox -Double-> Out`, holding 1, 2 and 3, and `Shelf -Ship-> Dock`,
/// whose crates carry bins: on the shelf, one holding 7 and one empty.
/// `Shelf` is its port, where the program puts crates. The yard is
/// declared exposed, since the program also changes its bins from outside
/// ([`Act::InBin`]): an encapsulated net shields the nets inside it. The bins' ids
/// go into `ids`, in the order they are made.
fn yard(ids: &mut Vec<NetId>) -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let shelf = b.place_nested::<Crate>("Shelf");
    let dock = b.place_nested::<Crate>("Dock");
    b.port(shelf);
    b.seed(inbox, [1, 2, 3]);
    b.seed(shelf, [packed(&[7], ids), packed(&[], ids)]);
    b.transition(
        "Double",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        |n: Lent<u32>| (*n * 2,),
    );
    b.transition(
        "Ship",
        (TakeArc::new(shelf).named("shelf"),),
        (dock.named("dock").passing_on("shelf"),),
        |c: Lent<Crate>| (c.pass_on(),),
    );
    b.exposed();
    b.build().expect("the yard builds")
}

/// A crate carrying a bin that holds `items`, its id added to `ids`.
fn packed(items: &[u32], ids: &mut Vec<NetId>) -> Crate {
    let bin = bin(items);
    ids.push(bin.id());
    Crate(bin)
}

/// One change the program makes to a yard.
#[derive(Debug, Clone, Copy)]
enum Act {
    /// Fires an outer transition in one piece.
    Fire(&'static str),
    /// Switches an outer transition on or off.
    Switch(&'static str, bool),
    /// Puts a new crate on the shelf, its bin holding these.
    PutCrate(&'static [u32]),
    /// Launches an outer transition, to be landed by a later `Land`.
    Launch(&'static str),
    /// Lands the firing in flight.
    Land,
    /// Changes the bin in the crate at this position in this place, oldest
    /// first.
    InBin(&'static str, usize, Inside),
}

/// What an [`Act::InBin`] does inside the bin.
#[derive(Debug, Clone, Copy)]
enum Inside {
    /// One step of the bin's own.
    Step,
    /// Puts a number in its `In`, which gives `Move` something to fire.
    PutIn(u32),
    /// Puts a number in its `Out`, which changes nothing that can fire.
    PutOut(u32),
}

use Act::{Fire, Land, Launch, PutCrate, Switch};
use Inside::{PutIn, PutOut, Step};

/// One yard as the program drives it: its bins' ids, in the order they were
/// made, the firing it launched, in flight, and the thread limit its
/// launches state, 16 where none.
#[derive(Default)]
struct Run {
    ids: Vec<NetId>,
    flight: Option<Firing>,
    threads: Option<std::num::NonZeroUsize>,
}

impl Run {
    /// A run whose launches state two threads, another thread limit than
    /// the 16 the host's net starts with, which leaves room for anything
    /// enabled beside the firing in flight.
    fn of_two_threads() -> Run {
        Run {
            threads: std::num::NonZeroUsize::new(2),
            ..Run::default()
        }
    }

    fn act(&mut self, net: &mut Net, act: Act) {
        let transition = |net: &Net, name: &str| net.transition_named(name).expect(name);
        match act {
            Fire(name) => {
                fire_and_wait(net, transition(net, name)).expect("the firing works");
            }
            Switch(name, on) => {
                let t = transition(net, name);
                let switched = if on {
                    net.switch_on(t)
                } else {
                    net.switch_off(t)
                };
                switched.expect("a transition");
            }
            PutCrate(items) => {
                let shelf = net.place_ref::<Crate>("Shelf").expect("Shelf holds crates");
                net.put(shelf, packed(items, &mut self.ids));
            }
            Launch(name) => {
                let launch = petritype::Launch {
                    threads: self.threads,
                    wait: false,
                };
                let firing = net
                    .fire_with(transition(net, name), launch)
                    .expect("it is enabled")
                    .expect("named, so launched");
                assert!(
                    self.flight.replace(firing).is_none(),
                    "one flight at a time"
                );
            }
            Land => {
                let firing = self.flight.take().expect("a firing in flight");
                land(net, &firing);
            }
            Act::InBin(place, nth, inside) => {
                let place = net.place_named(place).expect("the place");
                let (token, _) = net.tokens(place).nth(nth).expect("the crate");
                net.nested_scope(place, token, |nets| {
                    let bin = &mut *nets[0].1;
                    let put = |bin: &mut Net, place: &str, n: u32| {
                        let place = bin.place_ref::<u32>(place).expect("a bin place");
                        bin.put(place, n);
                    };
                    match inside {
                        Step => {
                            fire_and_wait(bin, None).expect("the function does not fail");
                        }
                        PutIn(n) => put(bin, "In", n),
                        PutOut(n) => put(bin, "Out", n),
                    }
                })
                .expect("a crate in a nested place");
            }
        }
    }
}

/// Makes `act` on `host`'s yard and returns the lines, unparsed.
fn make(host: &mut Host, run: &mut Run, act: Act) -> Vec<String> {
    host.change(|net| run.act(net, act)).1
}

/// `line` with each id of `ids` written as its place in the list, as a
/// `nested_id` and in an `unknown_net` message. Two yards built alike
/// differ in nothing else: a net's id is unique in the process.
fn alike(line: &str, ids: &[NetId]) -> String {
    let mut value: Value = serde_json::from_str(line).expect("every line is JSON");
    launchless(&mut value);
    ids.iter()
        .enumerate()
        .fold(value.to_string(), |line, (at, id)| {
            line.replace(
                &format!(r#""nested_id":"{id}""#),
                &format!(r#""nested_id":"bin {at}""#),
            )
            .replace(
                &format!(r#"nested id \"{id}\""#),
                &format!(r#"nested id \"bin {at}\""#),
            )
        })
}

/// `value` with every time read off a clock masked: when a firing launched,
/// a log entry's start and duration, when a net last made progress and
/// what its clock reads. Two hosts launch at their own moments on their
/// own real clocks, and their functions take their own time.
fn launchless(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields.iter_mut() {
                match key.as_str() {
                    "launched_at" | "started_at" | "now" => *field = json!("<time>"),
                    "last_progress_at" if !field.is_null() => *field = json!("<time>"),
                    "duration_ms" => *field = json!(0),
                    _ => launchless(field),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(launchless),
        _ => {}
    }
}

/// Everything a viewer can read of a yard: the outer net's state, its log,
/// and each bin's state, each line as `alike` writes it.
fn everything(host: &mut Host, ids: &[NetId]) -> Vec<String> {
    let mut asked = vec![
        r#"{"id":"s","method":"get_state"}"#.to_owned(),
        r#"{"id":"l","method":"get_log"}"#.to_owned(),
    ];
    asked.extend(ids.iter().map(|id| {
        json!({"id": "b", "method": "get_state", "params": {"nested_id": id.to_string()}})
            .to_string()
    }));
    asked
        .iter()
        .flat_map(|request| host.request(request))
        .map(|line| alike(&line, ids))
        .collect()
}

/// One transition's entry in an `enabled`, and its pair in a transition's
/// state: its enabling degree, and whether it waits for a free token.
///
/// In a net with no priorities every enabled transition is firable, so an
/// entry is firable exactly when its degree is above 0 or it waits. The
/// tests that use it leave room in the thread limit: none waits for a
/// thread.
fn degree(enabling_degree: u32, waiting_for_free_token: bool) -> Value {
    json!({"enabling_degree": enabling_degree, "waiting_for_free_token": waiting_for_free_token,
           "firable": enabling_degree > 0 || waiting_for_free_token,
           "waiting_for_thread": false})
}

/// Each transition's enabling degree and waiting, by name, as a net tells
/// them.
type Degrees = BTreeMap<String, Value>;

/// Each named transition with its degree, none waiting for a free token.
fn degrees(each: &[(&str, u32)]) -> Degrees {
    each.iter()
        .map(|&(name, n)| (name.to_owned(), degree(n, false)))
        .collect()
}

/// Every transition's enabling degree and waiting as `get_state` reports
/// them in the net `nested_id` names, the outer net for `None`; `None` when
/// it cannot be read (its token is in a transition function's hands). Each
/// agrees with the transition's `enabled`: enabled exactly when its degree
/// is above 0 or it waits for a free token.
fn enabled_read(host: &mut Host, nested_id: Option<&str>) -> Option<Degrees> {
    let params = nested_id.map_or_else(|| json!({}), |id| json!({"nested_id": id}));
    let line = ask(host, "get_state", params);
    let transitions = line["result"]["transitions"].as_object()?;
    Some(
        transitions
            .iter()
            .map(|(name, t)| {
                let (n, waits) = (&t["enabling_degree"], &t["waiting_for_free_token"]);
                assert_eq!(
                    t["enabled"],
                    json!(n.as_u64().expect("a degree") > 0 || waits == true),
                    "{name}: {t}"
                );
                assert_eq!(t["firable"], t["enabled"], "no priorities: {name}: {t}");
                (
                    name.clone(),
                    json!({"enabling_degree": n, "waiting_for_free_token": waits,
                           "firable": t["firable"], "waiting_for_thread": t["waiting_for_thread"]}),
                )
            })
            .collect(),
    )
}

/// What the `enabled` line among `lines` tells for the net `nested_id`
/// names, the outer net for `None`, if a line tells it anything.
fn enabled_told(lines: &[Value], nested_id: Option<&str>) -> Option<Degrees> {
    let mut told = lines.iter().filter_map(|line| {
        let (event, id) = match line["method"].as_str() {
            Some("nested") => (
                &line["params"]["event"],
                line["params"]["nested_id"].as_str(),
            ),
            _ => (line, None),
        };
        (event["method"] == "enabled" && id == nested_id).then(|| {
            event["params"]["transitions"]
                .as_object()
                .expect("transitions")
                .iter()
                .map(|(name, enabling)| (name.clone(), enabling.clone()))
                .collect()
        })
    });
    let first = told.next();
    assert!(
        told.next().is_none(),
        "one enabled line per net: {lines:#?}"
    );
    first
}

/// What a viewer holds of each net's enabling degrees, the outer net's and
/// then each bin's in the order of `ids`: what `get_state` reported, or a
/// `enabled` line told it since. `None` for a net it could not read.
struct Held(Vec<Option<Degrees>>);

impl Held {
    /// The nets, in the order kept: `None` for the outer one.
    fn nets(ids: &[NetId]) -> Vec<Option<String>> {
        std::iter::once(None)
            .chain(ids.iter().map(|id| Some(id.to_string())))
            .collect()
    }

    /// What a viewer that has just read every net holds.
    fn read(host: &mut Host, ids: &[NetId]) -> Held {
        Held(
            Held::nets(ids)
                .iter()
                .map(|id| enabled_read(host, id.as_deref()))
                .collect(),
        )
    }

    /// Asserts that `lines`, those of one change, tell each net's
    /// transitions whose degree or waiting now differs from what the viewer
    /// holds, those alone, and nothing when none does; and takes in what
    /// they told. A net the viewer could not read before is left out of the
    /// rule: it has nothing to differ from.
    fn follow(&mut self, host: &mut Host, ids: &[NetId], lines: &[Value]) {
        let now = Held::read(host, ids);
        self.0.resize(now.0.len(), None);
        for (at, id) in Held::nets(ids).iter().enumerate() {
            let told = enabled_told(lines, id.as_deref());
            if let (Some(held), Some(now)) = (&self.0[at], &now.0[at]) {
                let changed: Degrees = now
                    .iter()
                    .filter(|&(name, enabling)| held.get(name) != Some(enabling))
                    .map(|(name, enabling)| (name.clone(), enabling.clone()))
                    .collect();
                let expected = (!changed.is_empty()).then_some(changed);
                assert_eq!(told, expected, "net {id:?} after {lines:#?}");
            }
        }
        *self = now;
    }
}

#[test]
fn a_host_quiet_for_a_while_tells_what_one_listening_throughout_tells() {
    let (mut watched_run, mut quiet_run) = (Run::of_two_threads(), Run::of_two_threads());
    let mut watched = Host::new("yard", yard(&mut watched_run.ids));
    let mut quiet = Host::new("yard", yard(&mut quiet_run.ids));
    quiet.set_listening(false);

    let while_quiet = [
        Fire("Double"),
        // A crate with a bin nobody has seen, put in while quiet.
        PutCrate(&[4, 5]),
        // The bin holding 7 empties: its `Move` is no longer enabled.
        Act::InBin("Shelf", 0, Step),
        Act::InBin("Shelf", 2, Step),
        // The emptied bin goes to the dock in one piece, the empty one
        // launched and landed in separate calls.
        Fire("Ship"),
        Switch("Double", false),
        Launch("Ship"),
        Land,
        // Both docked bins get something to move again.
        Act::InBin("Dock", 0, PutIn(8)),
        Act::InBin("Dock", 1, PutIn(3)),
    ];
    for act in while_quiet {
        assert!(!make(&mut watched, &mut watched_run, act).is_empty());
        assert_eq!(make(&mut quiet, &mut quiet_run, act), Vec::<String>::new());
    }

    quiet.set_listening(true);
    assert_eq!(
        everything(&mut quiet, &quiet_run.ids),
        everything(&mut watched, &watched_run.ids)
    );

    let from_the_switch = [
        // Double comes back: the outer set is the one from before the quiet
        // part again, and differs from what the quiet part left.
        Switch("Double", true),
        // Nothing new can fire in this bin: no `enabled` line.
        Act::InBin("Dock", 1, PutOut(1)),
        Act::InBin("Shelf", 0, Step),
        Act::InBin("Dock", 0, Step),
        Fire("Double"),
        PutCrate(&[6]),
        Launch("Ship"),
        Land,
        Act::InBin("Shelf", 0, Step),
        Fire("Double"),
        Fire("Ship"),
    ];
    for act in from_the_switch {
        let told = |lines: Vec<String>, ids: &[NetId]| -> Vec<String> {
            lines
                .iter()
                .map(|line| alike(&timeless(line), ids))
                .collect()
        };
        let watched_lines = make(&mut watched, &mut watched_run, act);
        let quiet_lines = make(&mut quiet, &mut quiet_run, act);
        assert!(!watched_lines.is_empty(), "{act:?} tells something");
        assert_eq!(
            told(quiet_lines, &quiet_run.ids),
            told(watched_lines, &watched_run.ids),
            "{act:?}"
        );
        assert_eq!(
            everything(&mut quiet, &quiet_run.ids),
            everything(&mut watched, &watched_run.ids),
            "after {act:?}"
        );
    }
}

#[test]
fn the_first_enabled_line_after_the_switch_follows_what_the_viewer_read() {
    let mut run = Run::default();
    let mut host = Host::new("yard", yard(&mut run.ids));
    host.set_listening(false);
    // Quietly: the outer set loses Double, the full bin is emptied and the
    // empty one is given something to move.
    for act in [
        Switch("Double", false),
        Act::InBin("Shelf", 0, Step),
        Act::InBin("Shelf", 1, PutIn(3)),
    ] {
        assert!(make(&mut host, &mut run, act).is_empty());
    }

    host.set_listening(true);
    let mut held = Held::read(&mut host, &run.ids);
    assert_eq!(held.0[0], Some(degrees(&[("Double", 0), ("Ship", 1)])));
    assert_eq!(held.0[1], Some(degrees(&[("Move", 0)])));
    assert_eq!(held.0[2], Some(degrees(&[("Move", 1)])));

    for (act, expected) in [
        // The filled bin's set stays what the viewer read, which is not
        // what it was before the quiet part.
        (Act::InBin("Shelf", 1, PutOut(1)), vec!["nested"]),
        // The emptied bin can move again: it differs from what was read,
        // though not from what it was before the quiet part.
        (Act::InBin("Shelf", 0, PutIn(2)), vec!["nested", "nested"]),
        // The outer set is still `Ship` alone, as read; the bin it ships
        // is told held, then let go, in its own stream.
        (Fire("Ship"), vec!["launched", "nested", "landed", "nested"]),
        // Double comes back, as it was before the quiet part.
        (Switch("Double", true), vec!["switched", "enabled"]),
    ] {
        let lines = parsed(make(&mut host, &mut run, act));
        assert_eq!(methods(&lines), expected, "{act:?}");
        if matches!(act, Fire(_)) {
            for at in [1, 3] {
                assert_eq!(lines[at]["params"]["event"]["method"], "held", "{act:?}");
            }
        }
        held.follow(&mut host, &run.ids, &lines);
    }
}

#[test]
fn a_launched_firing_may_cross_the_switch_either_way() {
    // Launched while quiet, landed after the switch.
    let mut run = Run::of_two_threads();
    let mut host = Host::new("yard", yard(&mut run.ids));
    host.set_listening(false);
    for act in [Act::InBin("Shelf", 0, Step), Launch("Ship")] {
        assert!(make(&mut host, &mut run, act).is_empty());
    }
    host.set_listening(true);
    let mut held = Held::read(&mut host, &run.ids);
    // The emptied bin is in the transition function's hands, and is read by
    // its nested id as it was at the launch.
    assert!(held.0[1].is_some(), "a held net is read at once");
    let lines = parsed(make(&mut host, &mut run, Land));
    assert_eq!(methods(&lines)[0], "landed");
    // The bin that changed while quiet was read as it is when listening
    // began, held or not: nothing more to tell of it.
    assert_eq!(enabled_told(&lines, Some(&run.ids[0].to_string())), None);
    held.follow(&mut host, &run.ids, &lines);
    let lines = parsed(make(&mut host, &mut run, Act::InBin("Dock", 0, PutIn(5))));
    held.follow(&mut host, &run.ids, &lines);
    assert!(enabled_told(&lines, Some(&run.ids[0].to_string())).is_some());
    // The firing's log entry has what it took, from before the switch.
    let log = result(&mut host, "get_log", json!({}));
    let shipped = &log["entries"][1];
    assert_eq!(shipped["transition"], "Ship");
    assert_eq!(shipped["firing"], 1, "the yard's first firing");
    assert_eq!(shipped["consumed"].as_array().map(Vec::len), Some(1));
    assert_eq!(shipped["produced"].as_array().map(Vec::len), Some(1));

    // Launched while listening, landed while quiet.
    let mut run = Run::of_two_threads();
    let mut host = Host::new("yard", yard(&mut run.ids));
    let lines = parsed(make(&mut host, &mut run, Launch("Ship")));
    // Ship is in flight, holding the bin it took, and not enabled until it
    // lands.
    assert_eq!(methods(&lines), ["launched", "nested", "enabled"]);
    assert_eq!(lines[1]["params"]["event"]["method"], "held");
    assert_eq!(
        lines[2]["params"]["transitions"],
        json!({"Ship": degree(0, false)})
    );
    host.set_listening(false);
    for act in [Land, Act::InBin("Dock", 0, Step), Switch("Double", false)] {
        assert!(make(&mut host, &mut run, act).is_empty());
    }
    host.set_listening(true);
    let mut held = Held::read(&mut host, &run.ids);
    for act in [
        Act::InBin("Dock", 0, PutIn(1)),
        Fire("Ship"),
        Switch("Double", true),
    ] {
        let lines = parsed(make(&mut host, &mut run, act));
        held.follow(&mut host, &run.ids, &lines);
    }
    let log = result(&mut host, "get_log", json!({}));
    let landed = &log["entries"][0];
    assert_eq!(landed["transition"], "Ship");
    assert_eq!(landed["firing"], 1);
    assert_eq!(landed["consumed"].as_array().map(Vec::len), Some(1));
    assert_eq!(landed["produced"].as_array().map(Vec::len), Some(1));
}

/// A launch made while nobody listens that states another thread limit
/// than the host's net had is the host's limit from then on: `get_state`
/// tells it once someone listens, and judges by it which transitions wait
/// for a thread, as a host listening throughout does, and so do the lines
/// after.
#[test]
fn a_host_quiet_while_a_launch_states_a_thread_limit_tells_that_limit() {
    let one = || Run {
        threads: std::num::NonZeroUsize::new(1),
        ..Run::default()
    };
    let (mut watched_run, mut quiet_run) = (one(), one());
    let mut watched = Host::new("yard", yard(&mut watched_run.ids));
    let mut quiet = Host::new("yard", yard(&mut quiet_run.ids));
    assert_eq!(
        result(&mut quiet, "get_state", json!({}))["threads"]["limit"],
        16
    );
    quiet.set_listening(false);
    // Ship takes the one thread: Double, firable, waits for one.
    assert!(!make(&mut watched, &mut watched_run, Launch("Ship")).is_empty());
    assert!(make(&mut quiet, &mut quiet_run, Launch("Ship")).is_empty());
    quiet.set_listening(true);

    let state = result(&mut quiet, "get_state", json!({}));
    assert_eq!(state["threads"], json!({"limit": 1, "in_use": [[1, 1]]}));
    assert_eq!(state["transitions"]["Double"]["firable"], true);
    assert_eq!(state["transitions"]["Double"]["waiting_for_thread"], true);
    assert_eq!(
        everything(&mut quiet, &quiet_run.ids),
        everything(&mut watched, &watched_run.ids)
    );

    // Ship lands: the thread is free, and both hosts tell Double no longer
    // waiting for it.
    let told = |lines: Vec<String>, ids: &[NetId]| -> Vec<Value> {
        lines
            .iter()
            .map(|line| serde_json::from_str(&alike(&timeless(line), ids)).expect("JSON"))
            .collect()
    };
    let watched_lines = told(make(&mut watched, &mut watched_run, Land), &watched_run.ids);
    let quiet_lines = told(make(&mut quiet, &mut quiet_run, Land), &quiet_run.ids);
    assert_eq!(quiet_lines, watched_lines);
    let double = enabled_told(&quiet_lines, None).expect("an enabled line")["Double"].clone();
    assert_eq!(double["waiting_for_thread"], false, "{quiet_lines:#?}");
    assert_eq!(
        everything(&mut quiet, &quiet_run.ids),
        everything(&mut watched, &watched_run.ids)
    );
}

#[test]
fn a_quiet_host_makes_no_lines_and_keeps_its_log_and_progress() {
    let mut watched = Host::new("doubler", doubler());
    let mut quiet = Host::new("doubler", doubler());
    quiet.set_listening(false);
    let changes: [fn(&mut Net, &mut Option<Firing>); 6] = [
        |net, _| {
            fire_and_wait(net, None).expect("the function does not fail");
        },
        |net, _| {
            fire_and_wait(net, None).expect("the function does not fail");
        },
        |net, _| {
            net.put(net.place_ref::<u32>("Inbox").expect("Inbox"), 5);
        },
        |net, _| {
            net.put(net.place_ref::<u32>("Bad").expect("Bad"), 1);
            let fail = net.transition_named("Fail").expect("Fail");
            assert!(fire_and_wait(net, fail).is_err());
        },
        |net, flight| {
            let double = net.transition_named("Double").expect("Double");
            *flight = net.fire(double).expect("Double is enabled");
        },
        |net, flight| {
            land(net, &flight.take().expect("in flight"));
        },
    ];
    let (mut watched_flight, mut quiet_flight) = (None, None);
    for change in changes {
        let (_, lines) = watched.change(|net| change(net, &mut watched_flight));
        assert!(!lines.is_empty());
        let (_, lines) = quiet.change(|net| change(net, &mut quiet_flight));
        assert!(lines.is_empty(), "{lines:#?}");
    }

    // Read while still quiet: the same as the host that told everything.
    let log = result(&mut quiet, "get_log", json!({}));
    let outcomes: Vec<&str> = log["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|entry| entry["outcome"].as_str().expect("an outcome"))
        .collect();
    assert_eq!(outcomes, ["landed", "landed", "failed", "landed"]);
    let state = result(&mut quiet, "get_state", json!({}));
    assert_eq!(
        state["progress"]["counts"],
        json!({"reserved": 4, "launched": 4, "landed": 3, "failed": 1})
    );
    assert_eq!(
        state["transitions"]["Double"]["counts"],
        json!({"reserved": 3, "launched": 3, "landed": 3, "failed": 0})
    );
    assert_eq!(
        state["transitions"]["Fail"]["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 0, "failed": 1})
    );
    let masked = |lines: Vec<String>| -> Vec<Value> {
        lines
            .iter()
            .map(|line| {
                let mut value: Value = serde_json::from_str(line).expect("every line is JSON");
                launchless(&mut value);
                value
            })
            .collect()
    };
    for method in ["get_state", "get_log"] {
        let request = json!({"id": "q", "method": method}).to_string();
        assert_eq!(
            masked(quiet.request(&request)),
            masked(watched.request(&request)),
            "{method}"
        );
    }
    assert_eq!(quiet.heartbeat(), watched.heartbeat());
}

// ----- HostServer --------------------------------------------------------------

#[test]
fn a_host_and_its_server_can_be_shared_between_threads() {
    fn shared<T: Send + Sync + 'static>() {}
    shared::<Host>();
    shared::<HostServer>();
}

/// A viewer on a real connection, reading whole lines.
struct Viewer {
    stream: TcpStream,
    reader: BufReader<TcpStream>,
}

impl Viewer {
    fn connect(server: &HostServer) -> Viewer {
        let stream = TcpStream::connect(server.local_addr()).expect("the server listens");
        stream
            .set_read_timeout(Some(Duration::from_millis(20)))
            .expect("a timeout");
        let reader = BufReader::new(stream.try_clone().expect("a second handle"));
        Viewer { stream, reader }
    }

    fn send(&mut self, id: &str, method: &str) {
        let line = json!({"id": id, "method": method}).to_string();
        writeln!(self.stream, "{line}").expect("the server reads");
    }

    /// The next line, serving the server while waiting for it.
    fn next(&mut self, server: &mut HostServer) -> Value {
        self.maybe_next(server, PATIENCE)
            .expect("a line within the test's patience")
    }

    /// The next line if one comes within `patience`.
    fn maybe_next(&mut self, server: &mut HostServer, patience: Duration) -> Option<Value> {
        let deadline = Instant::now() + patience;
        let mut line = String::new();
        loop {
            server.serve();
            match self.reader.read_line(&mut line) {
                Ok(0) => panic!("the server closed the connection"),
                Ok(_) if line.ends_with('\n') => {
                    return Some(serde_json::from_str(&line).expect("every line is JSON"));
                }
                // A timeout, perhaps part way through a line: keep reading.
                Ok(_) | Err(_) => {}
            }
            if Instant::now() >= deadline {
                return None;
            }
        }
    }
}

/// Serves until `viewers` are connected: the server never waits, so the test
/// serves it again and again, and gives up after [`PATIENCE`].
fn wait_for_viewers(server: &mut HostServer, viewers: usize) {
    let deadline = Instant::now() + PATIENCE;
    while server.viewers() != viewers {
        assert!(Instant::now() < deadline, "the viewers never arrived");
        server.serve();
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_viewer_attaches_reads_the_state_and_follows_the_program() {
    let mut server = HostServer::bind("127.0.0.1:0", "doubler", doubler()).expect("a free port");
    let mut viewer = Viewer::connect(&server);
    wait_for_viewers(&mut server, 1);

    viewer.send("1", "get_state");
    let state = viewer.next(&mut server);
    assert_eq!(state["id"], "1");
    assert_eq!(state["result"]["net"], "doubler");
    assert_eq!(state["result"]["marking_stamp"], 0);

    let fired = server.change(|net| fire_and_wait(net, None));
    assert!(fired.expect("the function does not fail").is_some());
    let line = viewer.next(&mut server);
    assert_eq!(line["method"], "launched");
    assert_eq!(line["params"]["firing"], 1);
    assert_eq!(line["params"]["marking_stamp"], 1);
    let line = viewer.next(&mut server);
    assert_eq!(line["method"], "landed");
    assert_eq!(line["params"]["firing"], 1);
    assert_eq!(line["params"]["marking_stamp"], 2);

    viewer.send("2", "step");
    let refused = viewer.next(&mut server);
    assert_eq!(refused["id"], "2");
    assert_eq!(refused["error"]["code"], "unsupported");
}

#[test]
fn a_viewer_hears_nothing_before_its_first_request_and_answers_are_its_own() {
    let mut server = HostServer::bind("127.0.0.1:0", "doubler", doubler()).expect("a free port");
    let mut first = Viewer::connect(&server);
    let mut second = Viewer::connect(&server);
    wait_for_viewers(&mut server, 2);

    first.send("1", "get_state");
    assert_eq!(first.next(&mut server)["id"], "1");

    // Only the first has asked anything: only it is told of the firing.
    server
        .change(|net| fire_and_wait(net, None))
        .expect("the function does not fail");
    assert_eq!(first.next(&mut server)["method"], "launched");
    assert_eq!(first.next(&mut server)["method"], "landed");

    // The second attaches late and reads the state as it is now. Lines
    // reach a viewer in the order they were sent, so its answer, the first
    // line it reads, shows that it was told nothing of the firing.
    second.send("1", "get_state");
    let state = second.next(&mut server);
    assert_eq!(state["id"], "1");
    assert_eq!(state["result"]["marking_stamp"], 2);
    // Its answer went to it alone: the first's next line answers the first.
    first.send("2", "get_state");
    assert_eq!(first.next(&mut server)["id"], "2");

    // From here both follow.
    server
        .change(|net| fire_and_wait(net, None))
        .expect("the function does not fail");
    for viewer in [&mut first, &mut second] {
        assert_eq!(viewer.next(&mut server)["method"], "launched");
        assert_eq!(viewer.next(&mut server)["method"], "landed");
    }
}

#[test]
fn a_viewer_that_leaves_is_forgotten_and_the_program_goes_on() {
    let mut server = HostServer::bind("127.0.0.1:0", "doubler", doubler()).expect("a free port");
    let mut viewer = Viewer::connect(&server);
    wait_for_viewers(&mut server, 1);
    viewer.send("1", "get_state");
    viewer.next(&mut server);

    drop(viewer);
    wait_for_viewers(&mut server, 0);
    server
        .change(|net| fire_and_wait(net, None))
        .expect("the function does not fail");
    assert_eq!(
        server.net().count(server.net().place_named("Out").unwrap()),
        1
    );
}

/// Whether `server`'s host is telling, as its `Debug` says.
fn listening(server: &HostServer) -> bool {
    let shown = format!("{server:?}");
    assert!(shown.contains("listening: "), "{shown}");
    shown.contains("listening: true")
}

/// Puts `n` in the doubler's `Inbox`.
fn put_in(server: &mut HostServer, n: u32) {
    server.change(|net| net.put(net.place_ref::<u32>("Inbox").expect("Inbox"), n));
}

/// Fires `Double` until `Inbox` is empty.
fn double_all(server: &mut HostServer) {
    server.change(|net| {
        while fire_and_wait(net, None)
            .expect("the function does not fail")
            .is_some()
        {}
    });
}

/// What a viewer that has just attached is told: the state after a long
/// unwatched run, then the next change, with the enabled set it read.
fn attach_and_follow(server: &mut HostServer, stamp: u64, fired: u64) {
    let mut viewer = Viewer::connect(server);
    wait_for_viewers(server, 1);
    // Connected and silent, it does not count as listening.
    assert!(!listening(server));

    viewer.send("1", "get_state");
    let state = viewer.next(server);
    assert_eq!(state["result"]["marking_stamp"], stamp);
    assert_eq!(state["result"]["progress"]["counts"]["landed"], fired);
    assert_eq!(state["result"]["marking"]["places"]["Out"]["count"], fired);
    assert_eq!(state["result"]["transitions"]["Double"]["enabled"], false);
    assert!(listening(server));

    // Double can fire again: it differs from what the viewer read, so the
    // viewer is told, although it is what the host knew before it was quiet.
    put_in(server, 9);
    let added = viewer.next(server);
    assert_eq!(added["method"], "added");
    assert_eq!(added["params"]["marking_stamp"], stamp + 1);
    let enabled = viewer.next(server);
    assert_eq!(enabled["method"], "enabled");
    assert_eq!(
        enabled["params"]["transitions"],
        json!({"Double": degree(1, false)})
    );

    drop(viewer);
    wait_for_viewers(server, 0);
    assert!(!listening(server));
}

#[test]
fn a_server_nobody_watches_is_quiet_until_a_viewer_asks_and_after_the_last_leaves() {
    let mut server = HostServer::bind("127.0.0.1:0", "doubler", doubler()).expect("a free port");
    assert!(!listening(&server));
    // A long run with nobody attached: a token in and a firing, many times
    // over, then Inbox emptied.
    for n in 0..500 {
        put_in(&mut server, n);
        server
            .change(|net| fire_and_wait(net, None))
            .expect("the function does not fail");
    }
    double_all(&mut server);
    // A put moves the stamp by one, a firing by two: launched and landed.
    attach_and_follow(&mut server, 1_504, 502);

    // Quiet again, and the next viewer is served as the first was.
    double_all(&mut server);
    attach_and_follow(&mut server, 1_507, 503);
}

/// A request line of exactly `bytes` bytes without its newline: a
/// `describe` padded with a parameter the method does not read.
fn padded(id: &str, bytes: usize) -> Vec<u8> {
    let head = format!(r#"{{"id": "{id}", "method": "describe", "params": {{"pad": ""#);
    let tail = r#""}}"#;
    let mut line = head.into_bytes();
    line.resize(bytes - tail.len(), b'y');
    line.extend_from_slice(tail.as_bytes());
    line.push(b'\n');
    line
}

#[test]
fn a_line_over_the_cap_or_not_utf8_is_invalid_params_and_the_viewer_is_served_on() {
    let cap = 4 << 20;
    let mut server = HostServer::bind("127.0.0.1:0", "doubler", doubler()).expect("a free port");
    let mut viewer = Viewer::connect(&server);
    wait_for_viewers(&mut server, 1);

    // One byte over the cap: skipped, never read, answered with no id.
    viewer.stream.write_all(&padded("1", cap + 1)).unwrap();
    let refused = viewer.next(&mut server);
    assert_eq!(refused["id"], "");
    assert_eq!(refused["error"]["code"], "invalid_params");
    assert_eq!(
        refused["error"]["message"],
        "a request line is at most 4194304 bytes long; a longer one was discarded unread"
    );
    // At the cap: read and answered.
    viewer.stream.write_all(&padded("2", cap)).unwrap();
    let answer = viewer.next(&mut server);
    assert_eq!(answer["id"], "2");
    assert!(answer.get("result").is_some(), "{answer}");

    // Not UTF-8, inside a string that would otherwise parse: refused, where
    // it was read with the byte replaced and answered as a request.
    viewer
        .stream
        .write_all(b"{\"id\": \"3\", \"method\": \"get_state\", \"params\": {\"x\": \"\xff\"}}\n")
        .unwrap();
    let refused = viewer.next(&mut server);
    assert_eq!(refused["id"], "");
    assert_eq!(refused["error"]["code"], "invalid_params");
    assert_eq!(refused["error"]["message"], "a request line must be UTF-8");

    viewer.send("4", "get_state");
    assert_eq!(viewer.next(&mut server)["id"], "4", "served on");
}

/// What forgetting such a firing changes, the records of dead inner nets
/// pruned again, the doubler cannot show: it carries no inner net.
#[test]
fn a_landing_the_program_drains_itself_is_told_to_nobody_and_not_logged() {
    let mut host = Host::new("doubler", doubler());
    let (firing, lines) = changed(&mut host, |net| {
        let double = net.transition_named("Double").expect("Double");
        net.fire(double)
            .expect("Double is enabled")
            .expect("named, so launched")
    });
    // Double is in flight, and not enabled until it lands.
    assert_eq!(methods(&lines), ["launched", "enabled"]);
    assert_eq!(
        lines[1]["params"]["transitions"],
        json!({"Double": degree(0, false)})
    );
    // The program lands it and takes the events itself: nobody is told.
    let (_, lines) = changed(&mut host, |net| {
        land(net, &firing);
        net.drain_events().for_each(drop);
    });
    assert!(lines.is_empty(), "{lines:#?}");

    // Double fires on the last number: nothing is enabled any more, which
    // is the set last told, at the launch; what is in use is not, since the
    // landing nobody was told of freed its thread.
    let (fired, lines) = changed(&mut host, |net| fire_and_wait(net, None));
    assert!(fired.expect("the function does not fail").is_some());
    assert_eq!(methods(&lines), ["launched", "landed", "enabled"]);
    assert_eq!(lines[0]["params"]["firing"], 2);
    assert_eq!(lines[1]["params"]["firing"], 2);
    assert_eq!(lines[2]["params"]["transitions"], json!({}));
    assert_eq!(lines[2]["params"]["threads"]["in_use"], json!([]));
    // The landing nobody was told of is not logged; the one after it is.
    let log = result(&mut host, "get_log", json!({}));
    let ids: Vec<&Value> = log["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|entry| &entry["firing"])
        .collect();
    assert_eq!(ids, [&json!(2)]);
}

/// A server of the doubler with `config`.
fn bound(config: HostServerConfig) -> HostServer {
    HostServer::bind_with("127.0.0.1:0", "doubler", doubler(), config).expect("a free port")
}

/// Serves `server` until the other end of `stream` closes it, reading and
/// dropping whatever comes first; panics after [`PATIENCE`].
fn until_closed(server: &mut HostServer, stream: &mut TcpStream) {
    stream
        .set_read_timeout(Some(Duration::from_millis(20)))
        .expect("a timeout");
    let deadline = Instant::now() + PATIENCE;
    let mut buffer = [0_u8; 4096];
    loop {
        server.serve();
        match std::io::Read::read(stream, &mut buffer) {
            Ok(0) => return,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
                ) =>
            {
                return;
            }
            Ok(_) | Err(_) => {}
        }
        assert!(Instant::now() < deadline, "the connection stayed open");
    }
}

#[test]
fn a_connection_past_the_viewer_cap_is_closed_and_one_may_join_once_another_leaves() {
    let mut config = HostServerConfig::default();
    config.max_viewers = 2;
    let mut server = bound(config);
    let mut first = Viewer::connect(&server);
    wait_for_viewers(&mut server, 1);
    let mut second = Viewer::connect(&server);
    wait_for_viewers(&mut server, 2);

    let mut third = TcpStream::connect(server.local_addr()).expect("the server listens");
    until_closed(&mut server, &mut third);
    assert_eq!(server.viewers(), 2);
    for (viewer, id) in [(&mut first, "1"), (&mut second, "2")] {
        viewer.send(id, "get_state");
        assert_eq!(viewer.next(&mut server)["id"], id, "served as ever");
    }

    // One leaves, and its place goes to the next to connect.
    drop(first);
    wait_for_viewers(&mut server, 1);
    let mut fourth = Viewer::connect(&server);
    wait_for_viewers(&mut server, 2);
    fourth.send("4", "get_state");
    assert_eq!(fourth.next(&mut server)["id"], "4");
}

#[test]
fn a_connection_that_makes_no_request_is_closed_after_the_handshake_timeout() {
    let mut config = HostServerConfig::default();
    config.idle_handshake_timeout = Duration::from_millis(100);
    let mut server = bound(config);
    let mut silent = TcpStream::connect(server.local_addr()).expect("the server listens");
    wait_for_viewers(&mut server, 1);
    // A line that is no request counts for nothing.
    writeln!(silent, "not a request").expect("the server reads");
    until_closed(&mut server, &mut silent);
    assert_eq!(server.viewers(), 0);
}

#[test]
fn a_viewer_that_reads_nothing_is_dropped_and_the_program_goes_on() {
    let mut b = NetBuilder::new();
    let notes = b.place::<String>("Notes");
    b.port(notes);
    b.transition(
        "Read",
        (TakeArc::new(notes).named("notes"),),
        (),
        |_: Lent<String>| {},
    );
    let mut config = HostServerConfig::default();
    config.writer_backlog_bytes = 64 << 10;
    let mut server =
        HostServer::bind_with("127.0.0.1:0", "notes", b.build().unwrap(), config).unwrap();
    let mut viewer = Viewer::connect(&server);
    wait_for_viewers(&mut server, 1);
    viewer.send("1", "get_state");
    viewer.next(&mut server);

    // The viewer reads no more. Each change tells of a token with a label
    // of a thousand characters, until what waits for the viewer passes the
    // cap, once the system's buffers are full.
    let note = "n".repeat(2_000);
    let deadline = Instant::now() + Duration::from_secs(60);
    while server.viewers() == 1 {
        assert!(Instant::now() < deadline, "the viewer was never dropped");
        server.change(|net| {
            let notes = net.place_ref::<String>("Notes").expect("Notes");
            net.put(notes, note.clone());
            fire_and_wait(net, None).expect("the function does not fail");
        });
        server.serve();
    }
    // The program went on all the while, and goes on.
    server.change(|net| {
        let notes = net.place_ref::<String>("Notes").expect("Notes");
        net.put(notes, note.clone());
    });
    assert_eq!(
        server
            .net()
            .count(server.net().place_named("Notes").unwrap()),
        1
    );
}

#[test]
fn the_heartbeat_comes_at_the_period_given() {
    let mut config = HostServerConfig::default();
    config.heartbeat_period = Duration::from_millis(50);
    let mut server = bound(config);
    assert_eq!(server.config().heartbeat_period, Duration::from_millis(50));
    let mut viewer = Viewer::connect(&server);
    wait_for_viewers(&mut server, 1);
    viewer.send("1", "get_state");
    viewer.next(&mut server);
    // The test's patience is well inside the default 30 seconds.
    let line = viewer
        .maybe_next(&mut server, PATIENCE)
        .expect("a heartbeat");
    assert_eq!(line["method"], "heartbeat");
    assert_eq!(line["params"]["marking_stamp"], 0);
}

#[test]
fn dropping_the_server_closes_every_connection_and_frees_the_port() {
    let mut server = bound(HostServerConfig::default());
    let address = server.local_addr();
    let mut admitted = Viewer::connect(&server);
    wait_for_viewers(&mut server, 1);
    admitted.send("1", "get_state");
    admitted.next(&mut server);
    // Connected, and never let in: given a moment, it waits among the
    // arrivals, and if the listener has not taken it by the drop, the
    // listener closes it when woken.
    let mut waiting = TcpStream::connect(address).expect("the server listens");
    std::thread::sleep(Duration::from_millis(100));

    drop(server);
    for stream in [&mut admitted.stream, &mut waiting] {
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .expect("a timeout");
        let mut rest = Vec::new();
        let read = std::io::Read::read_to_end(stream, &mut rest);
        assert!(
            !matches!(&read, Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
                || error.kind() == std::io::ErrorKind::TimedOut),
            "the connection stayed open: {read:?}"
        );
    }
    // The listener has stopped: the port can be bound again.
    std::net::TcpListener::bind(address).expect("the listener kept the port");
}

/// Dropping a server returns only once its listener has closed the port, so
/// that a second server binds the address at once. Many rounds, since a drop
/// that returned a moment before the port closed would be refused only now
/// and then.
#[test]
fn the_port_can_be_bound_again_when_the_drop_returns() {
    let mut address = bound(HostServerConfig::default()).local_addr();
    for round in 0..200 {
        let server =
            HostServer::bind_with(address, "doubler", doubler(), HostServerConfig::default())
                .unwrap_or_else(|error| panic!("round {round}: the port was kept: {error}"));
        address = server.local_addr();
        // Every other round with a viewer connected and never let in.
        let viewer = (round % 2 == 1).then(|| TcpStream::connect(address).expect("it listens"));
        drop(server);
        drop(viewer);
    }
}

/// The listener may be waiting to hand a connection over when the server is
/// dropped, with no room among the arrivals: the drop waits for the
/// listener, so it must not leave it waiting for room.
#[test]
fn a_drop_ends_with_the_listener_waiting_for_room_among_the_arrivals() {
    for _ in 0..20 {
        let mut config = HostServerConfig::default();
        config.arrival_queue_capacity = 1;
        let server = bound(config);
        let address = server.local_addr();
        // Never served: the first fills the arrivals, and the listener
        // waits to add the second.
        let viewers: Vec<TcpStream> = (0..4)
            .map(|_| TcpStream::connect(address).expect("it listens"))
            .collect();
        std::thread::sleep(Duration::from_millis(20));
        let (done, dropped) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(server);
            let _ = done.send(());
        });
        dropped
            .recv_timeout(PATIENCE)
            .expect("the drop never returned");
        drop(viewers);
        std::net::TcpListener::bind(address).expect("the listener kept the port");
    }
}
