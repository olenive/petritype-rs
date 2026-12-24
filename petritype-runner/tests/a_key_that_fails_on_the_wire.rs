//! A key of a token whose net a change made could not be worked out again
//! (PROTOCOL.md §13.1, `rules/nets-and-tokens.md` 12). A request whose
//! change it was has its notifications written as usual and is answered
//! `key_failed`, in place of its result, `data` naming the key, its place,
//! the token and the net the place is in. A running net stops, `reason`
//! `key_failed`, with the same `data`. A landing no request answers, in a
//! net that does not run, is told by a `key_failed` notification after the
//! landing's own. The change stands, and the token rests without keys.
//!
//! Each key function records what it was asked, in order.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use petritype::{Filter, Lent, Net, NetBuilder, NetError, Reach, Stepping, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Hosting, Input, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

/// What the key functions were asked, in order, and the places whose key
/// functions panic.
#[derive(Clone, Default)]
struct Shared {
    asked: Arc<Mutex<Vec<String>>>,
    fails: Arc<Mutex<Vec<&'static str>>>,
}

impl Shared {
    fn note(&self, call: String) {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn fail(&self, place: &'static str) {
        self.fails
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(place);
    }

    fn fails(&self, place: &str) -> bool {
        self.fails
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&place)
    }
}

/// A place of tanks, each a net whose `Level` takes amounts from the wire,
/// keyed by `level`, the sum, which panics below empty and is an infinity
/// at exactly 50, and by `kind`. `Drain` takes a tank holding 10 or more.
fn tanks(shared: &Shared) -> Net {
    let mut inner = NetBuilder::new();
    let level = inner.place::<i64>("Level");
    inner.port(level);
    inner.serializable(level);
    inner.seed(level, [1]);
    let tank = inner.build().expect("a tank");
    let mut b = NetBuilder::new();
    b.exposed();
    let tanks = b.place_nested::<Net>("Tanks");
    b.stepping(tanks, Stepping::Passive);
    let noted = shared.clone();
    b.key(tanks, "level", move |tank: &Net| {
        let total: i64 = tank
            .tokens(level.id())
            .map(|(id, _)| *tank.token::<i64>(level.id(), id).expect("an amount"))
            .sum();
        noted.note(format!("level({total})"));
        assert!(total >= 0, "a tank below empty");
        if total == 50 {
            f64::INFINITY
        } else {
            total as f64
        }
    });
    b.key(tanks, "kind", |_: &Net| "tank".to_owned());
    b.seed(tanks, [tank]);
    b.transition(
        "Drain",
        (TakeArc::new(tanks)
            .filter(Filter::at_least("level", 10.0))
            .named("tank"),),
        (),
        |_: Lent<Net>| {},
    );
    let mut net = b.build().expect("a place of tanks");
    net.check_kept_answers(false);
    net
}

/// The crates in `net`'s `Crates` and in the nets in its `Bays`.
fn crates_in(net: &Net) -> usize {
    let own = net
        .place_named("Crates")
        .map_or(0, |crates| net.count(crates));
    let inside = net.place_named("Bays").map_or(0, |bays| {
        net.tokens(bays)
            .map(|(token, _)| crates_in(net.nested(bays, token).expect("a bay")[0].1))
            .sum()
    });
    own + inside
}

