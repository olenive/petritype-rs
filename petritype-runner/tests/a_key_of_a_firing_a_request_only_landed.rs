//! Which answer tells a key that failed as a firing ended (PROTOCOL.md
//! §13.1). An answer that waits for the firing does, whatever call landed
//! it; a request whose call only landed it is answered as usual, and tells
//! only a key its own change failed; a key no answer waits for is told by a
//! `key_failed` notification, and a running net stops on it, after the
//! answers. Each names the innermost of the keys it tells.
//!
//! `Bays` holds two bays, keyed by their crates, the key function noting
//! what it was asked and panicking for a bay the test names. In the first,
//! `Load` fails its first try, the next due [`WAIT`] later, on a clock the
//! test moves by hand, so that whatever call comes first then lands it.
//! `Pack` is reserved in each bay. `Ring` and `Wrap`, which is reserved, of
//! the net around change no bay. No test waits by time.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use petritype::control::Control;
use petritype::{Clock, Event, Filter, Inside, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Hosting, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Wakes, settle};

/// How long `Load` waits between its tries.
const WAIT: Duration = Duration::from_secs(60);

/// What the key functions were asked, in order, and those that panic.
#[derive(Clone, Default)]
struct Keys {
    asked: Arc<Mutex<Vec<String>>>,
    fails: Arc<Mutex<Vec<&'static str>>>,
}

