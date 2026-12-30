//! The `execution_stopped` of a run that did not fail says why it ended, as the
//! summary of the library's run does (PROTOCOL.md §6.3, §7.2, `rules/firing.md`
//! 36): `ended_because`, the primary reason, `reasons`, every one that holds,
//! and `waits_for`, everything the run waits for with what holds it back, each
//! path from the loaded net down. `reason` goes by the primary reason:
//! `"until_reached"` wherever the clock reads the run's `until`.
//!
//! Nothing waits by time: the clock stands still, or its source of real time is
//! moved by hand.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{
    Clock, Lent, ManualTime, Net, NetBuilder, ReadArc, Stepping, TakeArc, Timing, TransitionBuilder,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::{gate, why};

use gate::{Wakes, settle};
use why::without_why;

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    UNIX_EPOCH + secs(1_797_066_000)
}

/// The instant `seconds` after nine, as the wire writes it.
fn at(seconds: u64) -> String {
    format!("2026-12-12T09:00:{seconds:02}.000Z")
}

/// An owner that has loaded a net of what `make` adds, on a clock that stands
/// still, or moves with `hand`.
struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    next: u64,
}

impl H {
    fn load(moving: bool, make: impl Fn(&mut NetBuilder) + Send + Sync + 'static) -> H {
        let hand = ManualTime::new(nine());
        let source = hand.clone();
        let entry = NetEntry::new("net", move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::real().source(source.clone()));
            make(&mut b);
            Ok(b.build()?)
        });
        let mut owner = Owner::new(vec![entry], Default::default(), secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            hand,
            next: 0,
        };
        let rate = u8::from(moving);
        let clock = json!({"kind": "simulated", "start": at(0), "rate": rate});
        h.send("load", json!({"net": "net", "clock": clock}));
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
}

/// The params of the one `execution_stopped` of `lines`.
fn stop(lines: &[Value]) -> Value {
    let is_stop = |line: &&Value| line["method"] == "execution_stopped";
    let stops: Vec<&Value> = lines.iter().filter(is_stop).collect();
    assert_eq!(stops.len(), 1, "{lines:#?}");
    stops[0]["params"].clone()
}

/// Asserts the reason, every reason, the primary first, and what is waited for,
/// `null` for nothing.
#[track_caller]
fn assert_why(lines: &[Value], reason: &str, reasons: &[&str], waits_for: &Value) {
    let params = stop(lines);
    without_why(&params);
    assert_eq!(params["reason"], reason);
    assert_eq!(params["ended_because"], reasons[0]);
    assert_eq!(params["reasons"], json!(reasons));
    assert_eq!(&params["waits_for"], waits_for);
}

/// `name`, inline, which takes the one token of a place of its own.
fn one<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let place = b.place::<u32>(format!("{name} in"));
    b.seed(place, [1]);
    let x = (TakeArc::new(place).named("x"),);
    let mut work = b.transition(name, x, (), |_: Lent<u32>| {});
    work.inline();
    work
}

fn hold(b: &mut NetBuilder) {
    one(b, "Hold").waits_for_launch();
}

fn ring(b: &mut NetBuilder) {
    one(b, "Ring").timing(Timing::after(secs(10)));
}

fn empty(b: &mut NetBuilder) {
    b.place::<u32>("In");
}

fn holds() -> Value {
    json!({
        "kind": "launch",
        "words": "firing 1 of transition \"Hold\" waits for a launch",
        "transition": "Hold",
        "firing": 1,
    })
}

#[test]
fn a_run_with_nothing_left_is_at_rest() {
    let lines = H::load(false, empty).send("start", json!({}));
    assert_why(&lines, "no_enabled_transitions", &["at_rest"], &Value::Null);
}

#[test]
fn a_run_that_waits_names_everything_what_has_an_instant_first() {
    let mut h = H::load(false, |b| {
        hold(b);
        ring(b);
    });
    let words = "waits for the clock: transition \"Ring\" is due to fire at";
    let rings = json!({
        "kind": "clock",
        "words": format!("{words} {}", at(10)),
        "transition": "Ring",
        "at": at(10),
        "what": "fire",
    });
    let lines = h.send("start", json!({}));
    assert_why(&lines, "waiting", &["waiting"], &json!([rings, holds()]));
}