/// A port whose `Yards` holds a yard whose `Bays` holds a bay, each keyed
/// by the crates inside, recording `Bays(n)` or `Yards(n)` and panicking
/// while its place fails. The bay's `Load` moves one of its two crates to
/// `Loaded`, inline, or, with `reserves`, waits for its launch; the port's
/// `Turn` takes a yard, cancelling what is reserved inside it, and puts it
/// back, on a thread, or `inline`.
fn port(shared: &Shared, reserves: bool, inline: bool) -> Net {
    let counted = |place: &'static str| {
        let shared = shared.clone();
        move |net: &Net| {
            let found = crates_in(net);
            shared.note(format!("{place}({found})"));
            assert!(!shared.fails(place), "the {place} key broke");
            i64::try_from(found).expect("a count")
        }
    };
    let mut b = NetBuilder::new();
    b.exposed();
    let crates = b.place::<u32>("Crates");
    let loaded = b.place::<u32>("Loaded");
    b.seed(crates, if reserves { vec![1] } else { vec![1, 2] });
    let mut load = b.transition(
        "Load",
        (TakeArc::new(crates).named("crate"),),
        (loaded.named("out"),),
        |crate_: Lent<u32>| (*crate_,),
    );
    if reserves {
        load.waits_for_launch();
    } else {
        load.inline();
    }
    let bay = b.build().expect("a bay");
    let mut b = NetBuilder::new();
    b.exposed();
    let bays = b.place_nested::<Net>("Bays");
    b.key(bays, "crates", counted("Bays"));
    b.seed(bays, [bay]);
    let mut yard = b.build().expect("a yard");
    yard.check_kept_answers(false);
    let mut b = NetBuilder::new();
    b.exposed();
    let yards = b.place_nested::<Net>("Yards");
    b.key(yards, "crates", counted("Yards"));
    b.seed(yards, [yard]);
    if reserves {
        let mut turn = b.transition(
            "Turn",
            (TakeArc::new(yards).cancels_reserved().named("yard"),),
            (yards.named("back").passing_on("yard"),),
            |yard: Lent<Net>| (yard.pass_on(),),
        );
        if inline {
            turn.inline();
        }
    }
    let mut net = b.build().expect("a port");
    net.check_kept_answers(false);
    net
}

/// A harbour whose `Enter` puts a crate into the bay it takes, and moves
/// that through the port `Bays` of the dock it passes on to `Full`, both
/// keyed as the places of [`port`] are.
fn harbour(shared: &Shared) -> Net {
    let counted = |place: &'static str| {
        let shared = shared.clone();
        move |net: &Net| {
            let found = crates_in(net);
            assert!(found == 0 || !shared.fails(place), "the {place} key broke");
            i64::try_from(found).expect("a count")
        }
    };
    let mut b = NetBuilder::new();
    b.exposed();
    b.place::<u32>("Crates");
    let bay = b.build().expect("a bay");
    let mut b = NetBuilder::new();
    let bays = b.place_nested::<Net>("Bays");
    b.port(bays);
    b.key(bays, "crates", counted("Bays"));
    let dock = b.build().expect("a dock");
    let mut b = NetBuilder::new();
    b.exposed();
    let quay = b.place_nested::<Net>("Quay");
    let docks = b.place_nested::<Net>("Docks");
    let full = b.place_nested::<Net>("Full");
    b.key(full, "crates", counted("Full"));
    b.seed(quay, [bay]);
    b.seed(docks, [dock]);
    b.transition(
        "Enter",
        (
            TakeArc::new(quay).reaching(["Crates"]).named("bay"),
            TakeArc::new(docks)
                .reaching([Reach::new("Bays").passing_on("bay")])
                .named("dock"),
        ),
        (full.named("out").passing_on("dock"),),
        |bay: Lent<Net>, dock: Lent<Net>| -> Result<_, NetError> {
            let crates = bay.place_ref::<u32>("Crates").expect("Crates");
            bay.net().put(crates, 9)?;
            let berth = dock.place_ref::<Net>("Bays").expect("Bays");
            dock.net().put_lent(berth, bay)?;
            Ok((dock.pass_on(),))
        },
    )
    .inline();
    let mut net = b.build().expect("a harbour");
    net.check_kept_answers(false);
    net
}

/// A yard whose `Weigh` puts a weight that is not a number on the scales of the
/// shed it takes, whatever that comes to, and passes the shed on. Its next try
/// is due a minute after one failed.
fn yard() -> Net {
    let mut b = NetBuilder::new();
    let scales = b.place::<f64>("Scales");
    b.port(scales);
    b.key(scales, "weight", |weight: &f64| *weight);
    let shed = b.build().expect("a shed");
    let mut b = NetBuilder::new();
    b.exposed();
    let sheds = b.place_nested::<Net>("Sheds");
    b.stepping(sheds, Stepping::Passive);
    b.seed(sheds, [shed]);
    b.transition(
        "Weigh",
        (TakeArc::new(sheds).reaching(["Scales"]).named("shed"),),
        (sheds.named("out").passing_on("shed"),),
        |shed: Lent<Net>| {
            let scales = shed.place_ref::<f64>("Scales").expect("Scales");
            assert!(shed.net().put(scales, f64::NAN).is_err());
            (shed.pass_on(),)
        },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(60)));
    b.build().expect("a yard")
}

