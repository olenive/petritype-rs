//! A started net's turn tells `enabled` once, after the turn's last change,
//! as the Python runner's does (PROTOCOL.md §7.2): it launches the tries due
//! in the tree and then makes its own firing, and a reader is told what
//! both came to, not what lay between them. A turn that ends early, on a
//! failure or with nothing more to do, tells it before its stop and before
//! the answers its landings complete. So does a request's own call. The
//! lines are those of the Python runner over the same nets.
//!
//! The clock is simulated: it stands still, or goes by a `ManualTime` the
//! test moves. No test waits by time.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use petritype::{
    Clock, Guard, Lent, ManualTime, Net, NetBuilder, PlaceRef, SystemTime, TakeArc, Timing,
    TransitionBuilder,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes};

/// 2027-01-15T08:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// Why `Open` fails.
#[derive(Debug)]
struct Stuck;

impl std::fmt::Display for Stuck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the lid is stuck")
    }
}

impl std::error::Error for Stuck {}

/// Adds `Lids [lids] -Open-> Opened`: `Open` fails the calls `plan` says, in
/// order, tries again a second after, and waits at `gate` where it is given
/// one, on a thread; without, it runs inline.
fn open(b: &mut NetBuilder, lids: u32, plan: &[bool], gate: Option<&Gate>, tries: u32) {
    open_taking(b, lids, plan, (gate, None), tries);
}

/// [`open`], each lid that opens moving `hand` on by a minute: `Opened`.
fn open_taking(
    b: &mut NetBuilder,
    lids: u32,
    plan: &[bool],
    (gate, hand): (Option<&Gate>, Option<&ManualTime>),
    tries: u32,
) -> PlaceRef<u32> {
    let waiting = b.place::<u32>("Lids");
    let opened = b.place::<u32>("Opened");
    b.serializable(waiting);
    b.serializable(opened);
    b.seed(waiting, 1..=lids);
    let plan = Mutex::new(plan.iter().copied().collect::<VecDeque<bool>>());
    let (held, hand) = (gate.cloned(), hand.cloned());
    let mut open = b.transition(
        "Open",
        (TakeArc::new(waiting).named("lid"),),
        (opened.named("opened"),),
        move |lid: Lent<u32>| {
            if !plan.lock().unwrap().pop_front().unwrap_or(true) {
                return Err(Stuck);
            }
            if let Some(gate) = &held {
                gate.pass();
            }
            if let Some(hand) = &hand {
                hand.move_on(Duration::from_secs(60));
            }
            Ok((*lid,))
        },
    );
    open.tries(tries)
        .wait_between_tries(Timing::after(Duration::from_secs(1)));
    if gate.is_none() {
        open.inline();
    }
    opened
}

