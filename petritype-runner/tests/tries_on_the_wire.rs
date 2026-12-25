//! Declared tries on the wire (PROTOCOL.md §5.1, §5.2, §6.3, §7.1): every
//! transition's topology carries its tries and whether its failure switches
//! it off, and one of more than 1 try its wait; a try that fails is told
//! `try_failed`, the firing listed under its transition's `between_tries`;
//! its next is told `try_launched` once a call finds it due; a failure that
//! switches its transition off stops no started net; and `start` is refused
//! for a function the engine abandoned only where its transition is not
//! switched off when its firing fails.
//!
//! The clock is simulated and stands still, so that every instant is
//! exact; a transition function that must run out of its limit waits at a
//! gate, and real time, a `ManualTime`, is moved past the limit once it has
//! come there.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing, TransitionBuilder};
use petritype_runner::protocol::Request;
use petritype_runner::{Hosting, Input, LoadError, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

/// 2027-01-15T08:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// What a declined charge fails with.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// `Till`: `Orders -Charge-> Paid`, `Charge` declining the calls `plan`
/// says, in order, then charging, of `tries` tries and switched off when
/// its firing fails where `switched_off`; and `Refunds -Refund-> Paid`, a
/// refund waiting, of priority below `Charge`'s.
fn till(plan: &[bool], tries: u32, switched_off: bool) -> Result<Net, LoadError> {
    till_with(plan, tries, switched_off, |_| {})
}

/// [`till`], `Charge` declared further by `declare`.
fn till_with(
    plan: &[bool],
    tries: u32,
    switched_off: bool,
    declare: impl FnOnce(&mut TransitionBuilder<'_>),
) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let orders = b.place::<u32>("Orders");
    let refunds = b.place::<u32>("Refunds");
    let paid = b.place::<u32>("Paid");
    for place in [orders, refunds, paid] {
        b.serializable(place);
    }
    b.port(orders);
    b.seed(orders, [1]);
    b.seed(refunds, [2]);
    let plan = Arc::new(Mutex::new(plan.iter().copied().collect::<VecDeque<bool>>()));
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid"),),
        move |order: Lent<u32>| {
            if plan.lock().unwrap().pop_front().unwrap_or(true) {
                Ok((*order,))
            } else {
                Err(Declined)
            }
        },
    );
    charge
        .tries(tries)
        .switched_off_when_failed(switched_off)
        .priority(1.0);
    declare(&mut charge);
    b.transition(
        "Refund",
        (TakeArc::new(refunds).named("refund"),),
        (paid.named("paid"),),
        |refund: Lent<u32>| (*refund,),
    );
    Ok(b.build()?)
}

/// A net parameter whose `Clone` panics once after `breaks` is set.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Recipe {
    #[serde(skip)]
    breaks: Arc<std::sync::atomic::AtomicBool>,
}

impl Clone for Recipe {
    fn clone(&self) -> Recipe {
        assert!(
            !self.breaks.swap(false, std::sync::atomic::Ordering::SeqCst),
            "the recipe would not copy"
        );
        Recipe {
            breaks: Arc::clone(&self.breaks),
        }
    }
}

/// `Orders -Charge-> Paid`, `Charge` inline, of 3 tries, reading the
/// parameter `recipe`, and declining its first call as it sets the recipe
/// to break at its next copy: the copy its next try reads as it launches.
fn brittle_till() -> Result<Net, LoadError> {
    let breaks = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let arm = Arc::clone(&breaks);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    for place in [orders, paid] {
        b.serializable(place);
    }
    b.port(orders);
    b.seed(orders, [1]);
    b.param("recipe", Recipe { breaks });
    let calls = std::sync::atomic::AtomicU32::new(0);
    b.transition(
        "Charge",
        (
            TakeArc::new(orders).named("order"),
            petritype::Param::<Recipe>::named("recipe"),
        ),
        (paid.named("paid"),),
        move |order: Lent<u32>, _: Recipe| {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                arm.store(true, std::sync::atomic::Ordering::SeqCst);
                return Err(Declined);
            }
            Ok((*order,))
        },
    )
    .inline()
    .tries(3);
    Ok(b.build()?)
}

/// The real-time limit of `Dry` in `kiln`.
const DRYING: Duration = Duration::from_millis(10);

/// `Rack -Dry-> Shelf`, whose transition function waits at `gate`, with a
/// real-time limit of 10 ms on `hand` and what `declare` declares on it;
/// and `Clay -Pour-> Shelf`.
fn kiln(
    gate: &Gate,
    hand: &ManualTime,
    declare: impl FnOnce(&mut TransitionBuilder<'_>),
) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let rack = b.place::<String>("Rack");
    let clay = b.place::<String>("Clay");
    let shelf = b.place::<String>("Shelf");
    for place in [rack, clay, shelf] {
        b.serializable(place);
    }
    b.seed(rack, ["Teapot".to_owned()]);
    b.seed(clay, ["Jug".to_owned()]);
    let gate = gate.clone();
    let mut dry = b.transition(
        "Dry",
        (TakeArc::new(rack).named("pot"),),
        (shelf.named("pot").passing_on("pot"),),
        move |pot: Lent<String>| {
            gate.pass();
            (pot.pass_on(),)
        },
    );
    dry.real_time_limit(DRYING);
    declare(&mut dry);
    b.transition(
        "Pour",
        (TakeArc::new(clay).named("pot"),),
        (shelf.named("pot").passing_on("pot"),),
        |pot: Lent<String>| (pot.pass_on(),),
    );
    Ok(b.build()?)
}

/// An owner over the nets of this file, loaded with `net`.
struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    /// The real time the kilns read.
    hand: ManualTime,
    next: u64,
    follow: bool,
}