/// An owner of the nets here, each request followed while a firing is in
/// flight.
struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
    shared: Shared,
}

impl H {
    fn loaded(net: &str) -> H {
        let shared = Shared::default();
        let nets = vec![
            NetEntry::new("tanks", {
                let shared = shared.clone();
                move |_: &Params| Ok(tanks(&shared))
            }),
            NetEntry::new("port", {
                let shared = shared.clone();
                move |_: &Params| Ok(port(&shared, false, false))
            }),
            NetEntry::new("harbour", {
                let shared = shared.clone();
                move |_: &Params| Ok(harbour(&shared))
            }),
            NetEntry::new("yard", |_: &Params| Ok(yard())),
            NetEntry::new("dock", {
                let shared = shared.clone();
                move |_: &Params| Ok(port(&shared, true, false))
            }),
            NetEntry::new("dock, inline", {
                let shared = shared.clone();
                move |_: &Params| Ok(port(&shared, true, true))
            }),
            NetEntry::new("tanks, kept running", {
                let shared = shared.clone();
                move |_: &Params| Ok(tanks(&shared))
            })
            .hosting(Hosting::Continuous),
        ];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            next: 0,
            shared,
        };
        let clock = json!({"kind": "simulated", "start": "2030-01-01T00:00:00.000Z"});
        let lines = h.send("load", json!({"net": net, "threads": 2, "clock": clock}));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:?}"
        );
        h.shared.asked();
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let input = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, input, true)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        lines.last().unwrap()["result"].clone()
    }

    /// The tokens of `place` in a state, of the loaded net or the net
    /// `nested_id` names.
    fn tokens(&mut self, place: &str, nested_id: Option<&str>) -> Vec<Value> {
        let params = nested_id.map_or_else(|| json!({}), |id| json!({"nested_id": id}));
        let state = self.result("get_state", params);
        state["marking"]["places"][place]["tokens"]
            .as_array()
            .expect("tokens")
            .clone()
    }
}

/// The methods of the notifications among `lines`, in order, and the
/// method of what each `nested` one carries.
fn told(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|line| {
            let method = line.get("method")?.as_str()?;
            Some(match method {
                "nested" => format!("nested {}", line["params"]["event"]["method"].as_str()?),
                other => other.to_owned(),
            })
        })
        .collect()
}

/// An inject into a tank's net that makes its key panic, or gives a number
/// that is not finite: the `added` is told, and the inject is answered
/// `key_failed`, naming the key, the place and the tank. A later state
/// shows the tank without keys, and a query and a listing by a key pass
/// it over; no read asks the key function.
#[test]
fn an_inject_whose_change_fails_a_key_is_answered_key_failed() {
    for (amount, words) in [
        (
            -10,
            "cannot be read: its key function panicked: a tank below empty",
        ),
        (49, "is inf: a number with a fraction is finite"),
    ] {
        let mut h = H::loaded("tanks");
        let tank = h.tokens("Tanks", None)[0].clone();
        assert_eq!(tank["keys"], json!({"level": 1.0, "kind": "tank"}));
        let (token, nested_id) = (
            tank["id"].as_str().expect("an id").to_owned(),
            tank["nets"][0]["nested_id"]
                .as_str()
                .expect("a net")
                .to_owned(),
        );
        let lines = h.send(
            "inject",
            json!({"place": "Level", "nested_id": nested_id, "token": amount}),
        );
        let (answer, notified) = lines.split_last().expect("an answer");
        assert_eq!(
            told(notified)[0],
            "nested added",
            "{amount}: the change is told"
        );
        assert!(
            !told(notified).contains(&"key_failed".to_owned()),
            "{amount}: told once"
        );
        assert_eq!(
            answer,
            &json!({"id": h.next.to_string(), "error": {
                "message": format!(
                    "KeyRefused: the key \"level\" of token {token} in place \"Tanks\" {words}; \
                     the token's net changed, and it rests without keys"
                ),
                "code": "key_failed",
                "data": {"key": "level", "place": "Tanks", "token": token},
            }}),
            "{amount}"
        );
        assert_eq!(
            h.shared.asked(),
            [format!("level({})", 1 + amount)],
            "{amount}"
        );
        let levels: Vec<Value> = h
            .tokens("Level", Some(&nested_id))
            .iter()
            .map(|token| token["label"].clone())
            .collect();
        assert_eq!(
            levels,
            [json!("1"), json!(amount.to_string())],
            "{amount}: the change stands"
        );
        assert_eq!(h.tokens("Tanks", None)[0]["keys"], json!({}), "{amount}");
        let tank_filter = json!({"function": "equal", "key": "kind", "value": "tank"});
        assert_eq!(
            h.result("query", json!({"filter": tank_filter}))["count"],
            0
        );
        assert_eq!(
            h.result("distinct", json!({"key": "level"}))["values"],
            json!([])
        );
        assert_eq!(
            h.shared.asked(),
            Vec::<String>::new(),
            "{amount}: no read asks"
        );
    }
}