/// Adds `Paints [1] -Mix-> Mixed`, as `open` does `Open`, and with what
/// `declare` declares.
fn mix(b: &mut NetBuilder, gate: Option<&Gate>, declare: impl FnOnce(&mut TransitionBuilder<'_>)) {
    let paints = b.place::<u32>("Paints");
    let mixed = b.place::<u32>("Mixed");
    b.serializable(paints);
    b.serializable(mixed);
    b.seed(paints, [2]);
    let held = gate.cloned();
    let mut mix = b.transition(
        "Mix",
        (TakeArc::new(paints).named("paint"),),
        (mixed.named("mixed"),),
        move |paint: Lent<u32>| {
            if let Some(gate) = &held {
                gate.pass();
            }
            (*paint,)
        },
    );
    if gate.is_none() {
        mix.inline();
    }
    declare(&mut mix);
}

/// The nets of this file, by name.
fn build(name: &str, gate: &Gate, hand: &ManualTime) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inside = |lids: u32, plan: &[bool], gate: Option<&Gate>| {
        let mut inner = NetBuilder::new();
        open(&mut inner, lids, plan, gate, 3);
        inner.build()
    };
    match name {
        "on threads" => {
            open(&mut b, 1, &[false], Some(gate), 3);
            mix(&mut b, Some(gate), |_| {});
        }
        "the try inline" => {
            open(&mut b, 1, &[false], None, 3);
            mix(&mut b, Some(gate), |_| {});
        }
        "alone" => open(&mut b, 1, &[false], None, 3),
        "inline" => {
            open(&mut b, 1, &[false], None, 3);
            mix(&mut b, None, |_| {});
        }
        "packed" => {
            let opened = open_taking(&mut b, 1, &[false], (None, None), 3);
            let packed = b.place::<u32>("Packed");
            b.serializable(packed);
            b.transition(
                "Pack",
                (TakeArc::new(opened).named("lid"),),
                (packed.named("packed"),),
                |lid: Lent<u32>| (*lid,),
            )
            .inline();
        }
        "the last try fails" => {
            open(&mut b, 1, &[false, false], None, 2);
            mix(&mut b, None, |_| {});
        }
        "the choice fails" => {
            open(&mut b, 2, &[false], None, 3);
            mix(&mut b, None, |mix| {
                mix.guard(Guard::function("broken", ("paint",), |_: &u32| {
                    panic!("the guard is broken")
                }));
            });
        }
        "inside" => {
            let shelf = b.place_nested::<Net>("Shelf");
            b.seed(shelf, [inside(2, &[false], None)?]);
            mix(&mut b, None, |mix| {
                mix.priority(-1.0);
            });
        }
        "a key that fails" => {
            let shelf = b.place_nested::<Net>("Shelf");
            b.key(shelf, "opened", |net: &Net| {
                let opened = net.count(net.place_named("Opened").expect("Opened"));
                assert_eq!(opened, 0, "the count is broken");
                0_i64
            });
            b.seed(shelf, [inside(2, &[false], None)?]);
        }
        "a first firing inside" => {
            let shelf = b.place_nested::<Net>("Shelf");
            b.seed(shelf, [inside(2, &[], None)?]);
        }
        "past its until" => {
            open_taking(&mut b, 2, &[false], (None, Some(hand)), 3);
        }
        "beside a function out of time" => {
            open(&mut b, 1, &[false], None, 3);
            let pots = b.place::<u32>("Pots");
            b.seed(pots, [1, 2]);
            let held = gate.clone();
            let pot = TakeArc::new(pots).named("pot");
            b.transition("Dry", (pot,), (), move |_: Lent<u32>| held.pass())
                .real_time_limit(Duration::from_millis(500))
                .switched_off_when_failed(true)
                .auto_concurrency(2);
        }
        other => panic!("no net is named {other:?}"),
    }
    Ok(b.build()?)
}

/// The runner over one of the nets, on a clock that goes by `hand`, or
/// stands still.
struct Run {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    gate: Gate,
    /// Whether its transition functions run on threads.
    threads: bool,
    moves: bool,
    asked: u64,
}

impl Run {
    fn of(name: &'static str, moves: bool) -> Run {
        let (hand, gate) = (ManualTime::new(nine()), Gate::new());
        let (source, held) = (hand.clone(), gate.clone());
        let factory = move |_: &petritype_runner::Params| {
            let mut net = build(name, &held, &source)?;
            // `load` names the clock, which keeps this source of real time.
            net.set_clock(Clock::real().source(source.clone()))
                .expect("a net just built is at rest");
            Ok(net)
        };
        let mut owner = Owner::new(
            vec![NetEntry::new("net", factory)],
            Default::default(),
            Duration::from_secs(30),
        );
        let wakes = Wakes::of(&mut owner);
        let mut run = Run {
            owner,
            wakes,
            hand,
            gate,
            threads: name == "on threads",
            moves,
            asked: 0,
        };
        let rate = u32::from(moves);
        let clock = json!({"kind": "simulated", "start": "2027-01-15T08:00:00.000Z", "rate": rate});
        let lines = run.send("load", json!({"net": "net", "threads": 4, "clock": clock}));
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
        run
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.asked += 1;
        let request = Request {
            id: self.asked.to_string(),
            method: method.into(),
            params,
        };
        lines(self.owner.handle(Input::Request(request)))
    }

    /// Comes to the instant `Open`'s next try is due, its first having
    /// failed, and starts the net: what the start's first turn told.
    fn started_at_a_try(&mut self, first: Value) -> Vec<String> {
        self.started_until(first, json!({}))
    }