#[test]
fn a_run_that_reached_its_until_with_nothing_due_says_what_else_it_waits_for() {
    let until = json!({"until": at(5)});
    let lines = H::load(false, hold).send("start", until.clone());
    let reasons = ["instant_reached", "waiting"];
    assert_why(&lines, "until_reached", &reasons, &json!([holds()]));
    assert!(
        stop(&lines).get("waiting").is_none(),
        "nothing was due by then"
    );
    let lines = H::load(false, empty).send("start", until.clone());
    let reasons = ["instant_reached", "at_rest"];
    assert_why(&lines, "until_reached", &reasons, &Value::Null);
    // What is due later is not named.
    let lines = H::load(false, ring).send("start", until);
    assert_why(&lines, "until_reached", &["instant_reached"], &Value::Null);
}

/// At its `until` the reason is the instant, on either clock, where it was
/// `"waiting"`.
#[test]
fn something_due_that_the_run_does_not_fire_is_named_with_why() {
    for (moving, until) in [(false, 4), (false, 9), (true, 4), (true, 9)] {
        let mut h = H::load(moving, |b| {
            let mut inner = NetBuilder::new();
            inner.exposed();
            one(&mut inner, "Ping").timing(Timing::after(secs(4)));
            let lot = b.place_nested::<Net>("Lot");
            b.stepping(lot, Stepping::Passive);
            b.seed(lot, [inner.build().unwrap()]);
        });
        let mut lines = h.send("start", json!({"until": at(until)}));
        if moving {
            h.hand.move_on(secs(until));
            lines.extend(h.input(Input::Tick));
        }
        let params = stop(&lines);
        without_why(&params);
        let reached = moving || until == 4;
        let (reason, reasons) = match reached {
            true => ("until_reached", json!(["instant_reached", "waiting"])),
            false => ("waiting", json!(["waiting"])),
        };
        assert_eq!(
            (&params["reason"], &params["reasons"]),
            (&json!(reason), &reasons)
        );
        let [ping] = &params["waits_for"].as_array().unwrap()[..] else {
            panic!("{params}");
        };
        assert_eq!(ping["path"][0]["place"], "Lot");
        assert!(ping["nested_id"].is_string());
        assert_eq!(
            [
                &ping["kind"],
                &ping["what"],
                &ping["transition"],
                &ping["at"]
            ],
            ["clock", "fire", "Ping", at(4).as_str()]
        );
        let passive = json!([{"kind": "not_fired_here", "why": "passive"}]);
        assert_eq!(ping["held_back_by"], passive);
        assert_eq!(params["waiting"]["transition"], "Ping");
        assert_eq!(params["next_due"], at(4));
    }
}

/// In a subnet, `Look`, reserved, reads the tool that `Grind` would take.
/// `Hold`, reserved in the loaded net, is switched off.
#[test]
fn what_holds_a_thing_back_names_its_holder_from_the_loaded_net_down() {
    let mut h = H::load(false, |b| {
        let mut shed = NetBuilder::new();
        shed.exposed();
        let tools = shed.place::<u32>("Tools");
        let looks = shed.place::<u32>("Looks");
        shed.seed(tools, [1]);
        shed.seed(looks, [1]);
        let arcs = (
            ReadArc::new(tools).named("tool"),
            TakeArc::new(looks).named("look"),
        );
        shed.transition("Look", arcs, (), |_: &u32, _: Lent<u32>| {})
            .waits_for_launch();
        let tool = (TakeArc::new(tools).named("tool"),);
        shed.transition("Grind", tool, (), |_: Lent<u32>| {})
            .inline()
            .priority(-1.0);
        b.subnet_place("Shed", shed.build().unwrap());
        hold(b);
    });
    h.send("start", json!({}));
    h.send("switch_off", json!({"transition": "Hold"}));
    let params = stop(&h.send("start", json!({})));
    without_why(&params);
    assert_eq!(params["reason"], "waiting");
    let [held, look, grind] = &params["waits_for"].as_array().unwrap()[..] else {
        panic!("{params}");
    };
    let mut switched_off = holds();
    switched_off["held_back_by"] = json!([{"kind": "switched_off"}]);
    assert_eq!(*held, switched_off);
    let path = json!([{"place": "Shed"}]);
    assert_eq!((&look["kind"], &look["path"]), (&json!("launch"), &path));
    assert!(look.get("held_back_by").is_none());
    assert_eq!(
        (&grind["kind"], &grind["path"]),
        (&json!("free_token"), &path)
    );
    let by = &grind["held_back_by"][0];
    assert_eq!(
        [&by["kind"], &by["use"], &by["token"]["place"]],
        ["token", "take", "Tools"]
    );
    let holder = json!({
        "firing": 1, "transition": "Look", "path": path, "nested_id": grind["nested_id"],
        "state": "reads",
    });
    assert_eq!(by["holder"], holder);
}