impl H {
    fn loading(net: &str) -> H {
        let gate = Gate::new();
        let hand = ManualTime::new(nine());
        let (held, declared) = ((gate.clone(), hand.clone()), (gate.clone(), hand.clone()));
        let unwaiting = (gate.clone(), hand.clone());
        let mut owner = Owner::new(
            vec![
                NetEntry::new("till", |_| till(&[false, true], 3, false)),
                NetEntry::new("closing-till", |_| till(&[false], 1, true)),
                // `till`, `Charge` inline, whose firing must land within half
                // a second of its launch on the net's clock: the deadline
                // passes before the next try, a second after the first. A
                // started net idles, and an `advance` wakes it.
                NetEntry::new("late-till", |_| {
                    till_with(&[false, true], 3, false, |charge| {
                        charge
                            .inline()
                            .net_time_deadline(Timing::after(Duration::from_millis(500)));
                    })
                })
                .hosting(Hosting::Continuous),
                NetEntry::new("kiln", move |_| kiln(&held.0, &held.1, |_| {})),
                NetEntry::new("switching-kiln", move |_| {
                    kiln(&declared.0, &declared.1, |dry| {
                        dry.switched_off_when_failed(true);
                    })
                }),
                NetEntry::new("unwaiting-kiln", move |_| {
                    kiln(&unwaiting.0, &unwaiting.1, |dry| {
                        dry.tries(2).wait_between_tries(Timing::wait_function(
                            "never",
                            (),
                            |_: SystemTime, _: u32| None,
                        ));
                    })
                }),
                NetEntry::new("polishing", |_| polishing()).hosting(Hosting::Continuous),
                NetEntry::new("brittle-till", |_| brittle_till()),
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
        let lines = h.send(
            "load",
            json!({"net": net, "threads": 4,
                   "clock": {"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"}}),
        );
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let input = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        lines(settle(&mut self.owner, &self.wakes, input, self.follow))
    }

    /// Fires `Dry`, waits for its transition function to come to the gate,
    /// so that it has begun, moves real time on to its limit, and feeds the
    /// tick that fails its firing: the lines of both, in order.
    fn fire_dry_out_of_time(&mut self) -> Vec<Value> {
        let follow = std::mem::replace(&mut self.follow, false);
        let mut told = self.send("fire", json!({"transition": "Dry"}));
        self.follow = follow;
        self.gate.arrivals(1);
        self.hand.move_on(DRYING);
        told.extend(lines(settle(
            &mut self.owner,
            &self.wakes,
            Input::Tick,
            true,
        )));
        told
    }

    fn state(&mut self) -> Value {
        self.send("get_state", json!({}))[0]["result"].clone()
    }

    /// The line of `lines` told as `method`.
    fn told<'a>(lines: &'a [Value], method: &str) -> &'a Value {
        lines
            .iter()
            .find(|line| line["method"] == method)
            .unwrap_or_else(|| panic!("no {method} in {lines:#?}"))
    }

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

#[test]
fn the_topology_tells_tries_and_each_try_is_told() {
    let mut h = H::loading("till");
    let state = h.state();
    let transitions = &state["topology"]["transitions"];
    assert_eq!(transitions[0]["name"], "Charge");
    assert_eq!(
        (
            &transitions[0]["tries"],
            &transitions[0]["switched_off_when_failed"],
            &transitions[0]["wait_between_tries"]
        ),
        (
            &json!(3),
            &json!(false),
            &json!({"function": "doubling", "length": 1.0})
        )
    );
    assert_eq!(
        (
            &transitions[1]["tries"],
            &transitions[1]["switched_off_when_failed"]
        ),
        (&json!(1), &json!(false))
    );
    assert!(transitions[1].get("wait_between_tries").is_none());

    // The fire waits for the end; on a clock that stands still it answers
    // with the firing between tries.
    let lines = h.send("fire", json!({"transition": "Charge", "wait": true}));
    let methods = H::methods(&lines);
    let launched = methods
        .iter()
        .position(|method| method == "launched")
        .unwrap();
    let tried = methods
        .iter()
        .position(|method| method == "try_failed")
        .unwrap();
    assert!(launched < tried, "{methods:?}");
    assert!(!methods.contains(&"failed".to_owned()), "{methods:?}");
    let try_failed = &H::told(&lines, "try_failed")["params"];
    assert_eq!(
        (
            &try_failed["firing"],
            &try_failed["transition"],
            &try_failed["try_number"],
            &try_failed["kind"],
            &try_failed["next_try_at"]
        ),
        (
            &json!(1),
            &json!("Charge"),
            &json!(1),
            &json!("transition_function"),
            &json!("2027-01-15T08:00:01.000Z")
        )
    );
    assert!(try_failed.get("abandoned").is_none());
    let answer = lines.last().unwrap();
    assert_eq!(
        answer["result"]["firings"],
        json!([{"firing": 1, "transition": "Charge"}]),
        "{answer}"
    );

    let state = h.state();
    let charge = &state["transitions"]["Charge"];
    assert_eq!(charge["in_flight"], json!([]));
    let between = &charge["between_tries"];
    assert_eq!(between.as_array().unwrap().len(), 1, "{charge}");
    assert_eq!(
        (
            &between[0]["firing"],
            &between[0]["try_number"],
            &between[0]["next_try_at"]
        ),
        (&json!(1), &json!(1), &json!("2027-01-15T08:00:01.000Z"))
    );
    assert_eq!(between[0]["tokens"][0]["arc"], "order");
    assert_eq!(state["clock"]["next_due"], "2027-01-15T08:00:01.000Z");
    // A launch naming it is refused: it launches when its try is due.
    let refused = h.send("launch", json!({"firing": 1}));
    let error = &refused.last().unwrap()["error"];
    assert_eq!(error["code"], "not_reserved", "{refused:#?}");
    assert!(
        error["message"].as_str().unwrap().ends_with(
            "firing 1 of net \"till\" is between tries, its next try due at \
             2027-01-15T08:00:01.000Z; it launches then, not on request"
        ),
        "{error}"
    );

    // Once due, a call that lands and fails firings launches the try.
    h.send("advance", json!({}));
    let lines = h.send("step", json!({}));
    let try_launched = &H::told(&lines, "try_launched")["params"];
    assert_eq!(
        (
            &try_launched["firing"],
            &try_launched["try_number"],
            &try_launched["launched_at"]
        ),
        (&json!(1), &json!(2), &json!("2027-01-15T08:00:01.000Z"))
    );
    let methods = H::methods(&lines);
    assert!(methods.contains(&"landed".to_owned()), "{methods:?}");
    let charge = &h.state()["transitions"]["Charge"];
    assert_eq!(charge["between_tries"], json!([]));
    assert_eq!(
        charge["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 1, "failed": 0})
    );
}

#[test]
fn a_started_net_carries_on_past_a_failure_that_switches_off() {
    let mut h = H::loading("closing-till");
    let lines = h.send("start", json!({}));
    let methods = H::methods(&lines);
    let failed = methods
        .iter()
        .position(|method| method == "failed")
        .unwrap();
    assert_eq!(methods[failed + 1], "switched", "{methods:?}");
    assert_eq!(
        H::told(&lines, "switched")["params"]["switched_on"],
        json!(false)
    );
    let stopped = &H::told(&lines, "execution_stopped")["params"];
    assert_eq!(stopped["reason"], "no_enabled_transitions", "{methods:?}");
    let state = h.state();
    assert_eq!(state["transitions"]["Refund"]["counts"]["landed"], 1);
    assert_eq!(state["transitions"]["Charge"]["switched_on"], false);
}

/// A function the engine abandoned refuses `start` where its transition is
/// not switched off when its firing fails; where it is, the run starts,
/// waits for its return and carries on.
#[test]
fn start_follows_the_declaration_of_an_abandoned_function() {
    for (net, declared) in [("kiln", false), ("switching-kiln", true)] {
        let mut h = H::loading(net);
        let lines = h.fire_dry_out_of_time();
        assert_eq!(
            H::told(&lines, "failed")["params"]["kind"],
            "timed_out",
            "{net}"
        );
        h.follow = false;
        let lines = h.send("start", json!({}));
        if declared {
            assert_eq!(
                lines.last().unwrap()["result"]["status"],
                "started",
                "{net}"
            );
            assert!(
                !H::methods(&lines).contains(&"launched".to_owned()),
                "{net}: nothing launches while the function runs"
            );
            h.follow = true;
            h.wakes.all_taken();
            h.gate.open();
            h.wakes.take(1);
            let lines = lines_of(&mut h);
            let methods = H::methods(&lines);
            let returned = methods
                .iter()
                .position(|method| method == "function_returned")
                .unwrap_or_else(|| panic!("{net}: {methods:?}"));
            let launched = methods
                .iter()
                .position(|method| method == "launched")
                .unwrap();
            assert!(returned < launched, "{net}: {methods:?}");
            assert_eq!(
                H::told(&lines, "execution_stopped")["params"]["reason"],
                "no_enabled_transitions",
                "{net}"
            );
        } else {
            assert_eq!(
                lines.last().unwrap()["error"]["code"],
                "function_still_running",
                "{net}"
            );
            h.gate.open();
        }
    }
}

/// A try out of time with a try left, whose wait then answers no instant,
/// fails its firing as `net_function`; its function, abandoned, is listed
/// as `timed_out`, which is why it was let go.
#[test]
fn a_function_abandoned_before_its_wait_failed_is_listed_as_timed_out() {
    let mut h = H::loading("unwaiting-kiln");
    let lines = h.fire_dry_out_of_time();
    assert_eq!(H::told(&lines, "failed")["params"]["kind"], "net_function");
    let abandoned = &h.state()["abandoned"];
    assert_eq!(abandoned.as_array().map(Vec::len), Some(1), "{abandoned}");
    assert_eq!(
        (&abandoned[0]["transition"], &abandoned[0]["kind"]),
        (&json!("Dry"), &json!("timed_out")),
        "{abandoned}"
    );
    h.gate.open();
}

/// The lines the return of a transition function held at the gate causes,
/// and those that follow.
fn lines_of(h: &mut H) -> Vec<Value> {
    lines(settle(&mut h.owner, &h.wakes, Input::Returned, h.follow))
}

/// `Rough -Polish-> Shelf -Pack-> Crate`: `Polish` inline, of 2 tries and
/// switched off when its firing fails, failing the first coat of every pot
/// and every coat of a cracked one; `Pack` inline and waiting for its
/// launch. The pieces of the workshop that show tries (PROTOCOL.md §11).
fn polishing() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let rough = b.place::<String>("Rough");
    let shelf = b.place::<String>("Shelf");
    let crated = b.place::<String>("Crate");
    for place in [rough, shelf, crated] {
        b.serializable(place);
    }
    b.exposed();
    let coated: Arc<Mutex<Vec<String>>> = Arc::default();
    b.transition(
        "Pack",
        (TakeArc::new(shelf).named("pot"),),
        (crated.named("pot").passing_on("pot"),),
        |pot: Lent<String>| (pot.pass_on(),),
    )
    .inline()
    .waits_for_launch();
    b.transition(
        "Polish",
        (TakeArc::new(rough).named("pot"),),
        (shelf.named("pot").passing_on("pot"),),
        move |pot: Lent<String>| {
            let mut coated = coated.lock().unwrap();
            if pot.starts_with("Cracked") || !coated.contains(&*pot) {
                coated.push((*pot).clone());
                return Err(Declined);
            }
            Ok((pot.pass_on(),))
        },
    )
    .inline()
    .tries(2)
    .switched_off_when_failed(true);
    Ok(b.build()?)
}

/// The workshop's tries as its recording shows them (PROTOCOL.md §11,
/// `12_failures`): a first coat fails and the fire answers with the firing
/// between tries; `advance` brings the try due and launches nothing; a step
/// launches it before anything new; a running net launches a try once the
/// clock reads it, and carries on, idle, past a last try that switches its
/// transition off.
#[test]
fn a_running_net_tries_again_and_carries_on() {
    let mut h = H::loading("polishing");
    let lines = h.send("inject", json!({"place": "Rough", "token": "Bowl"}));
    assert_eq!(H::methods(&lines), ["added", "enabled", "result"]);
    let lines = h.send("fire", json!({"transition": "Polish"}));
    assert_eq!(
        H::methods(&lines),
        ["launched", "try_failed", "enabled", "result"]
    );
    assert_eq!(
        lines[3]["result"]["firings"],
        json!([{"firing": 1, "transition": "Polish"}])
    );
    assert_eq!(
        h.send("advance", json!({"by": 2})).last().unwrap()["error"]["code"],
        "due_first"
    );
    assert_eq!(
        H::methods(&h.send("advance", json!({}))),
        ["clock", "result"]
    );
    let lines = h.send("step", json!({}));
    assert_eq!(
        H::methods(&lines),
        ["try_launched", "landed", "reserved", "result"]
    );
    assert_eq!(
        lines[3]["result"],
        json!({"firings": [], "reserved": [{"firing": 2, "transition": "Pack"}],
               "marking_stamp": lines[3]["result"]["marking_stamp"], "running": false, "running_stamp": 0})
    );
    assert_eq!(H::methods(&h.send("start", json!({}))), ["result", "idle"]);
    let lines = h.send("inject", json!({"place": "Rough", "token": "Cracked bowl"}));
    assert_eq!(
        H::methods(&lines),
        [
            "added",
            "enabled",
            "result",
            "launched",
            "try_failed",
            "enabled",
            "idle"
        ]
    );
    assert_eq!(
        lines[6]["params"]["next_due"],
        json!("2027-01-15T08:00:02.000Z")
    );
    let lines = h.send("advance", json!({}));
    assert_eq!(
        H::methods(&lines),
        [
            "clock",
            "result",
            "try_launched",
            "failed",
            "switched",
            "idle"
        ]
    );
    assert!(lines[5]["params"].get("next_due").is_none());
    let state = h.state();
    assert_eq!(state["running"], true);
    assert_eq!(state["transitions"]["Polish"]["switched_on"], false);
}

/// A try whose copy of a net parameter panics as it launches fails its
/// firing there, whatever tries remain: `failed` of kind `parameter_copy`,
/// the panic's words and then the try it last failed, the order put back,
/// no `try_launched`, and the call that found the try due answers.
#[test]
fn a_parameter_copy_that_panics_as_a_try_launches_is_told_failed() {
    let mut h = H::loading("brittle-till");
    let lines = h.send("fire", json!({"transition": "Charge"}));
    assert_eq!(
        H::methods(&lines),
        ["launched", "try_failed", "enabled", "result"]
    );
    h.send("advance", json!({}));
    let lines = h.send("step", json!({}));
    let methods = H::methods(&lines);
    assert!(!methods.contains(&"try_launched".to_owned()), "{methods:?}");
    let failed = &H::told(&lines, "failed")["params"];
    assert_eq!(
        (
            &failed["firing"],
            &failed["kind"],
            &failed["error"],
            &failed["put_back"]
        ),
        (
            &json!(1),
            &json!("parameter_copy"),
            &json!("panicked: the recipe would not copy; its try had failed: declined"),
            &json!([{"arc": "order", "place": "Orders", "id": "0"}])
        ),
        "{lines:#?}"
    );
    assert!(lines.last().unwrap().get("result").is_some(), "{lines:#?}");
    let charge = &h.state()["transitions"]["Charge"];
    assert_eq!(charge["between_tries"], json!([]));
    assert_eq!(charge["counts"]["failed"], 1, "{charge}");
}

/// A started net stopped by such a failure says so in the same words, the
/// try it last failed after the panic.
#[test]
fn a_parameter_copy_that_panics_as_a_try_launches_stops_a_started_net_with_the_try_after_it() {
    let mut h = H::loading("brittle-till");
    let fired = h.send("fire", json!({"transition": "Charge"}));
    assert_eq!(H::told(&fired, "try_failed")["params"]["error"], "declined");
    h.send("advance", json!({}));
    let lines = h.send("start", json!({}));
    let told = "panicked: the recipe would not copy; its try had failed: declined";
    let failed = &H::told(&lines, "failed")["params"];
    assert_eq!(
        (&failed["kind"], &failed["error"]),
        (&json!("parameter_copy"), &json!(told))
    );
    let stopped = &H::told(&lines, "execution_stopped")["params"];
    assert_eq!(
        (
            &stopped["reason"],
            &stopped["error_type"],
            &stopped["message"]
        ),
        (&json!("transition_failed"), &json!("error"), &json!(told)),
        "{lines:#?}"
    );
}

/// What `late-till`'s deadline says, passed between tries, and the try
/// after it.
const BETWEEN_TRIES: &str = "firing 1 of transition \"Charge\" had not landed by its net-time \
                             deadline, 2027-01-15T08:00:00.500Z: it was between tries, and its \
                             next try never runs; its try had failed: declined";

/// The deadline passes while the firing waits between tries: `failed`
/// tells it, `deadline_passed`, then the try as its `try_failed` told it,
/// found by a step or by a started net; and the started net stops with the
/// same words.
#[test]
fn a_deadline_between_tries_is_told_with_the_try_it_ended_after_it() {
    for start in [false, true] {
        let mut h = H::loading("late-till");
        let lines = if start {
            let started = h.send("start", json!({}));
            assert!(
                H::methods(&started).contains(&"try_failed".to_owned()),
                "{started:#?}"
            );
            h.send("advance", json!({}))
        } else {
            h.send("fire", json!({"transition": "Charge", "wait": true}));
            h.send("advance", json!({}));
            h.send("step", json!({}))
        };
        let failed = &H::told(&lines, "failed")["params"];
        assert_eq!(
            (&failed["kind"], &failed["error"]),
            (&json!("deadline_passed"), &json!(BETWEEN_TRIES)),
            "start {start}"
        );
        if start {
            let stopped = &H::told(&lines, "execution_stopped")["params"];
            assert_eq!(
                (&stopped["error_type"], &stopped["message"]),
                (&json!("error"), &json!(BETWEEN_TRIES))
            );
        }
    }
}

/// A cancel by the firing's id ends it between tries: `failed` tells the
/// cancel, `cancelled`, then the try as its `try_failed` told it, and so
/// does the answer to the cancel.
#[test]
fn a_cancel_between_tries_is_told_with_the_try_it_ended_after_it() {
    let mut h = H::loading("till");
    let fired = h.send("fire", json!({"transition": "Charge", "wait": true}));
    assert!(
        H::methods(&fired).contains(&"try_failed".to_owned()),
        "{fired:#?}"
    );
    let lines = h.send("cancel", json!({"firing": 1}));
    let told = "the firing was cancelled before it landed; its try had failed: declined";
    let failed = &H::told(&lines, "failed")["params"];
    assert_eq!(
        (&failed["kind"], &failed["error"]),
        (&json!("cancelled"), &json!(told))
    );
    let answer = lines.last().unwrap();
    assert_eq!(answer["result"]["firings"][0]["error"], told, "{answer}");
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

/// What is left of the firing between tries of [`waiting_till`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum Left {
    /// Its next try, a second on.
    Try,
    /// Its net-time deadline, a second on, its transition switched off.
    SwitchedOff,
    /// Nothing timed, its transition switched off; and `Ring`, timed 30
    /// seconds on.
    Ring,
}

/// A till whose `Charge`, inline, of 2 tries, declines its first call: its
/// next try a second after, or, but with [`Left::Try`], ten seconds after,
/// its deadline a second after its launch with [`Left::SwitchedOff`]. With
/// [`Left::Ring`], `Ring` as well, timed 30 seconds after it is enabled.
fn waiting_till(clock: Clock, left: Left) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(clock);
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    for place in [orders, paid] {
        b.serializable(place);
    }
    b.seed(orders, [1]);
    let calls = std::sync::atomic::AtomicU32::new(0);
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid"),),
        move |order: Lent<u32>| {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                return Err(Declined);
            }
            Ok((*order,))
        },
    );
    charge.inline().tries(2);
    if left != Left::Try {
        charge.wait_between_tries(Timing::after(Duration::from_secs(10)));
    }
    if left == Left::SwitchedOff {
        charge.net_time_deadline(Timing::after(Duration::from_secs(1)));
    }
    if left == Left::Ring {
        let bell = b.place::<u32>("Bell");
        b.seed(bell, [1]);
        b.transition(
            "Ring",
            (TakeArc::new(bell).named("bell"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .timing(Timing::after(Duration::from_secs(30)));
    }
    Ok(b.build()?)
}

/// A started net that waits for the clock as the library's net says
/// (`Net::waiting`) runs on as the library's run does: with a firing
/// between tries whose next try is due later, or whose transition is
/// switched off and whose deadline is later, or with a timed transition
/// due later beside a firing whose transition is switched off. On a clock
/// that stands still it stops `waiting` for the clock, with `next_due` that
/// instant; on one that moves it runs on, its timer set for that instant,
/// and at the wake launches the try, fails the firing or fires `Ring`,
/// and only then stops, after `Ring` `waiting` for the switch.
#[test]
fn a_started_net_waits_for_the_clock_where_the_librarys_run_sleeps() {
    for left in [Left::Try, Left::SwitchedOff, Left::Ring] {
        for moves in [false, true] {
            waits_for_the_clock_when_started(left, moves);
        }
    }
}

/// One case of
/// [`a_started_net_waits_for_the_clock_where_the_librarys_run_sleeps`].
fn waits_for_the_clock_when_started(left: Left, moves: bool) {
    let case = format!("{left:?}, moves {moves}");
    let hand = ManualTime::new(nine());
    let source = hand.clone();
    let mut owner = Owner::new(
        vec![NetEntry::new("till", move |_| {
            waiting_till(Clock::real().source(source.clone()), left)
        })],
        Default::default(),
        Duration::from_secs(30),
    );
    let wakes = Wakes::of(&mut owner);
    let send = |owner: &mut Owner, method: &str, params: Value| {
        let input = Input::Request(Request {
            id: method.into(),
            method: method.into(),
            params,
        });
        lines(settle(owner, &wakes, input, false))
    };
    // Loaded with no clock, the net goes by the real clock on the source its
    // own read, moved by hand.
    let mut load = json!({"net": "till", "threads": 4});
    if !moves {
        load["clock"] = json!({"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"});
    }
    let loaded = send(&mut owner, "load", load);
    assert_eq!(
        loaded.last().unwrap()["result"]["status"],
        "loaded",
        "{case}"
    );
    let charge = json!({"transition": "Charge"});
    let fired = send(&mut owner, "fire", charge.clone());
    assert!(
        H::methods(&fired).contains(&"try_failed".to_owned()),
        "{case}: {fired:#?}"
    );
    if left != Left::Try {
        let switched = send(&mut owner, "switch_off", charge);
        assert!(
            switched.last().unwrap().get("result").is_some(),
            "{case}: {switched:#?}"
        );
    }
    let (due, after) = if left == Left::Ring {
        ("2027-01-15T08:00:30.000Z", Duration::from_secs(30))
    } else {
        ("2027-01-15T08:00:01.000Z", Duration::from_secs(1))
    };
    let state = send(&mut owner, "get_state", json!({}));
    assert_eq!(state[0]["result"]["clock"]["next_due"], due, "{case}");
    let started = send(&mut owner, "start", json!({}));
    let stopped = started
        .iter()
        .find(|line| line["method"] == "execution_stopped");
    if !moves {
        assert_eq!(
            stopped.map(|line| {
                let params = &line["params"];
                (
                    &params["reason"],
                    &params["next_due"],
                    &params["waiting"]["kind"],
                    &params["waiting"]["at"],
                )
            }),
            Some((&json!("waiting"), &json!(due), &json!("clock"), &json!(due))),
            "{case}: {started:#?}"
        );
        return;
    }
    assert!(stopped.is_none(), "{case}: it runs on: {started:#?}");
    assert_eq!(owner.wake_in(), Some(after), "{case}: woken at the instant");
    hand.move_on(after);
    let woken = lines(settle(&mut owner, &wakes, Input::Tick, false));
    let methods = H::methods(&woken);
    let told = |method: &str| methods.iter().position(|told| told == method);
    let stopped = told("execution_stopped").map(|at| &woken[at]["params"]);
    let (what, reason) = match left {
        Left::Try => ("try_launched", "no_enabled_transitions"),
        Left::SwitchedOff => ("failed", "transition_failed"),
        // The firing between tries, its transition switched off, waits for
        // its switch once `Ring` has fired.
        Left::Ring => ("launched", "waiting"),
    };
    assert!(
        told(what).is_some_and(|at| Some(at) < told("execution_stopped")),
        "{case}: {woken:#?}"
    );
    assert_eq!(
        stopped.map(|stopped| &stopped["reason"]),
        Some(&json!(reason)),
        "{case}: {woken:#?}"
    );
    if left == Left::Ring {
        assert_eq!(
            stopped.map(|stopped| (&stopped["waiting"]["kind"], &stopped["waiting"]["firing"])),
            Some((&json!("switch"), &json!(1))),
            "{case}: {woken:#?}"
        );
    }
}

/// What is due by a run's `until`, a second on, in [`due_by`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum DueBy {
    /// `Ring`, inline, timed a second on.
    Ring,
    /// The deadline of a firing of `Charge` between tries, its next try
    /// ten seconds on.
    Deadline,
    /// The next try of a firing of `Charge`.
    Try,
    /// The real-time limit of `Dry`, of 10 ms, whose function waits at
    /// `gate`.
    Limit,
}

/// `Orders`, one order, and `Paid`, and on them the transition `due` says,
/// on `clock`.
fn due_by(clock: Clock, due: DueBy, gate: Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(clock);
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    for place in [orders, paid] {
        b.serializable(place);
    }
    b.seed(orders, [1]);
    let order = || (TakeArc::new(orders).named("order"),);
    let paid = || (paid.named("paid"),);
    match due {
        DueBy::Ring => {
            b.transition("Ring", order(), paid(), |order: Lent<u32>| (*order,))
                .inline()
                .timing(Timing::after(Duration::from_secs(1)));
        }
        DueBy::Limit => {
            b.transition("Dry", order(), paid(), move |order: Lent<u32>| {
                gate.pass();
                (*order,)
            })
            .real_time_limit(Duration::from_millis(10));
        }
        DueBy::Deadline | DueBy::Try => {
            let calls = std::sync::atomic::AtomicU32::new(0);
            let mut charge = b.transition("Charge", order(), paid(), move |order: Lent<u32>| {
                if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    return Err(Declined);
                }
                Ok((*order,))
            });
            charge.inline().tries(2);
            if due == DueBy::Deadline {
                charge
                    .wait_between_tries(Timing::after(Duration::from_secs(10)))
                    .net_time_deadline(Timing::after(Duration::from_secs(1)));
            }
        }
    }
    Ok(b.build()?)
}