/// The address of the yard, and the ids of the yard's token and the bay's,
/// as the wire names them.
fn yard_and_bay(h: &mut H) -> (Value, String, String) {
    let yard = h.tokens("Yards", None)[0].clone();
    let nested_id = yard["nets"][0]["nested_id"]
        .as_str()
        .expect("a net")
        .to_owned();
    let state = h.result("get_state", json!({"nested_id": nested_id}));
    let bay = state["marking"]["places"]["Bays"]["tokens"][0]["id"]
        .as_str()
        .expect("a bay")
        .to_owned();
    let address = json!({"path": state["path"], "nested_id": state["nested_id"]});
    (
        address,
        yard["id"].as_str().expect("a yard").to_owned(),
        bay,
    )
}

/// The port's choice is the bay's inline `Load`, which an unnamed `fire`
/// launches and lands within the request: its notifications are written,
/// and it is answered `key_failed`, the innermost key that failed as its
/// `data`, with the way to the yard, and each other in its message.
#[test]
fn a_fire_whose_firing_changes_a_carried_net_is_answered_key_failed() {
    for failing in [&["Bays"][..], &["Bays", "Yards"]] {
        let mut h = H::loaded("port");
        let (address, _, bay) = yard_and_bay(&mut h);
        for place in failing {
            h.shared.fail(place);
        }
        let lines = h.send("fire", json!({}));
        let (answer, notified) = lines.split_last().expect("an answer");
        let told = told(notified);
        assert!(
            told.contains(&"nested landed".to_owned()),
            "{failing:?}: {told:?}"
        );
        assert!(
            !told.contains(&"key_failed".to_owned()),
            "{failing:?}: told once"
        );
        assert_eq!(
            answer["error"]["code"], "key_failed",
            "{failing:?}: {answer}"
        );
        let mut data = json!({"key": "crates", "place": "Bays", "token": bay});
        data["path"] = address["path"].clone();
        data["nested_id"] = address["nested_id"].clone();
        assert_eq!(answer["error"]["data"], data, "{failing:?}");
        let message = answer["error"]["message"].as_str().expect("words");
        assert!(
            message.starts_with("KeyRefused: the key \"crates\""),
            "{message}"
        );
        assert_eq!(
            message.matches("; then the key").count(),
            failing.len() - 1,
            "{failing:?}: each other that failed: {message}"
        );
        assert_eq!(
            h.shared.asked(),
            ["Bays(1)", "Yards(1)"],
            "{failing:?}: the launch and the landing are one call's"
        );
        let nested_id = address["nested_id"].as_str().expect("the yard").to_owned();
        assert_eq!(h.tokens("Bays", Some(&nested_id))[0]["keys"], json!({}));
    }
}

/// The firing itself moves the bay it changed into the dock it passes on:
/// `data` names the bay's key here too, further in, and the message then
/// the dock's.
#[test]
fn a_carrier_moved_into_the_one_passed_on_is_the_innermost_key_that_failed() {
    let mut h = H::loaded("harbour");
    h.shared.fail("Bays");
    h.shared.fail("Full");
    let lines = h.send("fire", json!({"transition": "Enter"}));
    let error = &lines.last().expect("an answer")["error"];
    assert_eq!(error["code"], "key_failed", "{error}");
    let dock = h.tokens("Full", None)[0].clone();
    let nested_id = dock["nets"][0]["nested_id"].clone();
    let bay = h.tokens("Bays", nested_id.as_str())[0]["id"].clone();
    assert_eq!(
        error["data"],
        json!({"key": "crates", "place": "Bays", "token": bay, "nested_id": nested_id,
               "path": [{"place": "Full", "token": dock["id"], "net": ""}]})
    );
    let message = error["message"].as_str().expect("words");
    assert!(message.contains("; then the key \"crates\""), "{message}");
}

