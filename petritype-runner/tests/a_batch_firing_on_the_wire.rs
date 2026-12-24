//! A batch firing as the wire tells it (PROTOCOL.md §5.1, §5.2, §7, §8): a
//! transition that fires in batches carries `batch_at_least`, a number, and
//! `batch_at_most`, a number or `"any"`, in the topology, and any other
//! transition neither; a batch firing carries `times` at its first moment,
//! its `reserved` or else its `launched`, in its transition's state while
//! it is reserved, in flight or between tries, and in its log entry, and
//! not in its `landed`; any other firing carries none. A reader reads
//! `times` wherever it is told.
//!
//! Row 22 of the batch firing rules; rows 1 to 20 are in the core's
//! `a_batch_firing_does_its_transition_several_times`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::{Clock, Lent, Net, NetBuilder, PassOn, ReadArc, TakeArc};
use petritype_runner::protocol::{InFlightFiring, LogEntry, Notification, Request, ReservedFiring};
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

/// `Throw` takes two lumps a time from `Clay`, which holds seven, reads the
/// wheel, and puts a pot a time into `Greenware`, which holds six: it fires
/// in batches of 2 to 3, waits for its launch, and its transition function
/// waits at `gate`. `Roll` takes a ball of dough a time from `Dough`, which
/// holds two, in batches of any number, inline. `Pass` moves a pot from
/// `Shelf`, one a firing, inline.
fn pottery(_: &Params, gate: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let clay = b.place::<u32>("Clay");
    let wheel = b.place::<String>("Wheel");
    let greenware = b.place::<u32>("Greenware");
    let dough = b.place::<u32>("Dough");
    let balls = b.place::<u32>("Balls");
    let shelf = b.place::<u32>("Shelf");
    let sold = b.place::<u32>("Sold");
    for place in [clay, greenware, dough, balls, shelf, sold] {
        b.serializable(place);
    }
    b.serializable(wheel);
    b.capacity(greenware, 6);
    b.seed(clay, 1..=7);
    b.seed(wheel, ["wheel".to_owned()]);
    b.seed(dough, [1, 2]);
    b.seed(shelf, [9]);
    let held = gate.clone();
    b.transition(
        "Throw",
        (
            TakeArc::new(clay).list_of(2).named("lumps"),
            ReadArc::new(wheel).named("wheel"),
        ),
        (greenware.named("thrown"),),
        move |lumps: Vec<Lent<u32>>, _: &String| {
            held.pass();
            (lumps.chunks(2).map(|time| *time[0]).collect::<Vec<u32>>(),)
        },
    )
    .batch_at_least(2)
    .batch_at_most(3)
    .waits_for_launch();
    b.transition(
        "Roll",
        (TakeArc::new(dough).list_of(1).named("dough"),),
        (balls.named("ball").passing_on("dough"),),
        |dough: Vec<Lent<u32>>| (dough.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    )
    .batch()
    .inline();
    b.transition(
        "Pass",
        (TakeArc::new(shelf).named("pot"),),
        (sold.named("sold").passing_on("pot"),),
        |pot: Lent<u32>| (pot.pass_on(),),
    )
    .inline();
    Ok(b.build()?)
}

/// The instant the clock of `bakery` stands at.
const NINE: &str = "2026-12-14T09:00:00.000Z";

/// What a function of `bakery` gives: every token it was handed passed
/// on, or a failure.
type PassedOn<T> = Result<(Vec<PassOn<T>>,), std::fmt::Error>;

/// A function whose first call fails and whose later calls pass every
/// token on.
fn fails_once<T>() -> impl Fn(Vec<Lent<T>>) -> PassedOn<T> {
    let tried = AtomicBool::new(false);
    move |tokens: Vec<Lent<T>>| {
        if !tried.swap(true, Ordering::SeqCst) {
            return Err(std::fmt::Error);
        }
        Ok((tokens.into_iter().map(Lent::pass_on).collect(),))
    }
}

/// `Bake` takes a pot a time from `Raw`, which holds two, and passes them
/// on to `Fired`, in batches of any number; `Sweep` passes on the one dust
/// of `Dust` to `Bin`, one a firing. Each is inline, of 2 tries, and its
/// first try fails, on a clock that stands still at [`NINE`], so that its
/// firing waits between tries.
fn bakery(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_238_800);
    b.clock(Clock::simulated(nine));
    let raw = b.place::<u32>("Raw");
    let fired = b.place::<u32>("Fired");
    let dust = b.place::<u32>("Dust");
    let bin = b.place::<u32>("Bin");
    for place in [raw, fired, dust, bin] {
        b.serializable(place);
    }
    b.seed(raw, [1, 2]);
    b.seed(dust, [9]);
    b.transition(
        "Bake",
        (TakeArc::new(raw).list_of(1).named("pots"),),
        (fired.named("fired").passing_on("pots"),),
        fails_once::<u32>(),
    )
    .batch()
    .tries(2)
    .inline();
    let sweep = fails_once::<u32>();
    b.transition(
        "Sweep",
        (TakeArc::new(dust).list_of(1).named("dust"),),
        (bin.named("bin").passing_on("dust"),),
        sweep,
    )
    .tries(2)
    .inline();
    Ok(b.build()?)
}