impl Keys {
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// From here on the keys of `named` panic.
    fn breaks(&self, named: &[&'static str]) {
        self.asked();
        *self.fails.lock().unwrap_or_else(PoisonError::into_inner) = named.to_vec();
    }

    /// The key of the net `named`: how many tokens rest in its `Crates`.
    fn of(&self, net: &Net, named: &'static str) -> i64 {
        let held = net.count(net.place_named("Crates").expect("Crates"));
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.push(format!("{named}({held})"));
        drop(asked);
        let fails = self.fails.lock().unwrap_or_else(PoisonError::into_inner);
        let broke = fails.contains(&named);
        drop(fails);
        assert!(!broke, "the key of the {named} bay broke");
        i64::try_from(held).expect("a count")
    }
}

/// `Load` of the net `b` builds: its first try fails, and its second too
/// where it `drops`; on a thread rather than inline where `on_a_thread`.
fn loads(b: &mut NetBuilder, drops: bool, on_a_thread: bool) {
    let crates = b.place::<u32>("Crates");
    let loaded = b.place::<u32>("Loaded");
    b.seed(crates, [1, 2]);
    let tried = AtomicBool::new(false);
    let mut load = b.transition(
        "Load",
        (TakeArc::new(crates).named("crate"),),
        (loaded.named("out"),),
        move |crate_: Lent<u32>| {
            assert!(tried.swap(true, Ordering::SeqCst), "not yet");
            assert!(!drops, "dropped");
            (*crate_,)
        },
    );
    load.tries(2).wait_between_tries(Timing::after(WAIT));
    load.priority(1.0);
    if !on_a_thread {
        load.inline();
    }
    let mut pack = b.transition(
        "Pack",
        (TakeArc::new(crates).named("crate"),),
        (loaded.named("out"),),
        |crate_: Lent<u32>| (*crate_,),
    );
    pack.inline().waits_for_launch();
}

/// How the net of a test is declared.
#[derive(Clone, Copy)]
struct Declared {
    drops: bool,
    on_a_thread: bool,
    /// Whether the net around asks the bays' keys as it chooses, for `Drain`,
    /// which takes one of ten crates or more, before the bays have their turn;
    /// it has no bell then.
    reads: bool,
    /// In how many of the bays `Pack` is reserved.
    packed: usize,
    /// Whether the net around has its turn after them, and fires `Ring`.
    rung: bool,
}

const DECLARED: Declared = Declared {
    drops: false,
    on_a_thread: false,
    reads: false,
    packed: 2,
    rung: false,
};

fn bays(declared: Declared, keys: &Keys, hand: &ManualTime) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    loads(&mut b, declared.drops, declared.on_a_thread);
    let first = b.build()?;
    let mut b = NetBuilder::new();
    b.exposed();
    let crates = b.place::<u32>("Crates");
    b.seed(crates, [1]);
    b.transition(
        "Pack",
        (TakeArc::new(crates).named("crate"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .waits_for_launch();
    let second = b.build()?;

    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    let bays = b.place_nested::<Net>("Bays");
    let (asked, one) = (keys.clone(), first.id());
    b.key(bays, "crates", move |bay: &Net| {
        asked.of(bay, if bay.id() == one { "first" } else { "second" })
    });
    b.seed(bays, [first, second]);
    let bells = b.place::<u32>("Bells");
    if declared.reads {
        b.transition(
            "Drain",
            (TakeArc::new(bays)
                .filter(Filter::at_least("crates", 10_i64))
                .named("bay"),),
            (),
            |_: Lent<Net>| {},
        )
        .inline();
    } else {
        b.seed(bells, [1, 2, 3]);
    }
    let ring = b
        .transition(
            "Ring",
            (TakeArc::new(bells).named("bell"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .id();
    b.transition(
        "Wrap",
        (TakeArc::new(bells).named("bell"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .waits_for_launch();
    b.control(Control::fire("ring", "Ring", ring));
    let mut net = b.build()?;
    if !declared.reads {
        // The first bay has the first turn.
        net.had_its_turn();
    }
    net.check_kept_answers(false);
    Ok(net)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    keys: Keys,
    /// The nested ids of the two bays.
    bays: Vec<Value>,
    next: u64,
}

impl H {
    fn of(net: impl Fn(&Keys, &ManualTime) -> Result<Net, LoadError> + Send + Sync + 'static) -> H {
        let keys = Keys::default();
        let hand = ManualTime::new(UNIX_EPOCH + Duration::from_secs(1_893_456_000));
        let (asked, source) = (keys.clone(), hand.clone());
        let entry = NetEntry::new("bays", move |_: &Params| net(&asked, &source))
            .hosting(Hosting::Continuous);
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            hand,
            keys,
            bays: Vec::new(),
            next: 0,
        };
        h.result("load", json!({"net": "bays", "threads": 4}));
        h
    }

    /// The bays loaded; request 2 a `fire` of the first bay's `Load`, its
    /// first try failed, its answer waiting for its end where `waits`; `Pack`
    /// reserved in the bays, and `Wrap`; the net running where `runs`; and
    /// the clock where the next try is due.
    fn at_the_next_try(declared: Declared, waits: bool, runs: bool) -> H {
        let mut h = H::of(move |keys, hand| bays(declared, keys, hand));
        let mut fired = h.send("fire", json!({"wait": waits}));
        if declared.on_a_thread {
            h.wakes.take(1);
            fired.extend(h.input(Input::Returned));
        }
        assert!(told(&fired).contains(&"nested try_failed".to_owned()));
        // The turns of the net around fall to nobody meanwhile.
        for each in ["Ring", "Wrap"] {
            h.result("switch_off", json!({"transition": each}));
        }
        for _ in 0..declared.packed {
            let reserved = h.result("fire", json!({}));
            assert_eq!(reserved["reserved"][0]["transition"], "Pack");
        }
        for each in ["Ring", "Wrap"] {
            h.result("switch_on", json!({"transition": each}));
        }
        if declared.rung {
            let rung = h.result("fire", json!({}));
            assert_eq!(rung["firings"][0]["transition"], "Ring");
        }
        if !declared.reads {
            h.result("fire", json!({"transition": "Wrap"}));
        }
        let state = h.result("get_state", json!({}));
        h.bays = state["marking"]["places"]["Bays"]["tokens"]
            .as_array()
            .expect("two bays")
            .iter()
            .map(|bay| bay["nets"][0]["nested_id"].clone())
            .collect();
        if runs {
            h.result("switch_off", json!({"transition": "Ring"}));
            h.send("start", json!({}));
        }
        h.hand.move_on(WAIT);
        h
    }

    fn input(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let id = json!(self.next.to_string());
        let answer = lines.iter().find(|line| line["id"] == id);
        let answer = answer.expect("an answer");
        assert!(answer.get("result").is_some(), "{method}: {lines:#?}");
        answer["result"].clone()
    }

    /// The error `key_failed` naming the key of a bay.
    fn failed(&self, named: &str) -> Value {
        json!({
            "message": format!("KeyRefused: {}", words(named)),
            "code": "key_failed",
            "data": data(named),
        })
    }

    /// The answers among `lines` in order, each its id with its result or its
    /// error; and the methods of the notifications that tell of a key.
    fn answers(lines: &[Value]) -> (Vec<(String, Value)>, Vec<String>) {
        let answers = lines
            .iter()
            .filter_map(|line| {
                let body = line.get("result").or_else(|| line.get("error"))?;
                Some((line["id"].as_str()?.to_owned(), body.clone()))
            })
            .collect();
        let keys = told(lines)
            .into_iter()
            .filter(|method| ["key_failed", "execution_stopped"].contains(&method.as_str()))
            .collect();
        (answers, keys)
    }

    /// The answer to the last request sent, and that of request 2, from
    /// `lines`, which hold no other; and what else tells of a key.
    fn both(&self, lines: &[Value]) -> (Value, Value, Vec<String>) {
        let (answers, keys) = H::answers(lines);
        let of = |id: &str| {
            let mut own = answers.iter().filter(|(each, _)| each == id);
            let answer = own.next().expect("an answer").1.clone();
            assert!(own.next().is_none(), "one answer: {lines:#?}");
            answer
        };
        assert_eq!(answers.len(), 2, "{lines:#?}");
        (of(&self.next.to_string()), of("2"), keys)
    }
}

/// The number of the bay's token, as the wire names it.
fn token(named: &str) -> &'static str {
    if named == "first" { "0" } else { "1" }
}

fn words(named: &str) -> String {
    format!(
        "the key \"crates\" of token {} in place \"Bays\" cannot be read: its key function \
         panicked: the key of the {named} bay broke; the token's net changed, and it rests \
         without keys",
        token(named)
    )
}

fn data(named: &str) -> Value {
    json!({"key": "crates", "place": "Bays", "token": token(named)})
}

/// The methods of the notifications of `lines`, a nested one's own after
/// `nested`, and `answer` for an answer.
fn told(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| match line["method"].as_str() {
            Some("nested") => format!(
                "nested {}",
                line["params"]["event"]["method"].as_str().expect("one")
            ),
            Some(method) => method.to_owned(),
            None => "answer".to_owned(),
        })
        .collect()
}

/// Requests that change no bay, and the transition each answer lists.
fn elsewhere() -> Vec<(&'static str, Value, &'static str)> {
    vec![
        ("fire", json!({"transition": "Ring"}), "Ring"),
        ("step", json!({}), "Ring"),
        ("fire", json!({"wait": true}), "Ring"),
        ("press", json!({"control": "ring"}), "Ring"),
        ("launch", json!({"transition": "Wrap"}), "Wrap"),
        ("cancel", json!({"transition": "Wrap"}), "Wrap"),
    ]
}

#[test]
fn a_key_of_a_firing_a_request_only_landed_is_told_by_the_answer_that_waits_for_it() {
    for drops in [false, true] {
        for (method, params, transition) in elsewhere() {
            let case = format!("{method} {params}, dropped {drops}");
            if drops && params.get("wait").is_some() {
                continue; // It would fire `Load` again, its crate back.
            }
            let declared = Declared { drops, ..DECLARED };
            let mut h = H::at_the_next_try(declared, true, false);
            h.keys.breaks(&["first"]);
            let lines = h.send(method, params);
            let ended = if drops {
                "nested failed"
            } else {
                "nested landed"
            };
            assert!(told(&lines).contains(&ended.to_owned()), "{case}");
            let (answer, waited, keys) = h.both(&lines);
            assert_eq!(waited, h.failed("first"), "{case}");
            assert_eq!(keys, Vec::<String>::new(), "{case}: told once");
            assert_eq!(answer["firings"][0]["transition"], transition, "{case}");
            assert_eq!(h.keys.asked().len(), 1, "{case}: asked once");
        }
    }
}

/// Its function has returned as the request comes, no wake having landed it:
/// the runner lands it before it serves the request.
#[test]
fn so_is_one_whose_function_returned_before_the_request() {
    for (method, params, transition) in elsewhere() {
        let declared = Declared {
            on_a_thread: true,
            ..DECLARED
        };
        let mut h = H::at_the_next_try(declared, true, false);
        h.input(Input::Tick);
        h.wakes.take(1);
        h.keys.breaks(&["first"]);
        let lines = h.send(method, params);
        let (answer, waited, keys) = h.both(&lines);
        assert_eq!(waited, h.failed("first"), "{method}");
        assert_eq!(keys, Vec::<String>::new(), "{method}");
        assert_eq!(answer["firings"][0]["transition"], transition, "{method}");
    }
}

/// No answer waits for it: a notification tells it, after the landing's
/// lines and before the answer, and the request has its result.
#[test]
fn a_key_of_a_firing_no_answer_waits_for_is_told_by_a_notification() {
    for (method, params, transition) in elsewhere() {
        let mut h = H::at_the_next_try(DECLARED, false, false);
        h.keys.breaks(&["first"]);
        let lines = h.send(method, params);
        let [.., notified, answer] = &lines[..] else {
            panic!("{lines:#?}");
        };
        assert_eq!(notified["method"], "key_failed", "{method}: {lines:#?}");
        assert_eq!(notified["params"]["data"], data("first"));
        assert_eq!(notified["params"]["message"], words("first"));
        let (answers, keys) = H::answers(&lines);
        assert_eq!((answers.len(), keys), (1, vec!["key_failed".to_owned()]));
        assert_eq!(answer["result"]["firings"][0]["transition"], transition);
    }
}

/// It lands `Load`, which answer 2 waits for, and launches `Pack` in the same
/// bay: the key, asked once, failed after both changes, and each answer tells
/// it. With no answer waiting, its own does, alone.
#[test]
fn where_a_request_changed_the_net_too_its_answer_tells_the_key() {
    for method in ["launch", "cancel"] {
        let mut h = H::at_the_next_try(DECLARED, true, false);
        h.keys.breaks(&["first"]);
        let bay = json!({"transition": "Pack", "nested_id": h.bays[0]});
        let lines = h.send(method, bay);
        let (answer, waited, keys) = h.both(&lines);
        assert_eq!((&answer, &waited), (&h.failed("first"), &h.failed("first")));
        assert_eq!(keys, Vec::<String>::new());
        assert_eq!(h.keys.asked().len(), 1, "asked once");

        let mut h = H::at_the_next_try(DECLARED, false, false);
        h.keys.breaks(&["first"]);
        let bay = json!({"transition": "Pack", "nested_id": h.bays[0]});
        let lines = h.send(method, bay);
        let id = h.next.to_string();
        assert_eq!(
            H::answers(&lines),
            (vec![(id, h.failed("first"))], Vec::new())
        );
    }
}

/// The request lands `Load` in the first bay and changes the second.
#[test]
fn each_answer_tells_the_key_its_own_change_failed() {
    for method in ["launch", "cancel"] {
        let mut h = H::at_the_next_try(DECLARED, true, false);
        h.keys.breaks(&["first", "second"]);
        let bay = json!({"transition": "Pack", "nested_id": h.bays[1]});
        let lines = h.send(method, bay);
        let (answer, waited, keys) = h.both(&lines);
        assert_eq!(answer, h.failed("second"), "{method}");
        assert_eq!(waited, h.failed("first"), "{method}");
        assert_eq!(keys, Vec::<String>::new(), "{method}");
    }
}

/// An unnamed `fire` lands `Load` in the first bay, then reserves `Pack` in
/// the second, whose turn it is, or, where that and the net around have had
/// their turns, in the first.
#[test]
fn an_unnamed_fire_tells_the_key_of_the_net_it_changed_itself() {
    for (packed, rung, named) in [(0, false, "second"), (1, true, "first")] {
        let declared = Declared {
            packed,
            rung,
            ..DECLARED
        };
        let mut h = H::at_the_next_try(declared, true, false);
        h.keys.breaks(&["first", "second"]);
        let lines = h.send("fire", json!({}));
        let (answer, waited, keys) = h.both(&lines);
        assert_eq!(answer, h.failed(named));
        assert_eq!(waited, h.failed("first"));
        assert_eq!(keys, Vec::<String>::new());
    }
}

/// A `cancel` of `Load` between its tries, which answer 2 waits for: the
/// change is the request's, and the end is what that answer waits for.
#[test]
fn a_request_that_ends_itself_the_firing_an_answer_waits_for_tells_the_key_too() {
    let mut h = H::of(|keys, hand| bays(DECLARED, keys, hand));
    h.send("fire", json!({"wait": true}));
    let state = h.result("get_state", json!({}));
    let bay = &state["marking"]["places"]["Bays"]["tokens"][0]["nets"][0]["nested_id"];
    h.keys.breaks(&["first"]);
    let lines = h.send("cancel", json!({"firing": 1, "nested_id": bay}));
    let (answer, waited, keys) = h.both(&lines);
    assert_eq!((&answer, &waited), (&h.failed("first"), &h.failed("first")));
    assert_eq!(keys, Vec::<String>::new());
}

/// A request that lands `Load` and is then refused keeps its refusal; the
/// key is told by the answer that waits, or else by a notification.
#[test]
fn a_request_refused_after_it_landed_the_firing_keeps_its_refusal() {
    for waits in [true, false] {
        for inside in [true, false] {
            let mut h = H::at_the_next_try(DECLARED, waits, false);
            let params = if inside {
                json!({"firing": 9, "nested_id": h.bays[0]})
            } else {
                json!({"firing": 9})
            };
            h.keys.breaks(&["first"]);
            let lines = h.send("launch", params);
            let refusal = lines.last().expect("an answer");
            let refusal = if waits {
                h.both(&lines).0
            } else {
                refusal["error"].clone()
            };
            assert_eq!(refusal["code"], "not_reserved", "{lines:#?}");
            let (answers, keys) = H::answers(&lines);
            if waits {
                assert_eq!(h.both(&lines).1, h.failed("first"));
                assert_eq!(keys, Vec::<String>::new());
            } else {
                assert_eq!((answers.len(), keys), (1, vec!["key_failed".to_owned()]));
            }
        }
    }
}

/// The step lands `Load`, and its choice reads the bay's key, which fails
/// then: the failure is the landing's all the same.
#[test]
fn a_key_a_choice_read_is_told_by_the_answer_that_waits_for_the_firing_landed() {
    let declared = Declared {
        reads: true,
        ..DECLARED
    };
    let mut h = H::at_the_next_try(declared, true, false);
    h.keys.breaks(&["first"]);
    let lines = h.send("step", json!({}));
    let (answer, waited, keys) = h.both(&lines);
    assert_eq!(answer["firings"], json!([]), "{lines:#?}");
    assert_eq!(waited, h.failed("first"));
    assert_eq!(keys, Vec::<String>::new());
    assert_eq!(h.keys.asked(), ["first(0)"]);
}

/// The choice read it, and then the fire launched `Load` again in the bay
/// itself, inline, which has it asked once more, as the call ends: the
/// request's answer tells that failure, and not the first.
#[test]
fn a_key_read_before_the_request_changed_its_net_is_no_failure_of_that_change() {
    let declared = Declared {
        reads: true,
        // The second bay has had its turn too, so that the next is the first's.
        packed: 1,
        ..DECLARED
    };
    let mut h = H::at_the_next_try(declared, true, false);
    h.keys.breaks(&["first"]);
    let lines = h.send("fire", json!({}));
    let (answer, waited, keys) = h.both(&lines);
    assert_eq!(h.keys.asked(), ["first(1)", "first(0)"]);
    assert_eq!(answer["data"], data("first"));
    let said = answer["message"].as_str().expect("words");
    assert_eq!(said.matches("cannot be read").count(), 1, "{said}");
    assert_eq!(waited["data"], data("first"));
    assert_eq!(keys, Vec::<String>::new());
}

/// An observer ends the `fire` as it is told of the reservation, which stands
/// and fails the bay's key: the request keeps its own error, and a
/// notification tells the key.
#[test]
fn a_key_a_request_failed_beside_an_error_of_its_own_is_told_by_a_notification() {
    let mut h = H::of(|keys, hand| {
        let mut net = bays(DECLARED, keys, hand)?;
        net.observe_with(
            |event, _, _| {
                assert!(
                    !matches!(event, Event::Reserved { .. }),
                    "the observer broke"
                );
            },
            petritype::Observing {
                inside: Inside::Yes,
                stop_on_failure: true,
            },
        );
        Ok(net)
    });
    h.send("fire", json!({}));
    // The turn is the second bay's.
    h.keys.breaks(&["second"]);
    let lines = h.send("fire", json!({}));
    let [.., notified, answer] = &lines[..] else {
        panic!("{lines:#?}");
    };
    assert_eq!(notified["method"], "key_failed", "{lines:#?}");
    assert_eq!(notified["params"]["data"], data("second"));
    let said = answer["error"]["message"].as_str().expect("words");
    assert!(
        said.starts_with("a firing met an error after 1 reservation: "),
        "{said}"
    );
}

/// In a running net the landing stops the run, after the answers: the stop
/// tells the key, so no notification does. A key that the request's own
/// change alone failed stops nothing.
#[test]
fn a_running_net_stops_after_the_answers_on_a_key_a_request_landed() {
    for waits in [true, false] {
        for (method, params) in [
            ("launch", json!({"transition": "Wrap"})),
            ("cancel", json!({"transition": "Wrap"})),
            ("launch", json!({"transition": "Pack", "nested_id": 0})),
            ("launch", json!({"firing": 9})),
        ] {
            let case = format!("{method} {params}, waited for {waits}");
            let mut h = H::at_the_next_try(DECLARED, waits, true);
            let mut params = params;
            let own = params.get("nested_id").is_some();
            if own {
                params["nested_id"] = h.bays[0].clone();
            }
            h.keys.breaks(&["first"]);
            let lines = h.send(method, params.clone());
            let stopped = lines.last().expect("a stop");
            assert_eq!(stopped["method"], "execution_stopped", "{case}: {lines:#?}");
            let stopped = &stopped["params"];
            assert_eq!(stopped["reason"], "key_failed", "{case}");
            assert_eq!(stopped["error_type"], "KeyRefused", "{case}");
            assert_eq!(stopped["message"], words("first"), "{case}");
            assert_eq!(stopped["data"], data("first"), "{case}");
            assert_eq!(stopped["running"], false, "{case}");
            let (answers, keys) = H::answers(&lines);
            assert_eq!(keys, ["execution_stopped"], "{case}: told once besides");
            assert_eq!(answers.len(), 1 + usize::from(waits), "{case}");
            let own_answer = answers.iter().find(|(id, _)| *id == h.next.to_string());
            let own_answer = &own_answer.expect("an answer").1;
            if own {
                assert_eq!(*own_answer, h.failed("first"), "{case}");
            } else if params.get("firing").is_some() {
                assert_eq!(own_answer["code"], "not_reserved", "{case}");
            } else {
                assert_eq!(own_answer["firings"][0]["transition"], "Wrap", "{case}");
            }
            assert_eq!(h.result("get_state", json!({}))["running"], false, "{case}");
        }
    }
    let mut h = H::at_the_next_try(DECLARED, false, true);
    h.keys.breaks(&["second"]);
    let lines = h.send(
        "launch",
        json!({"transition": "Pack", "nested_id": h.bays[1]}),
    );
    let (answers, keys) = H::answers(&lines);
    assert_eq!(answers, [(h.next.to_string(), h.failed("second"))]);
    assert_eq!(keys, Vec::<String>::new(), "the run goes on");
}

/// `Load` fails for good as the request lands it, which stops the run as a
/// failed firing does, the key told first, by the answer that waits or by a
/// notification.
#[test]
fn a_firing_that_fails_as_a_request_lands_it_stops_the_run_and_its_key_is_told() {
    for waits in [true, false] {
        let declared = Declared {
            drops: true,
            ..DECLARED
        };
        let mut h = H::at_the_next_try(declared, waits, true);
        h.keys.breaks(&["first"]);
        let lines = h.send("launch", json!({"transition": "Wrap"}));
        let stopped = lines.last().expect("a stop");
        assert_eq!(
            stopped["params"]["reason"], "transition_failed",
            "{lines:#?}"
        );
        let (_, keys) = H::answers(&lines);
        if waits {
            assert_eq!(h.both(&lines).1, h.failed("first"));
            assert_eq!(keys, ["execution_stopped"]);
        } else {
            assert_eq!(keys, ["key_failed", "execution_stopped"]);
        }
    }
}

/// A dock with a bay inside it, each with a `Load` whose next try is due;
/// answer 2 waits for the dock's, and none for the bay's. The keys of both
/// fail. The notification names the bay's, and the answer the dock's, an
/// outer one: the bay's end is not what it waits for.
#[test]
fn an_answer_and_a_notification_each_name_the_innermost_of_the_keys_they_tell() {
    for by in ["tick", "request"] {
        let mut h = H::of(|keys, hand| {
            let mut b = NetBuilder::new();
            b.exposed();
            loads(&mut b, false, false);
            let bay = b.build()?;
            let mut b = NetBuilder::new();
            b.exposed();
            loads(&mut b, false, false);
            let bays = b.place_nested::<Net>("Bays");
            let asked = keys.clone();
            b.key(bays, "crates", move |bay: &Net| asked.of(bay, "second"));
            b.seed(bays, [bay]);
            let mut dock = b.build()?;
            dock.check_kept_answers(false);
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::real().source(hand.clone()));
            let docks = b.place_nested::<Net>("Docks");
            let asked = keys.clone();
            b.key(docks, "crates", move |dock: &Net| asked.of(dock, "first"));
            b.seed(docks, [dock]);
            b.place::<u32>("Bells");
            let mut net = b.build()?;
            net.had_its_turn();
            net.check_kept_answers(false);
            Ok(net)
        });
        // The dock's `Load`, whose answer waits; the bay's `Load`, answered at
        // once; then the dock's `Pack`.
        h.send("fire", json!({"wait": true}));
        let lines = h.send("fire", json!({}));
        let path = lines[0]["params"]["path"].as_array().map(Vec::len);
        assert_eq!(path, Some(2), "in the bay: {lines:#?}");
        let packed = h.result("fire", json!({}));
        assert_eq!(packed["reserved"][0]["transition"], "Pack");
        h.hand.move_on(WAIT);
        h.keys.breaks(&["first", "second"]);
        let lines = if by == "tick" {
            h.input(Input::Tick)
        } else {
            h.send("step", json!({}))
        };
        let notified: Vec<&Value> = lines
            .iter()
            .filter(|line| line["method"] == "key_failed")
            .collect();
        let [notified] = notified[..] else {
            panic!("{by}: {lines:#?}");
        };
        assert_eq!(notified["params"]["data"]["place"], "Bays", "{by}");
        let said = notified["params"]["message"].as_str().expect("words");
        assert!(!said.contains("Docks"), "{by}: {said}");
        let (answers, _) = H::answers(&lines);
        let waited = &answers
            .iter()
            .find(|(id, _)| id == "2")
            .expect("answer 2")
            .1;
        assert_eq!(waited["data"]["place"], "Docks", "{by}");
        let said = waited["message"].as_str().expect("words");
        assert!(!said.contains("Bays"), "{by}: {said}");
    }
}

/// While a `launch` in a dock waits for its firing, `Shift`, whose function
/// moves the clock to the next try of the bay's `Load`, that try launches and
/// lands: the bay's key is told by the answer that waits for `Load`, alone,
/// and the dock's, which `Shift` changed, by the request's.
#[test]
fn a_key_of_a_firing_landed_while_a_request_waits_for_its_own_is_the_other_answer_s() {
    for dock_fails in [false, true] {
        let mut h = H::of(|keys, hand| {
            let mut b = NetBuilder::new();
            b.exposed();
            loads(&mut b, false, false);
            let bay = b.build()?;
            let mut b = NetBuilder::new();
            b.exposed();
            let crates = b.place::<u32>("Crates");
            b.seed(crates, [1]);
            let bays = b.place_nested::<Net>("Bays");
            let asked = keys.clone();
            b.key(bays, "crates", move |bay: &Net| asked.of(bay, "second"));
            b.seed(bays, [bay]);
            let moved = hand.clone();
            b.transition(
                "Shift",
                (TakeArc::new(crates).named("crate"),),
                (),
                move |_: Lent<u32>| moved.move_on(WAIT),
            )
            .waits_for_launch();
            let mut dock = b.build()?;
            dock.had_its_turn();
            dock.check_kept_answers(false);
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::real().source(hand.clone()));
            let docks = b.place_nested::<Net>("Docks");
            let asked = keys.clone();
            b.key(docks, "crates", move |dock: &Net| asked.of(dock, "first"));
            b.seed(docks, [dock]);
            let mut net = b.build()?;
            net.had_its_turn();
            net.check_kept_answers(false);
            Ok(net)
        });
        // The bay's `Load`, whose answer waits; the dock's `Shift`; the bay's
        // `Pack`.
        h.send("fire", json!({"wait": true}));
        let shift = h.result("fire", json!({}))["reserved"][0].clone();
        assert_eq!(shift["transition"], "Shift");
        h.result("fire", json!({}));
        let all: &[_] = &["first", "second"];
        h.keys.breaks(if dock_fails { all } else { &all[1..] });
        let params = json!({"transition": "Shift", "nested_id": shift["nested_id"], "wait": true});
        let mut lines = h.send("launch", params);
        h.wakes.take(1);
        lines.extend(h.input(Input::Returned));
        let (answer, waited, keys) = h.both(&lines);
        assert_eq!(waited["data"]["place"], "Bays", "{lines:#?}");
        assert_eq!(keys, Vec::<String>::new());
        if dock_fails {
            assert_eq!(answer["data"]["place"], "Docks");
            let said = answer["message"].as_str().expect("words");
            assert!(!said.contains("Bays"), "{said}");
        } else {
            assert_eq!(answer["firings"][0]["status"], "landed", "{lines:#?}");
        }
    }
}

/// A `launch` in a dock of `Turn`, on a thread, which cancels as it lands what
/// is reserved in the bay it took: `Turn` ended in no net that the bay's token
/// carries, so that a notification tells the bay's key, as for a firing of the
/// loaded net, and the answer that waits for `Turn` says that it landed.
#[test]
fn a_key_that_a_firing_inside_failed_further_in_as_it_landed_is_told_by_a_notification() {
    let mut h = H::of(|keys, hand| {
        let mut b = NetBuilder::new();
        b.exposed();
        let crates = b.place::<u32>("Crates");
        b.seed(crates, [1]);
        b.transition(
            "Pack",
            (TakeArc::new(crates).named("crate"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .waits_for_launch();
        let bay = b.build()?;
        let mut b = NetBuilder::new();
        b.exposed();
        let bays = b.place_nested::<Net>("Bays");
        let asked = keys.clone();
        b.key(bays, "crates", move |bay: &Net| asked.of(bay, "second"));
        b.seed(bays, [bay]);
        b.transition(
            "Turn",
            (TakeArc::new(bays).cancels_reserved().named("bay"),),
            (bays.named("back").passing_on("bay"),),
            |bay: Lent<Net>| (bay.pass_on(),),
        )
        .waits_for_launch();
        let mut dock = b.build()?;
        dock.had_its_turn();
        dock.check_kept_answers(false);
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::real().source(hand.clone()));
        let docks = b.place_nested::<Net>("Docks");
        b.seed(docks, [dock]);
        let mut net = b.build()?;
        net.had_its_turn();
        net.check_kept_answers(false);
        Ok(net)
    });
    let packed = h.result("fire", json!({}));
    assert_eq!(packed["reserved"][0]["transition"], "Pack");
    let turn = h.result("fire", json!({}))["reserved"][0].clone();
    assert_eq!(turn["transition"], "Turn");
    h.keys.breaks(&["second"]);
    let params = json!({"transition": "Turn", "nested_id": turn["nested_id"], "wait": true});
    let mut lines = h.send("launch", params);
    h.wakes.take(1);
    lines.extend(h.input(Input::Returned));
    let (answers, keys) = H::answers(&lines);
    assert_eq!(answers.len(), 1, "{lines:#?}");
    assert_eq!(answers[0].1["firings"][0]["status"], "landed", "{lines:#?}");
    assert_eq!(keys, ["key_failed"]);
}