/// The words name a net as a request addresses it, by its nested id, or by the
/// name `load` gave it: here `Look` of the loaded net reads the car.
#[test]
fn the_words_name_a_holder_s_net_as_a_request_does() {
    let mut h = H::load(false, |b| {
        let mut car = NetBuilder::new();
        car.exposed();
        one(&mut car, "Wash");
        let cars = b.place_nested::<Net>("Cars");
        let looks = b.place::<u32>("Looks");
        b.seed(cars, [car.build().unwrap()]);
        b.seed(looks, [1]);
        let arcs = (
            ReadArc::new(cars).named("car"),
            TakeArc::new(looks).named("x"),
        );
        b.transition("Look", arcs, (), |_: &Net, _: Lent<u32>| {})
            .priority(1.0)
            .waits_for_launch();
    });
    h.send("fire", json!({"transition": "Look"}));
    let params = stop(&h.send("start", json!({})));
    without_why(&params);
    let held = &params["waits_for"][1];
    assert_eq!(
        (&held["kind"], &held["path"][0]["place"]),
        (&json!("held"), &json!("Cars"))
    );
    assert_eq!(
        held["words"],
        "the net has something enabled and is held by firing 1 of transition \"Look\" of net \
         \"net\", until it lands or is cancelled (in the net of token 0 of place \"Cars\")"
    );
    assert_eq!(held["held_back_by"][0]["kind"], "held_net");
    assert_eq!(held["held_back_by"][0]["holder"]["transition"], "Look");
}

/// `Grind`, of a higher priority, outranks `Paint`.
#[test]
fn what_outranks_a_thing_is_named() {
    let mut h = H::load(false, |b| {
        let tools = b.place::<u32>("Tools");
        let looks = b.place::<u32>("Looks");
        b.seed(tools, [1]);
        b.seed(looks, [1]);
        let arcs = (
            ReadArc::new(tools).named("tool"),
            TakeArc::new(looks).named("look"),
        );
        b.transition("Look", arcs, (), |_: &u32, _: Lent<u32>| {})
            .priority(2.0)
            .waits_for_launch();
        let tool = (TakeArc::new(tools).named("tool"),);
        b.transition("Grind", tool, (), |_: Lent<u32>| {})
            .inline()
            .priority(1.0);
        one(b, "Paint").timing(Timing::after(secs(0)));
    });
    let params = stop(&h.send("start", json!({"until": at(0)})));
    without_why(&params);
    let by =
        json!([{"kind": "outranked", "outranked_by": {"transition": "Grind", "priority": 1.0}}]);
    assert_eq!(params["waits_for"][0]["transition"], "Paint");
    assert_eq!(params["waits_for"][0]["held_back_by"], by);
}

#[test]
fn a_run_that_fails_gives_its_error_and_no_reason_of_these() {
    let mut h = H::load(false, |b| {
        b.transition("Work", (), (), || {
            Err::<(), _>(std::io::Error::other("broken"))
        })
        .inline();
    });
    let params = stop(&h.send("start", json!({})));
    assert_eq!(params["reason"], "transition_failed");
    for field in ["ended_because", "reasons", "waits_for"] {
        assert!(params.get(field).is_none(), "{params}");
    }
}