/// A started net given `until` does what is due by then on a clock that
/// moves as on one that stands still, and stops the same way: a timed
/// transition due at `until` fires and the run stops `until_reached`; a
/// firing between tries fails at its deadline, or launches its try, due
/// there; a transition function past its real-time limit fails its
/// firing. On a clock that moves, the runner's timer goes off at `until`,
/// which the test moves the clock's source on to.
#[test]
fn a_started_net_does_what_is_due_by_its_until() {
    for due in [DueBy::Ring, DueBy::Deadline, DueBy::Try, DueBy::Limit] {
        let told: Vec<Vec<String>> = [false, true]
            .into_iter()
            .map(|moves| started_until(due, moves))
            .collect();
        let expected: &[&str] = match due {
            DueBy::Ring => &["launched", "landed", "stopped until_reached"],
            DueBy::Deadline => &["failed deadline_passed", "stopped transition_failed"],
            DueBy::Try => &["try_launched", "landed", "stopped until_reached"],
            DueBy::Limit => &["launched", "failed timed_out", "stopped transition_failed"],
        };
        assert_eq!(told[0], expected, "{due:?}, on a clock that stands still");
        assert_eq!(told[1], expected, "{due:?}, on a clock that moves");
    }
}

/// What a net of [`due_by`] tells, in short, once started until a second
/// on, on a clock that moves where `moves`: launches, landings, failures
/// and the stop.
fn started_until(due: DueBy, moves: bool) -> Vec<String> {
    let case = format!("{due:?}, moves {moves}");
    let hand = ManualTime::new(nine());
    let gate = Gate::new();
    let (source, held) = (hand.clone(), gate.clone());
    let mut owner = Owner::new(
        vec![NetEntry::new("till", move |_| {
            due_by(Clock::real().source(source.clone()), due, held.clone())
        })],
        Default::default(),
        Duration::from_secs(30),
    );
    let wakes = Wakes::of(&mut owner);
    let send = |owner: &mut Owner, method: &str, params: Value| {
        let input = Input::Request(Request {
            id: method.into(),
            method: method.into(),
            params,
        });
        lines(settle(owner, &wakes, input, false))
    };
    // Loaded with no clock, the net goes by the real clock on the source its
    // own read, moved by hand.
    let mut load = json!({"net": "till", "threads": 4});
    if !moves {
        load["clock"] = json!({"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"});
    }
    let loaded = send(&mut owner, "load", load);
    assert_eq!(
        loaded.last().unwrap()["result"]["status"],
        "loaded",
        "{case}"
    );
    if matches!(due, DueBy::Deadline | DueBy::Try) {
        let fired = send(&mut owner, "fire", json!({"transition": "Charge"}));
        assert!(
            H::methods(&fired).contains(&"try_failed".to_owned()),
            "{case}: {fired:#?}"
        );
    }
    let mut told = send(
        &mut owner,
        "start",
        json!({"until": "2027-01-15T08:00:01.000Z"}),
    );
    if due == DueBy::Limit {
        gate.arrivals(1);
    }
    let stopped = |told: &[Value]| {
        told.iter()
            .any(|line| line["method"] == "execution_stopped")
    };
    if !stopped(&told) {
        assert_eq!(
            owner.wake_in(),
            Some(if due == DueBy::Limit {
                Duration::from_millis(10)
            } else {
                Duration::from_secs(1)
            }),
            "{case}: woken at the instant"
        );
        hand.move_on(Duration::from_secs(1));
        told.extend(lines(settle(&mut owner, &wakes, Input::Tick, false)));
    }
    gate.open();
    told.iter()
        .filter_map(|line| {
            let params = &line["params"];
            match line["method"].as_str()? {
                method @ ("launched" | "try_launched" | "landed") => Some(method.to_owned()),
                "failed" => Some(format!("failed {}", params["kind"].as_str().unwrap())),
                "execution_stopped" => {
                    Some(format!("stopped {}", params["reason"].as_str().unwrap()))
                }
                _ => None,
            }
        })
        .collect()
}

