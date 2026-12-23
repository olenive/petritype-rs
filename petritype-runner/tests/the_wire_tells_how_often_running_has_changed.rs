//! `running_stamp` stands beside `running` wherever that is told
//! (PROTOCOL.md §4): it counts from 0 and rises by one each time `running`
//! changes, whatever changed it, a `start`, a `stop`, a run that ends by
//! itself or on a failure, a `reset` or a `load` that ends one, and at
//! nothing else. It goes on through a `reset` and a `load`.

use std::time::Duration;

use petritype::{Guard, Lent, Net, NetBuilder, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Hosting, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

/// `In -Move-> Out`, one token in `In`, `Move` inline and failing where
/// `fails`, its guard panicking where `undecided`.
fn chain(fails: bool, undecided: bool) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let (input, out) = (b.place::<u32>("In"), b.place::<u32>("Out"));
    b.seed(input, [1]);
    let mut transition = b.transition(
        "Move",
        (TakeArc::new(input).named("x"),),
        (out.named("y"),),
        move |x: Lent<u32>| match fails {
            true => Err(std::io::Error::other("it broke")),
            false => Ok((*x,)),
        },
    );
    transition.inline();
    if undecided {
        transition.guard(Guard::function("undecided", ("x",), |_: &u32| {
            panic!("the guard broke")
        }));
    }
    Ok(b.build()?)
}

/// `Quay` holds one ship, and `Moor` waits for its launch, so that a run
/// reserves it and idles.
fn berths(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let (quay, moored) = (b.place::<u32>("Quay"), b.place::<u32>("Moored"));
    b.seed(quay, [1]);
    b.transition(
        "Moor",
        (TakeArc::new(quay).named("x"),),
        (moored.named("y"),),
        |x: Lent<u32>| (*x,),
    )
    .waits_for_launch();
    Ok(b.build()?)
}

/// `Toll` and `Strike`, each with a token, each held at `gate` on a thread
/// of its own: a run's own firing in flight and the host's beside it.
fn forge(gate: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    for (name, from) in [("Toll", "Bells"), ("Strike", "Iron")] {
        let place = b.place::<u32>(from);
        b.seed(place, [1]);
        let held = gate.clone();
        b.transition(
            name,
            (TakeArc::new(place).named("x"),),
            (),
            move |_: Lent<u32>| held.pass(),
        );
    }
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    next: u64,
}

impl H {
    /// An owner of every net here, `net` loaded.
    fn loaded(net: &str) -> H {
        let gate = Gate::new();
        let held = gate.clone();
        let nets = vec![
            NetEntry::new("chain", |_: &Params| chain(false, false)),
            NetEntry::new("fails", |_: &Params| chain(true, false)),
            NetEntry::new("undecided", |_: &Params| chain(false, true)),
            NetEntry::new("berths", berths).hosting(Hosting::Continuous),
            NetEntry::new("forge", move |_: &Params| forge(&held)),
            NetEntry::new("broken", |_: &Params| -> Result<Net, LoadError> {
                Err(LoadError::Other("it does not build".into()))
            }),
        ];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            next: 0,
        };
        let lines = h.send("load", json!({"net": net}));
        assert_eq!(tags(&lines), ["load_progress", "reloaded", "result"]);
        assert_eq!(runs(&lines), vec![(false, 0); told(&lines)], "{lines:#?}");
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, request, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    /// What the answer to `method` says of the run.
    fn answered(&mut self, method: &str) -> (bool, u64) {
        let lines = self.send(method, json!({}));
        let answer: Vec<Value> = lines
            .into_iter()
            .filter(|line| line.get("result").is_some())
            .collect();
        runs(&answer)[0]
    }
}

/// Each line's `method`, `result` for an answer and `error` for a refusal.
fn tags(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .map(|line| match line["method"].as_str() {
            Some(method) => method,
            None if line.get("error").is_some() => "error",
            None => "result",
        })
        .collect()
}

/// `running` and `running_stamp` as each of `lines` that tells them does,
/// both or neither: a notification, or an answer. A `nested` line and the
/// event in it say the same.
fn runs(lines: &[Value]) -> Vec<(bool, u64)> {
    let pair = |body: &Value| {
        let running = body["running"].as_bool()?;
        let stamp = body["running_stamp"].as_u64();
        Some((running, stamp.unwrap_or_else(|| panic!("no stamp: {body}"))))
    };
    lines
        .iter()
        .filter_map(|line| {
            let found = pair(line.get("params").unwrap_or(&line["result"]));
            if line["method"] == "nested" {
                assert_eq!(pair(&line["params"]["event"]["params"]), found, "{line}");
            }
            found
        })
        .collect()
}