/// A running net whose turn changes a carried net, and whose key fails
/// there, stops: `execution_stopped`, `reason` `key_failed`, the error's
/// type and words, and the same `data` a request is answered with.
#[test]
fn a_running_net_stops_on_a_key_that_fails() {
    let mut h = H::loaded("port");
    let (_, yard, _) = yard_and_bay(&mut h);
    h.shared.fail("Yards");
    let lines = h.send("start", json!({}));
    let stopped: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "execution_stopped")
        .map(|line| &line["params"])
        .collect();
    let [stopped] = stopped[..] else {
        panic!("one stop: {lines:#?}");
    };
    let message = stopped["message"].as_str().expect("words");
    assert_eq!(
        stopped,
        &json!({
            "reason": "key_failed",
            "error_type": "KeyRefused",
            "message": message,
            "data": {"key": "crates", "place": "Yards", "token": yard},
            "marking_stamp": stopped["marking_stamp"],
            "running": false, "running_stamp": 2,
        })
    );
    assert!(
        message.starts_with(&format!(
            "the key \"crates\" of token {yard} in place \"Yards\" cannot be read"
        )),
        "{message}"
    );
    assert!(
        !told(&lines).contains(&"key_failed".to_owned()),
        "told once"
    );
    assert_eq!(h.tokens("Yards", None)[0]["keys"], json!({}));
}

/// The port's `Turn`, on a thread, fired without waiting, takes the yard
/// and cancels the reservation in its bay, which puts the bay's crate
/// back: as it lands, at the wake its return makes, the bay's key fails.
/// No request has it to answer, and the net does not run: a `key_failed`
/// notification tells it, after the landing's own.
#[test]
fn a_landing_no_request_answers_is_told_by_a_notification() {
    let mut h = H::loaded("dock");
    let reserved = h.send("fire", json!({}));
    assert_eq!(
        reserved.last().unwrap()["result"]["reserved"][0]["transition"],
        "Load",
        "{reserved:#?}"
    );
    let (address, _, bay) = yard_and_bay(&mut h);
    h.shared.asked();
    h.shared.fail("Bays");
    let lines = h.send("fire", json!({"transition": "Turn"}));
    let answered = lines
        .iter()
        .position(|line| line.get("id").is_some())
        .expect("the fire is answered");
    assert_eq!(
        lines[answered]["result"]["firings"][0]["transition"], "Turn",
        "answered at its launch: {lines:#?}"
    );
    let after = &lines[answered + 1..];
    let told = told(after);
    let landed = told
        .iter()
        .position(|method| method == "landed")
        .expect("Turn lands");
    let key_failed = told
        .iter()
        .position(|method| method == "key_failed")
        .expect("the key is told");
    assert!(landed < key_failed, "after the landing: {told:?}");
    let notification = after
        .iter()
        .find(|line| line["method"] == "key_failed")
        .expect("the key is told");
    let mut data = json!({"key": "crates", "place": "Bays", "token": bay});
    data["path"] = address["path"].clone();
    data["nested_id"] = address["nested_id"].clone();
    let params = &notification["params"];
    assert_eq!(params["data"], data);
    assert_eq!(params["error_type"], "KeyRefused");
    assert_eq!(params["running"], false);
    assert!(
        params["message"]
            .as_str()
            .is_some_and(|message| message.contains("the Bays key broke")),
        "{params}"
    );
    assert_eq!(
        h.shared.asked(),
        ["Yards(1)", "Bays(1)"],
        "the yard's as its landing is told with its keys, the bay's as the call ended"
    );
    let nested_id = address["nested_id"].as_str().expect("the yard").to_owned();
    assert_eq!(h.tokens("Bays", Some(&nested_id))[0]["keys"], json!({}));
}