/// A firing between tries in a net inside the loaded one wakes the runner
/// when its next try is due, on a clock that moves, whether or not the net
/// is started, and the wake launches the try there, as it lands what has
/// returned in every net with a firing in flight or between tries.
#[test]
fn a_try_inside_the_loaded_net_launches_at_the_runners_wake() {
    let hand = petritype::ManualTime::new(nine());
    let source = hand.clone();
    let mut owner = Owner::new(
        vec![NetEntry::new("tills", move |_| {
            let mut b = NetBuilder::new();
            b.clock(Clock::real().source(source.clone()));
            let tills = b.place_nested::<Net>("Tills");
            b.seed(tills, [till(&[false, true], 2, false)?]);
            Ok(b.build()?)
        })],
        Default::default(),
        Duration::from_secs(30),
    );
    let wakes = Wakes::of(&mut owner);
    let send = |owner: &mut Owner, id: &str, method: &str, params: Value| {
        lines(settle(
            owner,
            &wakes,
            Input::Request(Request {
                id: id.into(),
                method: method.into(),
                params,
            }),
            false,
        ))
    };
    let loaded = send(
        &mut owner,
        "1",
        "load",
        json!({"net": "tills", "threads": 4}),
    );
    assert_eq!(loaded.last().unwrap()["result"]["status"], "loaded");
    let fired = send(&mut owner, "2", "fire", json!({}));
    assert!(
        nested_methods(&fired).contains(&"try_failed".to_owned()),
        "{fired:#?}"
    );
    assert_eq!(
        owner.wake_in(),
        Some(Duration::from_secs(1)),
        "woken at the next try, not started"
    );
    // The fire waited for the first try's transition function and landed
    // its return. The function's thread tells of the return after handing
    // over its result, which may be after the fire answered: waited for
    // here, so that the next return heard is the second try's.
    wakes.take(1);
    hand.move_on(Duration::from_secs(1));
    let woken = lines(owner.handle(Input::Tick));
    assert_eq!(
        nested_methods(&woken).first().map(String::as_str),
        Some("try_launched"),
        "{woken:#?}"
    );
    // The try's transition function runs on a thread of its own; its return
    // wakes the runner, which lands it in the net inside.
    wakes.take(1);
    let landed = lines(owner.handle(Input::Returned));
    assert!(
        nested_methods(&landed).contains(&"landed".to_owned()),
        "{landed:#?}"
    );
}