/// How many of `lines` tell whether the net runs.
fn told(lines: &[Value]) -> usize {
    runs(lines).len()
}

/// 0 until the first `start`; a `start` of a running net and a `stop` of
/// one at rest change nothing.
#[test]
fn running_stamp_counts_the_changes_of_running_and_no_request() {
    let mut h = H::loaded("berths");
    let told = ["start", "start", "stop", "stop"].map(|method| h.answered(method));
    assert_eq!(told, [(true, 1), (true, 1), (false, 2), (false, 2)]);
    assert_eq!(h.answered("get_state"), (false, 2));
    assert_eq!(h.answered("start"), (true, 3));
}

/// The `execution_stopped` of a run that ends by itself, on a failed firing
/// or on a choice that fails is the first line at the raised stamp.
#[test]
fn the_end_of_a_run_raises_running_stamp_by_one_as_it_is_told() {
    for (net, reason) in [
        ("chain", "no_enabled_transitions"),
        ("fails", "transition_failed"),
        ("undecided", "transition_failed"),
    ] {
        let mut h = H::loaded(net);
        let lines = h.send("start", json!({}));
        let (stopped, before) = lines.split_last().unwrap();
        assert_eq!(stopped["params"]["reason"], reason, "{net}: {lines:#?}");
        assert_eq!(runs(before), vec![(true, 1); before.len()], "{net}");
        assert_eq!(runs(std::slice::from_ref(stopped)), [(false, 2)], "{net}");
        assert_eq!(h.answered("get_state"), (false, 2), "{net}");
    }
}

/// The run ends first (PROTOCOL.md §6.3), so the `failed` of the
/// reservation the request cancels says `running: false` already, at the
/// raised stamp, and so does every line after it. A `load_progress` comes
/// before the net is built, while the run goes.
#[test]
fn a_reset_or_a_load_ends_the_run_before_it_tells_anything_else() {
    for (method, params) in [("reset", json!({})), ("load", json!({"net": "berths"}))] {
        let mut h = H::loaded("berths");
        let started = h.send("start", json!({}));
        assert_eq!(tags(&started), ["result", "reserved", "enabled", "idle"]);
        assert_eq!(runs(&started), [(true, 1); 4]);
        let mut lines = h.send(method, params);
        if method == "load" {
            let building = lines.remove(0);
            assert_eq!(building["method"], "load_progress");
            assert_eq!(runs(&[building]), [(true, 1)]);
        }
        assert_eq!(tags(&lines), ["failed", "enabled", "reloaded", "result"]);
        assert_eq!(lines[0]["params"]["kind"], "cancelled");
        assert_eq!(runs(&lines), vec![(false, 2); told(&lines)], "{lines:#?}");
        assert_eq!(h.answered("start"), (true, 3), "it goes on in the next net");
    }
}

/// The same with the run's own firing in flight, and the host's, whose
/// answer waits and is written as the `reset` cancels it.
#[test]
fn a_reset_ends_the_run_before_an_answer_that_waited_is_written() {
    let mut h = H::loaded("forge");
    h.send("start", json!({}));
    h.send("fire", json!({"transition": "Strike", "wait": true}));
    let lines = h.send("reset", json!({}));
    let told_of = tags(&lines);
    let count = |tag| told_of.iter().filter(|each| **each == tag).count();
    assert_eq!((count("failed"), count("result")), (2, 2), "{told_of:?}");
    assert_eq!(runs(&lines), vec![(false, 2); told(&lines)], "{lines:#?}");
    h.gate.open();
    h.wakes.take(2);
}

/// A `load` that builds no net leaves the run, and its stamp, as they were.
#[test]
fn a_load_that_fails_leaves_the_run_and_its_stamp() {
    let mut h = H::loaded("berths");
    h.send("start", json!({}));
    let lines = h.send("load", json!({"net": "broken"}));
    assert_eq!(tags(&lines), ["load_progress", "error"]);
    assert_eq!(runs(&lines), [(true, 1)]);
    assert_eq!(h.answered("get_state"), (true, 1));
}