/// Where the yard's key fails too, asked first, as the landing's own line
/// tells the yard with its keys, `data` names the bay's all the same, the
/// innermost, and the message the bay's and then the yard's: in the answer
/// of the `fire`, in a running net's stop and in a notification.
#[test]
fn the_innermost_key_is_named_though_an_event_read_the_outer_first() {
    for (net, request, told_by) in [
        ("dock, inline", "fire", "answer"),
        ("dock, inline", "start", "execution_stopped"),
        ("dock", "start", "execution_stopped"),
        ("dock", "fire", "key_failed"),
    ] {
        let mut h = H::loaded(net);
        h.send("fire", json!({}));
        let (address, _, bay) = yard_and_bay(&mut h);
        h.shared.asked();
        h.shared.fail("Bays");
        h.shared.fail("Yards");
        let lines = h.send(request, json!({}));
        let case = format!("{net}, {request}");
        assert_eq!(h.shared.asked(), ["Yards(1)", "Bays(1)"], "{case}");
        let found: Vec<&Value> = lines
            .iter()
            .filter_map(|line| {
                let by = line["method"].as_str().unwrap_or("answer");
                let body = if by == "answer" { "error" } else { "params" };
                (by == told_by && line[body].get("data").is_some()).then(|| &line[body])
            })
            .collect();
        let [found] = found[..] else {
            panic!("{case}, told once: {lines:#?}");
        };
        let mut data = json!({"key": "crates", "place": "Bays", "token": bay});
        data["path"] = address["path"].clone();
        data["nested_id"] = address["nested_id"].clone();
        assert_eq!(found["data"], data, "{case}");
        let message = found["message"].as_str().expect("words");
        let at = |words: &str| message.find(words).expect(words);
        assert!(
            at("the Bays key broke") < at("the Yards key broke"),
            "{case}: {message}"
        );
    }
}

/// A request that fails a key while the net runs is answered `key_failed`,
/// and the run goes on: only what the run does stops it.
#[test]
fn a_request_that_fails_a_key_while_the_net_runs_leaves_it_running() {
    let mut h = H::loaded("tanks, kept running");
    let started = h.send("start", json!({}));
    assert!(
        started.iter().any(|line| line["method"] == "idle"),
        "the run idles: {started:#?}"
    );
    let tank = h.tokens("Tanks", None)[0].clone();
    let nested_id = tank["nets"][0]["nested_id"]
        .as_str()
        .expect("a net")
        .to_owned();
    let lines = h.send(
        "inject",
        json!({"place": "Level", "nested_id": nested_id, "token": -10}),
    );
    let (answer, notified) = lines.split_last().expect("an answer");
    assert_eq!(answer["error"]["code"], "key_failed", "{answer}");
    assert!(
        !notified
            .iter()
            .any(|line| line["method"] == "execution_stopped"),
        "the run goes on: {notified:#?}"
    );
    assert_eq!(h.result("get_state", json!({}))["running"], true);
}

/// A transition function's put of a token whose key cannot be read is no
/// change, and no `key_failed`: it fails the firing's try, though the function
/// makes nothing of the refusal, of `kind` `transition_function` (PROTOCOL.md
/// §12.7), and another follows.
#[test]
fn a_function_s_put_whose_key_fails_is_told_as_a_failed_try() {
    let mut h = H::loaded("yard");
    let shed = h.tokens("Sheds", None)[0].clone();
    let nested_id = shed["nets"][0]["nested_id"].as_str().expect("a net");
    let lines = h.send("fire", json!({"transition": "Weigh"}));
    let told = told(&lines);
    assert!(
        !told.iter().any(|method| method == "key_failed"),
        "{told:?}"
    );
    let failed = lines.iter().find(|line| line["method"] == "try_failed");
    let failed = &failed.unwrap_or_else(|| panic!("{lines:#?}"))["params"];
    assert_eq!(
        (&failed["kind"], &failed["try_number"]),
        (&json!("transition_function"), &json!(1))
    );
    assert_eq!(failed["next_try_at"], "2030-01-01T00:01:00.000Z");
    let error = failed["error"].as_str().expect("words");
    assert!(error.contains("\"weight\""), "{error}");
    let answer = &lines.last().expect("an answer")["result"];
    assert_eq!(answer["firings"][0]["transition"], "Weigh", "{answer}");

    h.send("advance", json!({}));
    let lines = h.send("step", json!({}));
    let failed = lines.iter().find(|line| line["method"] == "failed");
    let failed = &failed.unwrap_or_else(|| panic!("{lines:#?}"))["params"];
    assert_eq!(failed["kind"], "transition_function", "{failed}");
    assert!(h.tokens("Scales", Some(nested_id)).is_empty());
}