/// Every `threads` `lines` tell, as threads in use: each count over its
/// share, summed.
fn threads_in_use_told(lines: &[Value]) -> Vec<f64> {
    fn each(value: &Value, out: &mut Vec<f64>) {
        match value {
            Value::Object(fields) => {
                if let (Some(_), Some(Value::Array(in_use))) =
                    (fields.get("limit"), fields.get("in_use"))
                {
                    out.push(
                        in_use
                            .iter()
                            .map(|pair| pair[1].as_f64().unwrap() / pair[0].as_f64().unwrap())
                            .sum(),
                    );
                }
                fields.values().for_each(|field| each(field, out));
            }
            Value::Array(items) => items.iter().for_each(|item| each(item, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    lines.iter().for_each(|line| each(line, &mut out));
    out
}

/// A try due in a net inside launches at the runner's wake only where it
/// fits the loaded net's thread limit, counted over the whole tree.
/// Loaded with one thread, `Work`, held at a gate, holds it when the next
/// try of `Charge` comes due in the net at `Tills`: the wake leaves the try
/// waiting and tells nothing above the one thread. Once `Work` has
/// returned, the wake that lands it launches the try.
#[test]
fn a_try_inside_waits_at_the_runners_wake_for_a_thread_of_the_tree() {
    let hand = ManualTime::new(nine());
    let source = hand.clone();
    let gate = Gate::new();
    let held = gate.clone();
    let mut owner = Owner::new(
        vec![NetEntry::new("busy-tills", move |_| {
            let mut inner = NetBuilder::new();
            let orders = inner.place::<u32>("Orders");
            let paid = inner.place::<u32>("Paid");
            inner.seed(orders, [1]);
            let calls = std::sync::atomic::AtomicBool::new(false);
            inner
                .transition(
                    "Charge",
                    (TakeArc::new(orders).named("order"),),
                    (paid.named("paid"),),
                    move |order: Lent<u32>| {
                        if calls.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            Ok((*order,))
                        } else {
                            Err(Declined)
                        }
                    },
                )
                .tries(2);
            let mut b = NetBuilder::new();
            b.clock(Clock::real().source(source.clone()));
            let tills = b.place_nested::<Net>("Tills");
            let work_in = b.place::<u32>("WorkIn");
            let out = b.place::<u32>("Out");
            b.seed(tills, [inner.build()?]);
            b.seed(work_in, [1]);
            let held = held.clone();
            b.transition(
                "Work",
                (TakeArc::new(work_in).named("job"),),
                (out.named("done"),),
                move |job: Lent<u32>| {
                    held.pass();
                    (*job,)
                },
            );
            Ok(b.build()?)
        })],
        Default::default(),
        Duration::from_secs(30),
    );
    let wakes = Wakes::of(&mut owner);
    let mut next = 0;
    let mut send = |owner: &mut Owner, method: &str, params: Value| {
        next += 1;
        lines(settle(
            owner,
            &wakes,
            Input::Request(Request {
                id: next.to_string(),
                method: method.into(),
                params,
            }),
            false,
        ))
    };
    let mut told = send(
        &mut owner,
        "load",
        json!({"net": "busy-tills", "threads": 1}),
    );
    assert_eq!(told.last().unwrap()["result"]["status"], "loaded");
    let fired = send(&mut owner, "fire", json!({}));
    assert!(
        nested_methods(&fired).contains(&"try_failed".to_owned()),
        "{fired:#?}"
    );
    told.extend(fired);
    // The first call's thread tells of its return after the fire landed it.
    wakes.take(1);
    told.extend(send(&mut owner, "fire", json!({"transition": "Work"})));
    gate.arrivals(1);
    assert_eq!(
        owner.wake_in(),
        Some(Duration::from_secs(1)),
        "woken at the next try"
    );

    hand.move_on(Duration::from_secs(1));
    let woken = lines(owner.handle(Input::Tick));
    assert!(
        !nested_methods(&woken).contains(&"try_launched".to_owned()),
        "the try waits for the tree's one thread: {woken:#?}"
    );
    told.extend(woken);
    let state = send(&mut owner, "get_state", json!({}));
    assert_eq!(
        state[0]["result"]["threads"]["in_use"],
        json!([[1, 1]]),
        "{state:#?}"
    );

    gate.open();
    wakes.take(1);
    let landed = lines(owner.handle(Input::Returned));
    assert_eq!(
        landed
            .iter()
            .find(|line| line["method"] == "landed")
            .map(|line| &line["params"]["transition"]),
        Some(&json!("Work")),
        "{landed:#?}"
    );
    assert!(
        nested_methods(&landed).contains(&"try_launched".to_owned()),
        "the wake that lands Work launches the try: {landed:#?}"
    );
    told.extend(landed);
    wakes.take(1);
    let charged = lines(owner.handle(Input::Returned));
    assert!(
        nested_methods(&charged).contains(&"landed".to_owned()),
        "{charged:#?}"
    );
    told.extend(charged);
    let in_use = threads_in_use_told(&told);
    assert!(!in_use.is_empty());
    assert!(
        in_use.iter().all(|&told| told <= 1.0),
        "nothing told above the one thread: {in_use:?}"
    );
}

/// The loaded net of [`a_wake_lands_in_every_net_before_it_launches_a_try_due`]:
/// `Retry -Again-> Done`, `Again` of two tries, its first call declining,
/// and `Retry` empty; and in the place `Tills` a net whose `Charge`, of two
/// tries, declines its first call and holds its second at `gate`. Each
/// function runs on a thread, and real time is `hand`.
fn retrying_tills(gate: &Gate, hand: &ManualTime) -> Result<Net, LoadError> {
    let mut inner = NetBuilder::new();
    let orders = inner.place::<u32>("Orders");
    let paid = inner.place::<u32>("Paid");
    inner.seed(orders, [1]);
    let calls = std::sync::atomic::AtomicBool::new(false);
    let held = gate.clone();
    inner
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
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let tills = b.place_nested::<Net>("Tills");
    let retry = b.place::<u32>("Retry");
    let done = b.place::<u32>("Done");
    for place in [retry, done] {
        b.serializable(place);
    }
    b.port(retry);
    b.seed(tills, [inner.build()?]);
    let calls = std::sync::atomic::AtomicBool::new(false);
    b.transition(
        "Again",
        (TakeArc::new(retry).named("order"),),
        (done.named("done"),),
        move |order: Lent<u32>| {
            if calls.swap(true, std::sync::atomic::Ordering::SeqCst) {
                Ok((*order,))
            } else {
                Err(Declined)
            }
        },
    )
    .tries(2);
    Ok(b.build()?)
}

/// A wake lands what has returned in every net of the tree before it
/// launches the tries due, so that a try in the loaded net launches on the
/// thread a landing in a net inside gives back, in the same wake. Loaded
/// with one thread: `Charge`'s second try, in the net at `Tills`, holds it
/// at a gate, and `Again`'s second try comes due in the loaded net and
/// waits. The wake at `Charge`'s return lands it and then launches `Again`'s
/// try, though it looks at the loaded net before the net inside.
#[test]
fn a_wake_lands_in_every_net_before_it_launches_a_try_due() {
    let hand = ManualTime::new(nine());
    let gate = Gate::new();
    let (held, source) = (gate.clone(), hand.clone());
    let mut owner = Owner::new(
        vec![NetEntry::new("retrying-tills", move |_| {
            retrying_tills(&held, &source)
        })],
        Default::default(),
        Duration::from_secs(30),
    );
    let wakes = Wakes::of(&mut owner);
    let mut next = 0;
    let mut send = |owner: &mut Owner, method: &str, params: Value| {
        next += 1;
        lines(settle(
            owner,
            &wakes,
            Input::Request(Request {
                id: next.to_string(),
                method: method.into(),
                params,
            }),
            false,
        ))
    };
    let mut told = send(
        &mut owner,
        "load",
        json!({"net": "retrying-tills", "threads": 1}),
    );
    assert_eq!(told.last().unwrap()["result"]["status"], "loaded");
    // The turn falls to the net inside, whose `Charge` declines within it.
    let fired = send(&mut owner, "fire", json!({}));
    assert!(
        nested_methods(&fired).contains(&"try_failed".to_owned()),
        "{fired:#?}"
    );
    told.extend(fired);
    wakes.take(1);
    hand.move_on(Duration::from_millis(500));
    told.extend(send(
        &mut owner,
        "inject",
        json!({"place": "Retry", "token": 2}),
    ));
    told.extend(send(&mut owner, "fire", json!({"transition": "Again"})));
    wakes.take(1);
    let declined = lines(owner.handle(Input::Returned));
    assert!(
        H::methods(&declined).contains(&"try_failed".to_owned()),
        "{declined:#?}"
    );
    told.extend(declined);

    // `Charge`'s try comes due first and takes the one thread.
    hand.move_on(Duration::from_millis(500));
    let woken = lines(owner.handle(Input::Tick));
    assert!(
        nested_methods(&woken).contains(&"try_launched".to_owned()),
        "{woken:#?}"
    );
    told.extend(woken);
    gate.arrivals(1);
    hand.move_on(Duration::from_millis(500));
    let woken = lines(owner.handle(Input::Tick));
    assert!(
        !H::methods(&woken).contains(&"try_launched".to_owned()),
        "Again's try waits for the one thread: {woken:#?}"
    );
    told.extend(woken);

    gate.open();
    wakes.take(1);
    let landed = lines(owner.handle(Input::Returned));
    let order: Vec<String> = landed
        .iter()
        .filter_map(|line| match line["method"].as_str() {
            Some("nested") => Some(format!("nested {}", line["params"]["event"]["method"])),
            Some(method @ ("try_launched" | "landed")) => Some(method.to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        ["nested \"landed\"", "try_launched"],
        "Charge landed inside, then Again's try took the thread it gave back: {landed:#?}"
    );
    told.extend(landed);
    wakes.take(1);
    let again = lines(owner.handle(Input::Returned));
    assert_eq!(H::told(&again, "landed")["params"]["transition"], "Again");
    told.extend(again);
    let in_use = threads_in_use_told(&told);
    assert!(!in_use.is_empty());
    assert!(
        in_use.iter().all(|&told| told <= 1.0),
        "nothing told above the one thread: {in_use:?}"
    );
}

/// A started net whose only work left is a firing in flight in a passive
/// place's net runs on until that firing lands, as the library's run waits
/// for every firing in flight in its tree, and then stops at rest. `Charge`,
/// of two tries, the second held at a gate, is reserved in the net at
/// `Desk`, shelved with it into `Shelf`, passive, and launched there; its
/// first call declines, the clock is advanced to its next try, and the
/// runner's wake launches that try. Started then, the net launches nothing,
/// and goes on until the try lands.
#[test]
fn a_started_net_runs_on_while_a_firing_in_a_passive_place_s_net_is_in_flight() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut owner = Owner::new(
        vec![NetEntry::new("shelved-till", move |_| {
            let mut inner = NetBuilder::new();
            let orders = inner.place::<u32>("Orders");
            let paid = inner.place::<u32>("Paid");
            inner.seed(orders, [1]);
            let calls = std::sync::atomic::AtomicBool::new(false);
            let held = held.clone();
            inner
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
                .tries(2)
                .waits_for_launch();
            let mut b = NetBuilder::new();
            let desk = b.place_nested::<Net>("Desk");
            let shelf = b.place_nested::<Net>("Shelf");
            b.seed(desk, [inner.build()?]);
            b.transition(
                "Shelve",
                (TakeArc::new(desk).named("till"),),
                (shelf.named("till").passing_on("till"),),
                |till: Lent<Net>| (till.pass_on(),),
            );
            let mut net = b.build()?;
            net.set_stepping(shelf.id(), petritype::Stepping::Passive)
                .unwrap();
            Ok(net)
        })],
        Default::default(),
        Duration::from_secs(30),
    );
    let wakes = Wakes::of(&mut owner);
    let mut next = 0;
    let mut send = |owner: &mut Owner, method: &str, params: Value| {
        next += 1;
        lines(settle(
            owner,
            &wakes,
            Input::Request(Request {
                id: next.to_string(),
                method: method.into(),
                params,
            }),
            false,
        ))
    };
    let loaded = send(
        &mut owner,
        "load",
        json!({"net": "shelved-till", "threads": 4,
               "clock": {"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"}}),
    );
    assert_eq!(loaded.last().unwrap()["result"]["status"], "loaded");
    let reserved = send(&mut owner, "fire", json!({}));
    assert!(
        nested_methods(&reserved).contains(&"reserved".to_owned()),
        "{reserved:#?}"
    );
    let shelved = send(
        &mut owner,
        "fire",
        json!({"transition": "Shelve", "wait": true}),
    );
    assert_eq!(shelved[0]["method"], "launched", "{shelved:#?}");
    wakes.take(1);
    let state = send(&mut owner, "get_state", json!({}));
    let state = state
        .iter()
        .find(|line| line["result"].get("marking").is_some())
        .expect("the state");
    let till =
        state["result"]["marking"]["places"]["Shelf"]["tokens"][0]["nets"][0]["nested_id"].clone();
    assert!(till.is_string(), "{state:#?}");
    let launched = send(
        &mut owner,
        "launch",
        json!({"transition": "Charge", "nested_id": till}),
    );
    assert!(
        nested_methods(&launched).contains(&"try_failed".to_owned()),
        "{launched:#?}"
    );
    // The first call's thread tells of its return after the launch landed
    // it.
    wakes.take(1);
    let advanced = send(&mut owner, "advance", json!({}));
    assert!(
        advanced.last().unwrap().get("result").is_some(),
        "{advanced:#?}"
    );
    let woken = lines(owner.handle(Input::Tick));
    assert!(
        nested_methods(&woken).contains(&"try_launched".to_owned()),
        "{woken:#?}"
    );
    gate.arrivals(1);

    let started = send(&mut owner, "start", json!({}));
    assert!(
        started
            .iter()
            .all(|line| line["method"] != "execution_stopped"),
        "the try in flight in the shelf's net keeps the net going: {started:#?}"
    );
    wakes.all_taken();
    gate.open();
    wakes.take(1);
    let landed = lines(settle(&mut owner, &wakes, Input::Returned, false));
    assert!(
        nested_methods(&landed).contains(&"landed".to_owned()),
        "{landed:#?}"
    );
    let stopped = landed
        .iter()
        .find(|line| line["method"] == "execution_stopped")
        .unwrap_or_else(|| panic!("at rest once it lands: {landed:#?}"));
    assert_eq!(stopped["params"]["reason"], "no_enabled_transitions");
}

/// A net whose place `Desk` holds a till: its `Charge`, of 2 tries and
/// the higher priority, declines its first call, and its `Approve` waits
/// for its launch, with two forms to approve and room for both at once. The
/// net's own `Work` takes the one token of `WorkIn` and waits at `held`.
/// Where `half`, `Work` and `Approve` each count half a thread, `Approve`
/// on a thread of its own; otherwise `Approve` is inline and `Work` counts
/// a whole thread. `Charge` always counts a whole one.
fn busy_desk(held: &Gate, half: bool) -> Result<Net, LoadError> {
    let mut inner = NetBuilder::new();
    let orders = inner.place::<u32>("Orders");
    let paid = inner.place::<u32>("Paid");
    let forms = inner.place::<u32>("Forms");
    let approved = inner.place::<u32>("Approved");
    inner.seed(orders, [1]);
    inner.seed(forms, [1, 2]);
    let calls = std::sync::atomic::AtomicBool::new(false);
    inner
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            move |order: Lent<u32>| {
                if calls.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    Ok((*order,))
                } else {
                    Err(Declined)
                }
            },
        )
        .tries(2)
        .priority(1.0);
    let mut approve = inner.transition(
        "Approve",
        (TakeArc::new(forms).named("form"),),
        (approved.named("approved").passing_on("form"),),
        |form: Lent<u32>| (form.pass_on(),),
    );
    approve.waits_for_launch().auto_concurrency(2);
    if half {
        approve.per_thread(2);
    } else {
        approve.inline();
    }
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let work_in = b.place::<u32>("WorkIn");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner.build()?]);
    b.seed(work_in, [1]);
    let held = held.clone();
    let mut work = b.transition(
        "Work",
        (TakeArc::new(work_in).named("job"),),
        (out.named("done"),),
        move |job: Lent<u32>| {
            held.pass();
            (*job,)
        },
    );
    if half {
        work.per_thread(2);
    }
    Ok(b.build()?)
}