/// An owner over `pottery`, `Throw`'s transition function held at `gate`
/// until the test lets it go, and `bakery`.
struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    next: u64,
}

impl H {
    fn loaded() -> H {
        H::loading(json!({"net": "pottery", "threads": 4}))
    }

    /// An owner that has loaded the net `load` names, with what else it
    /// says.
    fn loading(load: Value) -> H {
        let gate = Gate::new();
        let held = gate.clone();
        let nets = vec![
            NetEntry::new("pottery", move |params: &Params| pottery(params, &held)),
            NetEntry::new("bakery", bakery),
        ];
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            next: 0,
        };
        let lines = h.send("load", load);
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
        h
    }

    fn feed(&mut self, input: Input) -> Vec<Value> {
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
        self.feed(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn state(&mut self) -> Value {
        let lines = self.send("get_state", json!({}));
        lines.last().unwrap()["result"].clone()
    }

    /// Lets the transition function held at the gate go, waits for its
    /// return, and feeds it: the lines of its landing.
    fn let_go(&mut self) -> Vec<Value> {
        self.wakes.all_taken();
        self.gate.open();
        self.wakes.take(1);
        self.feed(Input::Returned)
    }
}

/// The notifications among `lines` of `method`, their params.
fn told(lines: &[Value], method: &str) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| line["method"] == method)
        .map(|line| line["params"].clone())
        .collect()
}

/// Row 22. The topology tells `Throw`'s bounds, 2 and 3, and `Roll`'s, 1
/// and `"any"`, and `Pass`'s none. `Throw`'s firing tells `"times": 3` in
/// its `reserved`, in its transition's state while reserved and while in
/// flight, and in its log entry, and its `launched` and `landed` tell
/// none, its `reserved` having told it; `Roll`'s tells `"times": 2` in its
/// `launched`, its first moment; `Pass`'s tells none anywhere.
#[test]
fn the_wire_tells_a_batch_and_its_times() {
    let mut h = H::loaded();
    let state = h.state();
    let bounds: Vec<Value> = state["topology"]["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| json!([t["name"], t.get("batch_at_least"), t.get("batch_at_most")]))
        .collect();
    assert_eq!(
        bounds,
        [
            json!(["Throw", 2, 3]),
            json!(["Roll", 1, "any"]),
            json!(["Pass", null, null]),
        ]
    );

    // Reserved: 7 lumps fit 3 times, its most.
    let lines = h.send("fire", json!({"transition": "Throw"}));
    let reserved = told(&lines, "reserved");
    assert_eq!(reserved[0]["times"], 3);
    assert_eq!(
        reserved[0]["tokens"].as_array().unwrap().len(),
        7,
        "6 lumps and the wheel"
    );
    let state = h.state();
    assert_eq!(state["transitions"]["Throw"]["reserved"][0]["times"], 3);

    // In flight: launched, its times told at its reservation.
    let lines = h.send("launch", json!({"transition": "Throw"}));
    let launched = told(&lines, "launched");
    assert!(launched[0].get("times").is_none(), "{}", launched[0]);
    let state = h.state();
    assert_eq!(state["transitions"]["Throw"]["in_flight"][0]["times"], 3);
    let lines = h.let_go();
    let landed = told(&lines, "landed");
    assert_eq!(landed.len(), 1);
    assert!(
        landed[0].get("times").is_none(),
        "told at its first moment alone: {}",
        landed[0]
    );

    // Launched at its first moment: 2 balls of dough, 2 times.
    let lines = h.send("fire", json!({"transition": "Roll"}));
    assert_eq!(told(&lines, "launched")[0]["times"], 2);
    // A firing of a transition that does not fire in batches: no times.
    let lines = h.send("fire", json!({"transition": "Pass"}));
    assert!(told(&lines, "launched")[0].get("times").is_none());

    let lines = h.send("get_log", json!({}));
    let entries = lines.last().unwrap()["result"]["entries"].clone();
    let times: Vec<Value> = entries
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| json!([entry["transition"], entry.get("times")]))
        .collect();
    assert_eq!(
        times,
        [
            json!(["Throw", 3]),
            json!(["Roll", 2]),
            json!(["Pass", null]),
        ]
    );
}

