//! An `advance` refused `due_first` tells on the wire everything it would
//! pass (PROTOCOL.md §3): its message says each, of three or fewer, and
//! `data.also` holds the others, each with its code and its words, in the
//! form a refused write has. Where one thing alone is passed there is no
//! `data`.

use std::time::Duration;

use petritype::{Clock, Lent, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

#[path = "../examples/parcel_runner/nets.rs"]
#[allow(
    dead_code,
    reason = "the conformance nets, of which this uses the bakery"
)]
mod nets;

// ----- the harness -----------------------------------------------------------------

struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    /// `net` of `entries`, loaded, on a clock that stands still at
    /// 2026-12-12T06:00:00Z.
    fn loaded(entries: Vec<NetEntry>, net: &str) -> H {
        let mut owner = Owner::new(entries, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            next: 0,
        };
        let clock = json!({"kind": "simulated", "start": "2026-12-12T06:00:00.000Z"});
        h.result("load", json!({"net": net, "threads": 4, "clock": clock}));
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let request = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, request, true)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }

    /// The error of an advance `by` seconds, which changes nothing and tells
    /// nothing else.
    fn refused_advance(&mut self, by: u64) -> Value {
        let lines = self.send("advance", json!({"by": by}));
        assert_eq!(lines.len(), 1, "{lines:#?}");
        assert!(lines[0].get("error").is_some(), "{lines:#?}");
        lines[0]["error"].clone()
    }
}

// ----- the bakery ------------------------------------------------------------------

/// The bakery with `Stir` and `Open` switched off, and `Rise` too, then on
/// again: `Rise` is due at 07:00, an hour after it was switched on, and
/// `Look` is asked again at 18:00. An advance past both is refused for both,
/// `Rise` first; one past `Rise` alone has no `data`.
#[test]
fn an_advance_past_a_timed_transition_and_a_recheck_tells_both() {
    let mut h = H::loaded(nets::bakery_registry(), "bakery");
    for transition in ["Rise", "Stir", "Open"] {
        h.result("switch_off", json!({"transition": transition}));
    }
    h.result("switch_on", json!({"transition": "Rise"}));
    let rise = "the clock stands still, and transition \"Rise\" of net \"bakery\" is due to fire \
                at 2026-12-12T07:00:00.000Z, before the instant asked: advance to that first, and \
                it happens when its net next chooses";
    let look = "transition \"Look\" of net \"bakery\" is due to be asked again at \
                2026-12-12T18:00:00.000Z, before the instant asked: it happens when its net next \
                chooses or is read";
    assert_eq!(
        h.refused_advance(46_800),
        json!({
            "code": "due_first",
            "message": format!("{rise}; also, {look}"),
            "data": {"also": [{"code": "due_first", "message": look}]},
        })
    );
    assert_eq!(
        h.refused_advance(3_601),
        json!({"code": "due_first", "message": rise}),
        "one thing alone has no data"
    );
}

// ----- nets inside -----------------------------------------------------------------

/// Five transitions due a second apart, in turn of the loaded net and of the
/// net of its subnet place `Bay`: `Bake`, `Ring`, `Cool`, `Chime`, `Sell`.
fn town(_: &Params) -> Result<Net, petritype_runner::LoadError> {
    fn timed(b: &mut NetBuilder, name: &str, after: u64) {
        let place = b.place::<u32>(format!("{name} in"));
        b.seed(place, [1]);
        b.transition(
            name,
            (TakeArc::new(place).named("in"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .timing(Timing::after(Duration::from_secs(after)));
    }
    let mut tower = NetBuilder::new();
    timed(&mut tower, "Ring", 2);
    timed(&mut tower, "Chime", 4);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(std::time::SystemTime::UNIX_EPOCH));
    b.subnet_place("Bay", tower.build()?);
    for (name, after) in [("Bake", 1), ("Cool", 3), ("Sell", 5)] {
        timed(&mut b, name, after);
    }
    Ok(b.build()?)
}

/// Each thing told names its own net as a request addresses it, in the
/// message and in `data.also`, which holds every other though the message
/// says the first three alone.
#[test]
fn each_thing_told_names_its_net_as_a_request_addresses_it() {
    let mut h = H::loaded(vec![NetEntry::new("town", town)], "town");
    let state = h.result("get_state", json!({}));
    let bay = state["marking"]["places"]["Bay"]["subnet"]["nested_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{state:#}"))
        .to_owned();
    let error = h.refused_advance(60);
    let own = |name: &str| format!("transition \"{name}\" of net \"town\"");
    let inside = |name: &str| {
        format!(
            "transition \"{name}\" in the net with nested_id {bay}, the subnet of place \"Bay\","
        )
    };
    let follows = |who: String, second: u64| {
        format!(
            "{who} is due to fire at 2026-12-12T06:00:0{second}.000Z, before the instant asked: \
             it happens when its net next chooses"
        )
    };
    let (ring, cool) = (follows(inside("Ring"), 2), follows(own("Cool"), 3));
    let others = [
        ring.clone(),
        cool.clone(),
        follows(inside("Chime"), 4),
        follows(own("Sell"), 5),
    ];
    assert_eq!(
        error["data"],
        json!({"also": others.map(|message| json!({"code": "due_first", "message": message}))})
    );
    assert_eq!(
        error["message"],
        format!(
            "the clock stands still, and {} is due to fire at 2026-12-12T06:00:01.000Z, before \
             the instant asked: advance to that first, and it happens when its net next chooses; \
             also, {ring}; also, {cool}, and 2 more",
            own("Bake")
        )
    );
}