/// An owner loaded with [`busy_desk`], with every line it has told and the
/// till's nested id.
struct Desk {
    owner: Owner,
    wakes: Wakes,
    told: Vec<Value>,
    till: Value,
    next: u64,
}

impl Desk {
    /// Loaded with one thread and a simulated clock that stands still, and
    /// brought to where `Charge`'s next try is due in the till and waits
    /// for a thread: its first call declined within an unnamed `fire`,
    /// `Approve` reserved by `reservations` more, `Work` launched and held
    /// at `gate`, the clock advanced to the next try, and the wake that
    /// leaves the try waiting.
    fn at_a_try_due(gate: &Gate, half: bool, reservations: usize) -> Desk {
        let held = gate.clone();
        let mut owner = Owner::new(
            vec![NetEntry::new("busy-desk", move |_| busy_desk(&held, half))],
            Default::default(),
            Duration::from_secs(30),
        );
        let wakes = Wakes::of(&mut owner);
        let mut desk = Desk {
            owner,
            wakes,
            told: Vec::new(),
            till: Value::Null,
            next: 0,
        };
        let loaded = desk.send(
            "load",
            json!({"net": "busy-desk", "threads": 1,
                   "clock": {"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"}}),
        );
        assert_eq!(loaded.last().unwrap()["result"]["status"], "loaded");
        let fired = desk.send("fire", json!({}));
        assert!(
            nested_methods(&fired).contains(&"try_failed".to_owned()),
            "{fired:#?}"
        );
        // The first call's thread tells of its return after the fire
        // landed it.
        desk.wakes.take(1);
        for _ in 0..reservations {
            let reserved = desk.send("fire", json!({}));
            assert!(
                nested_methods(&reserved).contains(&"reserved".to_owned()),
                "{reserved:#?}"
            );
        }
        let worked = desk.send("fire", json!({"transition": "Work"}));
        assert_eq!(worked[0]["method"], "launched", "{worked:#?}");
        gate.arrivals(1);
        let advanced = desk.send("advance", json!({}));
        assert!(
            advanced.last().unwrap().get("result").is_some(),
            "{advanced:#?}"
        );
        let woken = desk.handle(Input::Tick);
        assert!(
            !nested_methods(&woken).contains(&"try_launched".to_owned()),
            "the wake leaves the try waiting for the tree's thread: {woken:#?}"
        );
        let state = desk.send("get_state", json!({}));
        desk.till =
            state[0]["result"]["marking"]["places"]["Desk"]["tokens"][0]["nets"][0]["nested_id"]
                .clone();
        assert!(desk.till.is_string(), "{state:#?}");
        desk
    }