    /// [`started_at_a_try`](Run::started_at_a_try), the `start` with these
    /// params.
    fn started_until(&mut self, first: Value, start: Value) -> Vec<String> {
        self.send("fire", first);
        if self.threads {
            // The first try's return, which lands its failure.
            self.wakes.take(1);
            self.owner.handle(Input::Returned);
        }
        if self.moves {
            self.hand.move_on(Duration::from_secs(1));
        } else {
            self.send("advance", json!({}));
        }
        said(&self.send("start", start))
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

/// Each line by its method, one of a net inside after `nested`, an
/// `enabled` with the enabling degree of each transition it tells and the
/// threads in use, an answer as `answer` and a stop with its reason.
fn said(lines: &[Value]) -> Vec<String> {
    fn one(line: &Value) -> String {
        let params = &line["params"];
        match line["method"].as_str() {
            None => "answer".to_owned(),
            Some("nested") => format!("nested {}", one(&params["event"])),
            Some("enabled") => {
                let mut words = "enabled".to_owned();
                for (name, entry) in params["transitions"].as_object().unwrap() {
                    words += &format!(" {name} {}", entry["enabling_degree"]);
                }
                if let Some(threads) = params.get("threads") {
                    words += &format!(", in use {}", threads["in_use"]);
                }
                words
            }
            Some("execution_stopped") => {
                format!("stopped {}", params["reason"].as_str().unwrap())
            }
            Some(method) => method.to_owned(),
        }
    }
    lines.iter().map(one).collect()
}

fn named() -> Value {
    json!({"transition": "Open", "wait": true})
}

/// The turn launches `Open`'s next try, which lands inline, and then `Mix`, on a
/// thread: one `enabled`, with the thread in use.
#[test]
fn a_turn_that_launches_a_try_and_a_firing_tells_it_once() {
    let mut run = Run::of("the try inline", false);
    let told = run.started_at_a_try(json!({"transition": "Open"}));
    run.gate.open();
    assert_eq!(
        told,
        [
            "answer",
            "try_launched",
            "landed",
            "launched",
            "enabled Mix 0, in use [[1,1]]",
        ]
    );
}

/// The turn launches `Open`'s next try on a thread, and nothing beside it
/// (`rules/firing.md` 4): one `enabled`.
#[test]
fn a_turn_that_launches_a_due_try_on_a_thread_fires_nothing_beside_it_and_tells_one() {
    let mut run = Run::of("on threads", false);
    let told = run.started_at_a_try(json!({"transition": "Open", "wait": false}));
    run.gate.open();
    assert_eq!(told, ["answer", "try_launched", "enabled, in use [[1,1]]"]);
}

/// So does a request's own call, a `fire` or a `step`, which launches the due
/// try and then `Mix`.
#[test]
fn a_request_s_own_call_that_launches_a_try_and_a_firing_tells_it_once() {
    let fire = json!({"transition": "Mix", "wait": false});
    for (method, params) in [("fire", fire), ("step", json!({}))] {
        let mut run = Run::of("on threads", false);
        run.send("fire", json!({"transition": "Open", "wait": false}));
        run.wakes.take(1);
        run.owner.handle(Input::Returned);
        run.send("advance", json!({}));
        let told = said(&run.send(method, params));
        run.gate.open();
        assert_eq!(
            told,
            [
                "try_launched",
                "launched",
                "enabled Mix 0, in use [[1,2]]",
                "answer",
            ],
            "{method}"
        );
    }
}

/// Both inline, they land within the turn: one `enabled` after both, then
/// the answer that waited for the first.
#[test]
fn a_turn_whose_try_and_firing_land_in_it_tells_it_once() {
    for moves in [false, true] {
        let told = Run::of("inline", moves).started_at_a_try(named());
        let turn = ["answer", "try_launched", "landed", "launched", "landed"];
        let mut expected = [&turn[..], &["enabled Mix 0"]].concat();
        expected.extend(moves.then_some("answer"));
        assert_eq!(told, expected, "the clock moves: {moves}");
    }
}

/// Where the try, landed, leaves everything as it was told last, nothing is
/// told; the answer it completes comes before the stop.
#[test]
fn a_turn_that_leaves_every_entry_as_it_was_tells_none() {
    for moves in [false, true] {
        let told = Run::of("alone", moves).started_at_a_try(named());
        let mut expected = vec!["answer", "try_launched", "landed"];
        expected.extend(moves.then_some("answer"));
        expected.push("stopped no_enabled_transitions");
        assert_eq!(told, expected, "the clock moves: {moves}");
    }
}

/// The turn that follows a run's own advance is a turn like any other, and
/// so is the one that follows a turn that ended within its call: `Open`'s try,
/// come due, lands, `Pack` takes what it opened, and nothing is told of what
/// lay between.
#[test]
fn a_run_s_next_turn_tells_none_of_what_lay_between_its_try_and_its_firing() {
    let mut run = Run::of("packed", false);
    let until = json!({"until": "2027-01-15T08:00:01.000Z"});
    let told = said(&run.send("start", until));
    assert_eq!(told, ["answer", "launched", "try_failed", "enabled Open 0"]);
    let mut told = Vec::new();
    while run.owner.wants_tick() {
        told.push(said(&lines(run.owner.handle(Input::Tick))));
    }
    assert_eq!(
        told,
        [
            vec!["clock"],
            vec!["try_launched", "landed", "launched", "landed"],
            vec!["stopped until_reached"],
        ]
    );
}

/// A turn whose try fails for good ends there: what that changed is told
/// before the answer and the stop, and `Mix` launches no more.
#[test]
fn a_turn_that_ends_on_a_failure_tells_it_before_its_stop() {
    for moves in [false, true] {
        let told = Run::of("the last try fails", moves).started_at_a_try(named());
        let mut expected = vec!["answer", "try_launched", "failed", "enabled Open 1"];
        expected.extend(moves.then_some("answer"));
        expected.push("stopped transition_failed");
        assert_eq!(told, expected, "the clock moves: {moves}");
    }
}

/// So does one whose try lands and whose choice then fails, a guard
/// panicking.
#[test]
fn a_turn_whose_choice_fails_tells_what_its_try_changed_before_its_stop() {
    for moves in [false, true] {
        let told = Run::of("the choice fails", moves).started_at_a_try(named());
        let mut expected = vec!["answer", "try_launched", "landed", "enabled Open 1"];
        expected.extend(moves.then_some("answer"));
        expected.push("stopped transition_failed");
        assert_eq!(told, expected, "the clock moves: {moves}");
    }
}

/// In a net inside, the try and the firing the turn then makes there, both
/// inline, leave its entry as it was, and nothing is told of it.
#[test]
fn a_turn_in_a_net_inside_tells_none_of_what_lay_between() {
    let told = Run::of("inside", true).started_at_a_try(json!({"wait": true}));
    assert_eq!(
        told,
        [
            "answer",
            "nested try_launched",
            "nested landed",
            "nested launched",
            "nested landed",
            "answer",
        ]
    );
}

/// An inline firing inside a net a token carries lands in the call that
/// launches it, a turn's or a request's own `fire`: what is told is what the
/// call came to, one lid opened and another ready.
#[test]
fn an_inline_firing_inside_tells_what_its_call_came_to() {
    let mut run = Run::of("a first firing inside", false);
    let fired = said(&run.send("fire", json!({})));
    assert_eq!(fired, ["nested launched", "nested landed", "answer"]);
    let mut run = Run::of("a first firing inside", false);
    let told = said(&run.send("start", json!({})));
    assert_eq!(told, ["answer", "nested launched", "nested landed"]);
}

/// A turn whose inline try takes the clock past the run's `until` makes no
/// firing of its own: what the try changed is told before the answer it
/// completes and the stop.
#[test]
fn a_turn_whose_try_passes_until_tells_what_it_changed_before_its_stop() {
    let until = json!({"until": "2027-01-15T08:00:30.000Z"});
    let told = Run::of("past its until", true).started_until(named(), until);
    assert_eq!(
        told,
        [
            "answer",
            "try_launched",
            "landed",
            "enabled Open 1",
            "answer",
            "stopped until_reached",
        ]
    );
}

/// A turn that finds a firing out of time whose function goes on launches
/// nothing more until that returns, and tells what it found: `Dry`, whose
/// failure switches it off and so stops no run.
#[test]
fn a_turn_that_waits_for_an_abandoned_function_tells_what_it_found() {
    let mut run = Run::of("beside a function out of time", true);
    run.send("fire", json!({"transition": "Open", "wait": false}));
    let pot = json!({"transition": "Dry", "wait": false});
    run.send("fire", pot);
    run.gate.arrivals(1);
    run.hand.move_on(Duration::from_millis(500));
    let told = said(&run.send("start", json!({})));
    run.gate.open();
    assert_eq!(told, ["answer", "failed", "switched", "enabled Dry 0",]);
}

/// A turn whose try lands and fails a key of the token that carries its net
/// ends there: what the try changed is told before the stop.
#[test]
fn a_turn_a_key_ends_tells_what_its_try_changed_before_its_stop() {
    let told = Run::of("a key that fails", false).started_at_a_try(json!({}));
    assert_eq!(
        told,
        [
            "answer",
            "nested try_launched",
            "nested landed",
            "nested enabled Open 1",
            "stopped key_failed",
        ]
    );
}