/// A batch firing between tries keeps its `times` in its entry under
/// `between_tries`, beside the number of its try; a firing of a transition
/// that does not fire in batches, between tries beside it, carries none.
#[test]
fn a_batch_firing_between_tries_keeps_its_times_in_its_entry() {
    let mut h = H::loading(json!({"net": "bakery", "threads": 4,
                                  "clock": {"kind": "simulated", "start": NINE}}));
    let lines = h.send("fire", json!({"transition": "Bake", "wait": true}));
    assert_eq!(told(&lines, "launched")[0]["times"], 2);
    assert_eq!(told(&lines, "try_failed").len(), 1);
    let lines = h.send("fire", json!({"transition": "Sweep", "wait": true}));
    assert!(told(&lines, "launched")[0].get("times").is_none());
    assert_eq!(told(&lines, "try_failed").len(), 1);
    let state = h.state();
    let bake = &state["transitions"]["Bake"]["between_tries"];
    assert_eq!(bake.as_array().unwrap().len(), 1, "{state}");
    assert_eq!(
        (&bake[0]["times"], &bake[0]["try_number"]),
        (&json!(2), &json!(1))
    );
    let sweep = &state["transitions"]["Sweep"]["between_tries"];
    assert_eq!(sweep.as_array().unwrap().len(), 1, "{state}");
    assert!(sweep[0].get("times").is_none(), "{}", sweep[0]);
}

/// A reader reads `times` in a `reserved` and a `launched`, in an entry
/// under `reserved`, `in_flight` and `between_tries`, and in a log entry,
/// and writes the log entry back as it came; a topology's batch bounds are
/// read in `topology`'s own tests.
#[test]
fn a_reader_reads_times_in_a_first_moment_a_state_entry_and_a_log_entry() {
    let stamp = json!({"marking_stamp": 3, "running": false, "running_stamp": 0});
    let with_stamp = |params: Value| {
        let mut params = params;
        for (field, value) in stamp.as_object().unwrap() {
            params[field] = value.clone();
        }
        params
    };
    let reserved = json!({"method": "reserved", "params": with_stamp(json!({
        "firing": 1, "transition": "Glaze", "reserved_at": NINE, "times": 2, "tokens": []}))});
    let launched = json!({"method": "launched", "params": with_stamp(json!({
        "firing": 1, "transition": "Throw", "launched_at": NINE, "times": 3, "tokens": []}))});
    match serde_json::from_value::<Notification>(reserved).unwrap() {
        Notification::Reserved { times, .. } => assert_eq!(times, Some(2)),
        other => panic!("a reserved, not {other:?}"),
    }
    match serde_json::from_value::<Notification>(launched).unwrap() {
        Notification::Launched { times, .. } => assert_eq!(times, Some(3)),
        other => panic!("a launched, not {other:?}"),
    }
    let entry: ReservedFiring =
        serde_json::from_value(json!({"firing": 1, "reserved_at": NINE, "times": 2, "tokens": []}))
            .unwrap();
    assert_eq!(entry.times, Some(2));
    let flying = json!({"firing": 1, "launched_at": NINE, "times": 3, "tokens": []});
    let entry: InFlightFiring = serde_json::from_value(flying.clone()).unwrap();
    assert_eq!(entry.times, Some(3));
    let mut between = flying;
    between["try_number"] = json!(1);
    between["next_try_at"] = json!(NINE);
    let entry: InFlightFiring = serde_json::from_value(between).unwrap();
    assert_eq!((entry.times, entry.try_number), (Some(3), Some(1)));
    let log = json!({"seq": 1, "firing": 1, "transition": "Throw", "started_at": NINE,
                     "times": 3, "duration_ms": 1.0, "outcome": "landed", "consumed": [],
                     "produced": []});
    let entry: LogEntry = serde_json::from_value(log.clone()).unwrap();
    assert_eq!(entry.times, Some(3));
    assert_eq!(serde_json::to_value(&entry).unwrap(), log);
}