    fn handle(&mut self, input: Input) -> Vec<Value> {
        let lines = lines(self.owner.handle(input));
        self.told.extend(lines.iter().cloned());
        lines
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let lines = lines(settle(
            &mut self.owner,
            &self.wakes,
            Input::Request(Request {
                id: self.next.to_string(),
                method: method.into(),
                params,
            }),
            false,
        ));
        self.told.extend(lines.iter().cloned());
        lines
    }

    /// The threads in use, and how many of `Charge`'s firings are
    /// between tries, as the states say them.
    fn in_use_and_between(&mut self) -> (Value, usize) {
        let result = |lines: Vec<Value>| {
            lines
                .into_iter()
                .find_map(|line| line.get("result").cloned())
                .expect("the state")
        };
        let outer = result(self.send("get_state", json!({})));
        let till = self.till.clone();
        let inner = result(self.send("get_state", json!({"nested_id": till})));
        (
            outer["threads"]["in_use"].clone(),
            inner["transitions"]["Charge"]["between_tries"]
                .as_array()
                .map_or(0, Vec::len),
        )
    }

    /// Lets `Work` go, lands it and the try its landing frees a thread for,
    /// and checks that no line told more in use than the one thread.
    fn finish(mut self, gate: &Gate) {
        gate.open();
        self.wakes.take(1);
        let landed = self.handle(Input::Returned);
        assert!(
            nested_methods(&landed).contains(&"try_launched".to_owned()),
            "the wake that lands Work launches the try: {landed:#?}"
        );
        self.wakes.take(1);
        let charged = self.handle(Input::Returned);
        assert!(
            nested_methods(&charged).contains(&"landed".to_owned()),
            "{charged:#?}"
        );
        let in_use = threads_in_use_told(&self.told);
        assert!(!in_use.is_empty());
        assert!(
            in_use.iter().all(|&told| told <= 1.0),
            "nothing told above the one thread: {in_use:?}"
        );
    }
}

/// A `cancel` and a `launch` addressed to a net inside launch the tries due
/// there only where they fit the loaded net's thread limit, counted over
/// the whole tree, as the runner's wake does. Loaded with one thread,
/// `Work` holds it; `Charge`'s next try is due in the net at `Desk`. A
/// cancel of one reservation of `Approve` there, and a launch of the
/// other, inline, each leave the try waiting and tell nothing above the
/// one thread. Once `Work` lands, the try launches.
#[test]
fn a_cancel_or_a_launch_inside_launches_a_try_there_only_within_the_tree_s_thread_limit() {
    let gate = Gate::new();
    let mut desk = Desk::at_a_try_due(&gate, false, 2);
    let till = desk.till.clone();

    let cancelled = desk.send(
        "cancel",
        json!({"transition": "Approve", "nested_id": till}),
    );
    assert_eq!(
        cancelled.last().unwrap()["result"]["firings"][0]["status"],
        "failed",
        "{cancelled:#?}"
    );
    assert!(
        !nested_methods(&cancelled).contains(&"try_launched".to_owned()),
        "the cancel leaves the try waiting: {cancelled:#?}"
    );
    assert_eq!(desk.in_use_and_between(), (json!([[1, 1]]), 1));

    let launched = desk.send(
        "launch",
        json!({"transition": "Approve", "nested_id": till}),
    );
    assert_eq!(
        launched.last().unwrap()["result"]["firings"][0]["status"],
        "landed",
        "{launched:#?}"
    );
    assert!(
        !nested_methods(&launched).contains(&"try_launched".to_owned()),
        "the launch leaves the try waiting: {launched:#?}"
    );
    assert_eq!(desk.in_use_and_between(), (json!([[1, 1]]), 1));
    desk.finish(&gate);
}

/// A `launch` addressed to a net inside, whose firing runs and lands
/// within the request, launches a try due there as its firing lands only
/// where the try fits the loaded net's thread limit, counted over the
/// whole tree. Loaded with one thread, `Work` holds half of it;
/// `Charge`'s next try, which needs a whole thread, is due in the net at
/// `Desk`. `Approve`, half a thread, launches there and lands, and the try
/// still waits.
#[test]
fn a_launch_inside_launches_no_try_there_past_the_tree_s_thread_limit_as_its_firing_lands() {
    let gate = Gate::new();
    let mut desk = Desk::at_a_try_due(&gate, true, 1);
    let till = desk.till.clone();

    let launched = desk.send(
        "launch",
        json!({"transition": "Approve", "nested_id": till}),
    );
    assert_eq!(
        launched.last().unwrap()["result"]["firings"][0]["status"],
        "landed",
        "{launched:#?}"
    );
    assert!(
        !nested_methods(&launched).contains(&"try_launched".to_owned()),
        "the try waits for a whole thread: {launched:#?}"
    );
    // `Approve`'s thread tells of its return after the launch landed it.
    desk.wakes.take(1);
    assert_eq!(desk.in_use_and_between(), (json!([[2, 1]]), 1));
    desk.finish(&gate);
}

/// A net whose place `Desk` holds a till: its `Charge`, of 2 tries, declines
/// its first call, and its second waits at `second`; its `Approve`, inline,
/// waits for its launch, with one form to approve.
fn paying_desk(second: &Gate) -> Result<Net, LoadError> {
    let mut inner = NetBuilder::new();
    let orders = inner.place::<u32>("Orders");
    let paid = inner.place::<u32>("Paid");
    let forms = inner.place::<u32>("Forms");
    let approved = inner.place::<u32>("Approved");
    inner.seed(orders, [1]);
    inner.seed(forms, [1]);
    let calls = std::sync::atomic::AtomicBool::new(false);
    let second = second.clone();
    inner
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            move |order: Lent<u32>| {
                if calls.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    second.pass();
                    Ok((*order,))
                } else {
                    Err(Declined)
                }
            },
        )
        .tries(2);
    inner
        .transition(
            "Approve",
            (TakeArc::new(forms).named("form"),),
            (approved.named("approved").passing_on("form"),),
            |form: Lent<u32>| (form.pass_on(),),
        )
        .waits_for_launch()
        .inline();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner.build()?]);
    Ok(b.build()?)
}

/// A try that a `cancel` or a `launch` addressed to a net inside launches
/// there wakes the runner when its transition function returns, as every
/// return does (PROTOCOL.md §6.3), and the wake lands it. Loaded on a
/// clock that stands still, `Charge`'s next try is due in the till at
/// `Desk` and `Approve` reserved there; the request launches the try, whose
/// function waits at a gate until the runner has answered.
#[test]
fn a_try_a_request_inside_launches_wakes_the_runner_when_its_function_returns() {
    for method in ["cancel", "launch"] {
        let second = Gate::new();
        let held = second.clone();
        let mut owner = Owner::new(
            vec![NetEntry::new("paying-desk", move |_| paying_desk(&held))],
            Default::default(),
            Duration::from_secs(30),
        );
        let wakes = Wakes::of(&mut owner);
        let mut desk = Desk {
            owner,
            wakes,
            told: Vec::new(),
            till: Value::Null,
            next: 0,
        };
        let loaded = desk.send(
            "load",
            json!({"net": "paying-desk", "threads": 1,
                   "clock": {"kind": "simulated", "start": "2027-01-15T08:00:00.000Z"}}),
        );
        assert_eq!(loaded.last().unwrap()["result"]["status"], "loaded");
        let fired = desk.send("fire", json!({}));
        assert!(
            nested_methods(&fired).contains(&"try_failed".to_owned()),
            "{method}: {fired:#?}"
        );
        // The first call's thread tells of its return after the fire
        // landed it.
        desk.wakes.take(1);
        let reserved = desk.send("fire", json!({}));
        assert!(
            nested_methods(&reserved).contains(&"reserved".to_owned()),
            "{method}: {reserved:#?}"
        );
        let advanced = desk.send("advance", json!({}));
        assert!(
            advanced.last().unwrap().get("result").is_some(),
            "{method}: {advanced:#?}"
        );
        let state = desk.send("get_state", json!({}));
        let till =
            state[0]["result"]["marking"]["places"]["Desk"]["tokens"][0]["nets"][0]["nested_id"]
                .clone();
        assert!(till.is_string(), "{method}: {state:#?}");

        let asked = desk.send(method, json!({"transition": "Approve", "nested_id": till}));
        assert!(
            nested_methods(&asked).contains(&"try_launched".to_owned()),
            "{method}: the request launches the try due: {asked:#?}"
        );
        second.arrivals(1);
        desk.wakes.all_taken();
        second.open();
        desk.wakes.take(1);
        let landed = desk.handle(Input::Returned);
        assert!(
            nested_methods(&landed).contains(&"landed".to_owned()),
            "{method}: the wake lands the try: {landed:#?}"
        );
    }
}

/// A `fire`, a `launch` or a `cancel` that names a transition the net does
/// not have is refused after what every such call does first
/// (`rules/firing.md` 2): `Charge`'s try, due, launches and lands, and what
/// that changed is told, before the refusal.
#[test]
fn a_request_naming_no_transition_launches_the_try_due_before_it_is_refused() {
    for method in ["fire", "launch", "cancel"] {
        let mut h = H::loading("till");
        h.send("fire", json!({"transition": "Charge", "wait": true}));
        h.send("advance", json!({}));
        let lines = h.send(method, json!({"transition": "Nowhere"}));
        let told = H::methods(&lines);
        assert_eq!(
            told[..3],
            ["try_launched", "enabled", "unknown_transition"],
            "{method}: {told:?}"
        );
        assert_eq!(lines[0]["params"]["transition"], "Charge");
        // With nothing due it tells nothing beside.
        let again = h.send(method, json!({"transition": "Nowhere"}));
        assert_eq!(H::methods(&again), ["unknown_transition"], "{method}");
    }
}
