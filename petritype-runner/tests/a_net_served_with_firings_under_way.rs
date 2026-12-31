//! A net that is served, or loaded, while firings of it are under way is told
//! from there on as one whose firings the runner saw begin (PROTOCOL.md §7.1,
//! §8, §12.3, §12.7): the runner takes what they hold from the net.
//!
//! The yard has a bus in `Buses`, one in the port `Bay` of its subnet `Garage`
//! and one in its subnet `Dock`, which is a bus itself, and a ferry on `Pier`.
//! One transition holds one of them, in the yard that is served, or one or two
//! levels down. Its function runs on a thread and waits at a gate. Real time is
//! moved by hand.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, UNIX_EPOCH};

use petritype::control::Value as ControlValue;
use petritype::{
    Clock, FiringId, Lent, ManualTime, Net, NetBuilder, NetError, PassOn, PlaceRef, Reach, ReadArc,
    TakeArc, Timing, TransitionBuilder,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Host, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Map, Value, json};

use crate::gate::{Gate, PATIENCE, Wakes};

const LIMIT: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);
/// What passes before the net is served, and before each step after.
const MOMENT: Duration = Duration::from_millis(50);

/// How the one transition holds a net, or, of the last, only a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    /// It reads the bus in `Buses`.
    Reads,
    /// It takes that bus, and passes it on to `Road`.
    Takes,
    /// The same of the bus in `Bay`, from around the garage: across a port. It
    /// passes the bus on to the port `Ramp`, where it keeps room.
    ReadsAcross,
    TakesAcross,
    /// It takes the bus in `Buses` and passes it on to `Ramp`, where it keeps room.
    TakesIntoThePort,
    /// The same as across the port, of a transition of the garage.
    ReadsInside,
    TakesInside,
    /// It takes the bus and the ferry, and keeps room on the ferry's `Deck`.
    Boards,
    /// It reads the whole subnet `Dock`.
    ReadsWhole,
    TakesANumber,
}

const HOLDS: [Holds; 10] = [
    Holds::Reads,
    Holds::Takes,
    Holds::ReadsAcross,
    Holds::TakesAcross,
    Holds::TakesIntoThePort,
    Holds::ReadsInside,
    Holds::TakesInside,
    Holds::Boards,
    Holds::ReadsWhole,
    Holds::TakesANumber,
];

/// How far its firing has come as the net is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Reserved,
    /// Launched after it was reserved, and after another was, where one can be.
    Launched,
    InFlight,
    /// Its first try failed, that try's function returned.
    BetweenTries,
    SecondTry,
    /// Its first try ran out of its real-time limit, and its function goes on.
    BetweenTriesAbandoned,
    /// The same, of its only try.
    Ended,
}

const STAGES: [Stage; 7] = [
    Stage::Reserved,
    Stage::Launched,
    Stage::InFlight,
    Stage::BetweenTries,
    Stage::SecondTry,
    Stage::BetweenTriesAbandoned,
    Stage::Ended,
];

/// What the program does once the net is served, each in a change of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Another firing of the transition, where one can begin.
    Another,
    Launch,
    Cancel,
    /// Lets one function through the gate, which returns.
    Return,
    /// Has a minute pass, so that the next try is launched.
    Minute,
}

/// Every end that the firing can come to from `stage`.
fn stories(stage: Stage) -> Vec<Vec<Step>> {
    use Step::{Another, Cancel, Launch, Minute, Return};
    match stage {
        Stage::Reserved => vec![vec![Another, Launch, Return], vec![Another, Cancel]],
        Stage::Launched => vec![vec![Launch], vec![Return], vec![Cancel, Return]],
        Stage::InFlight => vec![vec![Return], vec![Cancel, Return]],
        Stage::BetweenTries => vec![vec![Minute, Return], vec![Cancel]],
        Stage::SecondTry => vec![vec![Return], vec![Cancel, Return]],
        Stage::BetweenTriesAbandoned => {
            vec![vec![Return, Minute, Return], vec![Cancel, Return]]
        }
        Stage::Ended => vec![vec![Return]],
    }
}

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

fn bus() -> Net {
    let mut b = exposed();
    b.place::<u32>("Seats");
    b.build().expect("a bus")
}

/// What the function of the transition waits at, how often it was called, and
/// whether its first call fails.
#[derive(Clone)]
struct Runs {
    gate: Gate,
    calls: Arc<AtomicUsize>,
    first_fails: bool,
}

impl Runs {
    fn run(&self) {
        let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
        self.gate.pass();
        assert!(!(first && self.first_fails), "a flat tyre");
    }
}

fn declared(mut transition: TransitionBuilder<'_>, stage: Stage) {
    transition.real_time_limit(LIMIT).auto_concurrency(2);
    if matches!(stage, Stage::Reserved | Stage::Launched) {
        transition.waits_for_launch();
    }
    if stage != Stage::Ended {
        transition
            .tries(2)
            .wait_between_tries(Timing::after(MINUTE));
    }
}

/// Gives `b` the transition `Hold`, which reads or takes the bus in `from`.
fn holds_a_bus(
    b: &mut NetBuilder,
    (from, to): (PlaceRef<Net>, PlaceRef<Net>),
    takes: bool,
    stage: Stage,
    runs: &Runs,
) {
    let runs = runs.clone();
    if takes {
        let hold = move |bus: Lent<Net>| {
            runs.run();
            (bus.pass_on(),)
        };
        let arcs = (TakeArc::new(from).named("bus"),);
        let puts = (to.named("bus").passing_on("bus"),);
        declared(b.transition("Hold", arcs, puts, hold), stage);
    } else {
        let arcs = (ReadArc::new(from).named("bus"),);
        declared(
            b.transition("Hold", arcs, (), move |_: &Net| runs.run()),
            stage,
        );
    }
}

fn yard(holds: Holds, stage: Stage, runs: &Runs) -> Net {
    let mut inner = exposed();
    let [bay, ramp] = ["Bay", "Ramp"].map(|name| {
        let place = inner.place_nested::<Net>(name);
        inner.port(place);
        place
    });
    inner.capacity(ramp, 3);
    inner.seed(bay, [bus()]);
    if matches!(holds, Holds::ReadsInside | Holds::TakesInside) {
        let takes = holds == Holds::TakesInside;
        holds_a_bus(&mut inner, (bay, ramp), takes, stage, runs);
    }
    let mut ferry = exposed();
    let deck = ferry.place_nested::<Net>("Deck");
    ferry.port(deck);
    ferry.capacity(deck, 2);
    // Enabled once a bus has boarded.
    let bus_on_deck = (TakeArc::new(deck).named("bus"),);
    ferry
        .transition("Unload", bus_on_deck, (), |_: Lent<Net>| ())
        .inline();

    let mut b = exposed();
    let buses = b.place_nested::<Net>("Buses");
    b.port(buses);
    b.seed(buses, [bus()]);
    let road = b.place_nested::<Net>("Road");
    let garage = b.subnet_place("Garage", inner.build().expect("a garage"));
    let [bay, ramp] = ["Bay", "Ramp"].map(|name| b.port_of::<Net>(garage, name));
    let dock = b.subnet_place("Dock", bus());
    let pier = b.place_nested::<Net>("Pier");
    b.seed(pier, [ferry.build().expect("a ferry")]);
    let numbers = b.place::<u32>("Numbers");
    b.seed(numbers, [7, 8]);
    let runs = runs.clone();
    match holds {
        Holds::Reads => holds_a_bus(&mut b, (buses, road), false, stage, &runs),
        Holds::Takes => holds_a_bus(&mut b, (buses, road), true, stage, &runs),
        Holds::ReadsAcross => holds_a_bus(&mut b, (bay, ramp), false, stage, &runs),
        Holds::TakesAcross => holds_a_bus(&mut b, (bay, ramp), true, stage, &runs),
        Holds::TakesIntoThePort => holds_a_bus(&mut b, (buses, ramp), true, stage, &runs),
        Holds::ReadsInside | Holds::TakesInside => {}
        Holds::Boards => {
            let hold =
                move |bus: Lent<Net>, ferry: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                    let deck = ferry.place_ref::<Net>("Deck").expect("a deck");
                    runs.run();
                    ferry.net().put_lent(deck, bus)?;
                    Ok((ferry.pass_on(),))
                };
            let ferries = TakeArc::new(pier)
                .reaching([Reach::new("Deck").passing_on("bus")])
                .named("ferry");
            let arcs = (TakeArc::new(buses).named("bus"), ferries);
            let puts = (pier.named("ferry").passing_on("ferry"),);
            declared(b.transition("Hold", arcs, puts, hold), stage);
        }
        Holds::ReadsWhole => {
            let arcs = (ReadArc::new(dock).named("dock"),);
            let hold = move |_: &Net| runs.run();
            declared(b.transition("Hold", arcs, (), hold), stage);
        }
        Holds::TakesANumber => {
            let arcs = (TakeArc::new(numbers).named("number"),);
            let hold = move |_: Lent<u32>| runs.run();
            declared(b.transition("Hold", arcs, (), hold), stage);
        }
    }
    b.build().expect("a yard")
}

/// A net that carries `net`, in `Inside`.
fn around(net: Net) -> Net {
    let mut b = exposed();
    let inside = b.place_nested::<Net>("Inside");
    b.seed(inside, [net]);
    b.build().expect("a net around")
}

/// One yard and the program that has it, served from before its firing began or
/// from after.
struct Program {
    host: Host,
    depth: usize,
    holds: Holds,
    gate: Gate,
    calls: Arc<AtomicUsize>,
    hand: ManualTime,
    returned: Receiver<()>,
    /// Each net inside by its nested id: the way to it at first, by which the
    /// same net of the other program is known, with its stamp as the firing
    /// had begun and the net was served, and the loaded net's, by the empty id.
    nets: BTreeMap<String, (String, u64)>,
}

/// Does `act` in the net that has `Hold`.
fn there<R>(net: &mut Net, depth: usize, holds: Holds, act: impl FnOnce(&mut Net) -> R) -> R {
    if depth > 0 {
        let inside = net.place_named("Inside").expect("a place");
        let (token, _) = net.tokens(inside).next().expect("a net inside");
        let done = net.nested_scope(inside, token, |nets| {
            there(nets[0].1, depth - 1, holds, act)
        });
        return done.expect("not held");
    }
    if matches!(holds, Holds::ReadsInside | Holds::TakesInside) {
        let garage = net.place_named("Garage").expect("a garage");
        return net.subnet_scope(garage, act).expect("not held");
    }
    act(net)
}

fn fires(net: &mut Net) -> Result<Option<FiringId>, NetError> {
    let hold = net.transition_named("Hold").expect("Hold");
    net.fire(hold).map(|fired| fired.map(|firing| firing.id()))
}

/// What a program does to a net in one change.
type Does<'a> = dyn FnMut(&mut Net) + 'a;

/// Has the firing begin and come to `stage`, `change` making each change of the
/// net, and a moment pass after.
fn begins(
    change: &mut dyn FnMut(&mut Does),
    (depth, holds, stage): (usize, Holds, Stage),
    (gate, hand, returned): (&Gate, &ManualTime, &Receiver<()>),
) {
    let lands = &mut |net: &mut Net| net.catch_up_deep().map(drop).expect("a landing");
    change(&mut |net| {
        there(net, depth, holds, |net| {
            let firing = fires(net).expect("it can begin").expect("a firing");
            if stage == Stage::Launched {
                hand.move_on(MOMENT);
                let _ = fires(net);
                hand.move_on(MOMENT);
                net.launch(firing, ControlValue::None).expect("reserved");
            }
        });
    });
    if stage != Stage::Reserved {
        gate.arrivals(1);
    }
    match stage {
        Stage::BetweenTries | Stage::SecondTry => {
            gate.let_one();
            returned.recv_timeout(PATIENCE).expect("its function");
            change(lands);
        }
        Stage::BetweenTriesAbandoned | Stage::Ended => {
            hand.move_on(LIMIT);
            change(lands);
        }
        _ => {}
    }
    if stage == Stage::SecondTry {
        hand.move_on(MINUTE);
        change(lands);
        gate.arrivals(2);
    }
    hand.move_on(MOMENT);
}

impl Program {
    /// With `seen`, the net is served before its firing begins.
    fn new(depth: usize, holds: Holds, stage: Stage, seen: bool) -> Program {
        let mut program = Program::unread(depth, holds, stage, seen);
        let stamps: Vec<(String, u64)> = program
            .states()
            .iter()
            .map(|(id, state)| {
                (
                    id.clone(),
                    state["marking_stamp"].as_u64().expect("a stamp"),
                )
            })
            .collect();
        for (id, stamp) in stamps {
            program.nets.get_mut(&id).expect("a net").1 = stamp;
        }
        program
    }

    /// The same, of which nobody has read a state.
    fn unread(depth: usize, holds: Holds, stage: Stage, seen: bool) -> Program {
        let (gate, hand) = (Gate::new(), ManualTime::new(UNIX_EPOCH));
        let runs = Runs {
            gate: gate.clone(),
            calls: Arc::default(),
            first_fails: matches!(stage, Stage::BetweenTries | Stage::SecondTry),
        };
        let mut net = (0..depth).fold(yard(holds, stage, &runs), |net, _| around(net));
        net.set_clock(Clock::real().source(hand.clone()))
            .expect("at rest");
        let (tell, returned) = channel();
        net.wake_on_return(move || {
            let _ = tell.send(());
        });
        let mut nets = BTreeMap::new();
        ways(&net, "", &mut nets);
        let story = (depth, holds, stage);
        let host = if seen {
            let mut host = Host::new("served", net);
            let mut change = |act: &mut Does| {
                host.change(act);
            };
            begins(&mut change, story, (&gate, &hand, &returned));
            host
        } else {
            let mut change = |act: &mut Does| act(&mut net);
            begins(&mut change, story, (&gate, &hand, &returned));
            Host::new("served", net)
        };
        Program {
            host,
            depth,
            holds,
            gate,
            calls: runs.calls,
            hand,
            returned,
            nets: nets.into_iter().map(|(id, way)| (id, (way, 0))).collect(),
        }
    }

    fn asks(&mut self, method: &str, params: Value) -> Value {
        let request = json!({"id": "1", "method": method, "params": params});
        let mut lines = self.host.request(&request.to_string());
        let answer: Value = serde_json::from_str(&lines.pop().expect("an answer")).expect("JSON");
        answer.get("result").cloned().unwrap_or(answer)
    }

    /// The state of each net that is there, by its nested id.
    fn states(&mut self) -> Vec<(String, Value)> {
        let ids: Vec<String> = self.nets.keys().cloned().collect();
        let states = ids.into_iter().map(|id| {
            let address = if id.is_empty() {
                json!({})
            } else {
                json!({ "nested_id": id })
            };
            let mut state = self.asks("get_state", address);
            state.as_object_mut().expect("a state").remove("topology");
            (id, state)
        });
        states.collect()
    }

    fn does(&mut self, step: Step) -> Vec<Value> {
        let (depth, holds) = (self.depth, self.holds);
        self.hand.move_on(MOMENT);
        if step == Step::Return {
            self.gate.arrivals(self.calls.load(Ordering::SeqCst).max(1));
            self.gate.let_one();
            self.returned.recv_timeout(PATIENCE).expect("a return");
        }
        if step == Step::Minute {
            self.hand.move_on(MINUTE);
        }
        let ((), lines) = self.host.change(|net| match step {
            Step::Another => {
                let _ = there(net, depth, holds, fires);
            }
            Step::Launch | Step::Cancel => there(net, depth, holds, |net| {
                let reserved = net.firings_reserved().into_iter().map(|each| each.firing);
                let between = net.firings_between_tries();
                let between = between.into_iter().map(|each| each.firing);
                match (reserved.chain(between).next(), step) {
                    (Some(firing), Step::Launch) => {
                        net.launch(firing, ControlValue::None).expect("reserved");
                    }
                    (None, Step::Launch) => {}
                    (Some(firing), _) => {
                        net.cancel(firing).expect("under way");
                    }
                    (None, _) => {
                        assert_eq!(net.cancel_in_flight().len(), 1);
                    }
                }
            }),
            Step::Return | Step::Minute => net.catch_up_deep().map(drop).expect("a landing"),
        });
        let lines = lines.iter();
        lines
            .map(|line| serde_json::from_str(line).expect("JSON"))
            .collect()
    }

    /// `said`, a line, a state or a log entry, in words that both programs share:
    /// each net by the way to it at first, and each stamp as how far it has risen
    /// since the net was served. `of` is the net that the stamps are of.
    fn shared(&self, said: &Value, of: &str) -> Value {
        let (way, since) = &self.nets[of];
        let base = |way: &str| {
            let mut nets = self.nets.values();
            nets.find(|(each, _)| each == way).expect("a net").1
        };
        let rise = |stamp: &Value, base: u64| {
            json!(stamp.as_i64().expect("a stamp") - i64::try_from(base).expect("a stamp"))
        };
        match said {
            Value::Object(fields) => {
                let inner = fields.get("nested_id").and_then(Value::as_str);
                // A `nested` line has the stamp of the loaded net, and what else
                // names a net has that net's.
                let (inner, since) = match inner.and_then(|id| self.nets.get(id)) {
                    Some((_, own)) if !fields.contains_key("event") => (None, own),
                    _ => (inner, since),
                };
                let shared = fields.iter().map(|(key, value)| {
                    let value = match key.as_str() {
                        "marking_stamp" => rise(value, *since),
                        "outer_marking_stamp" => {
                            let (around, _) = way.rsplit_once('/').unwrap_or_default();
                            rise(value, base(around))
                        }
                        "subnet_marking_stamps" => {
                            let stamps = value.as_object().expect("stamps").iter();
                            let stamps = stamps.map(|(place, stamp)| {
                                (place.clone(), rise(stamp, base(&format!("{way}/{place}"))))
                            });
                            Value::Object(stamps.collect())
                        }
                        "nested_id" => {
                            let id = value.as_str().expect("an id");
                            let known = self.nets.get(id).map(|(way, _)| way.clone());
                            json!(known.unwrap_or_else(|| format!("unknown {id}")))
                        }
                        "event" => self.shared(value, inner.unwrap_or(of)),

                        // A line of the log by its place there.
                        "seq" => json!("some"),
                        // The text of a net quotes the ids of its process.
                        "label" if value.as_str().is_some_and(|text| text.starts_with("Net ")) => {
                            json!("a net")
                        }
                        _ => self.shared(value, of),
                    };
                    (key.clone(), value)
                });
                Value::Object(shared.collect::<Map<_, _>>())
            }
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| self.shared(item, of)).collect())
            }
            Value::String(text) => {
                // The words of a refusal name a net by its nested id.
                let mut words = text.split("nested_id ");
                let mut told = words.next().unwrap_or_default().to_owned();
                for after in words {
                    let end = after.find(|each: char| !each.is_ascii_digit());
                    let (id, rest) = after.split_at(end.unwrap_or(after.len()));
                    let way = self.nets.get(id).map_or(id, |(way, _)| way);
                    told = format!("{told}the net at {way}{rest}");
                }
                json!(told)
            }
            other => other.clone(),
        }
    }

    fn states_shared(&mut self) -> BTreeMap<String, Value> {
        let states = self.states();
        let shared = states.iter().map(|(id, state)| {
            let state = self.shared(state, id);
            (self.nets[id].0.clone(), state)
        });
        shared.collect()
    }

    fn log(&mut self) -> Vec<Value> {
        let log = self.asks("get_log", json!({}))["entries"].take();
        let entries = log.as_array().expect("entries").iter();
        entries.map(|entry| self.shared(entry, "")).collect()
    }
}

/// Each net of `net` by its id, with the way to it, a token by its place alone.
fn ways(net: &Net, way: &str, nets: &mut BTreeMap<String, String>) {
    let id = if way.is_empty() {
        String::new()
    } else {
        net.id().to_string()
    };
    nets.insert(id, way.to_owned());
    for (place, info) in net.places().filter(|(_, info)| info.port_of.is_none()) {
        let down = format!("{way}/{}", info.name);
        if let Some(subnet) = net.subnet(place) {
            ways(subnet, &down, nets);
        }
        for (token, _) in net.tokens(place) {
            for (_, inner) in net.nested(place, token).into_iter().flatten() {
                ways(inner, &down, nets);
            }
        }
    }
}

/// Where `one` and `other` differ, each by the way to it and both values there.
fn differences(at: &str, one: &Value, other: &Value) -> Vec<String> {
    match (one, other) {
        (Value::Object(one), Value::Object(other)) => {
            let mut keys: Vec<&String> = one.keys().chain(other.keys()).collect();
            keys.sort();
            keys.dedup();
            let each = keys.into_iter().flat_map(|key| {
                let of = |fields: &Map<String, Value>| fields.get(key).cloned().unwrap_or_default();
                differences(&format!("{at}/{key}"), &of(one), &of(other))
            });
            each.collect()
        }
        (Value::Array(one), Value::Array(other)) if one.len() == other.len() => {
            let each = one.iter().zip(other).enumerate();
            each.flat_map(|(index, (one, other))| differences(&format!("{at}/{index}"), one, other))
                .collect()
        }
        _ if one == other => Vec::new(),
        _ => vec![format!("{at}: {one} against {other}")],
    }
}

/// The lines that tell a held net, the states of every net and the log are the
/// same whether the net was served before its firing began or after, for each
/// way of holding, each stage and each end; and where nobody listens the states
/// and the log are too.
#[test]
fn a_net_served_with_firings_under_way_is_told_as_one_whose_firings_it_saw_begin() {
    let mut wrong = Vec::new();
    let mut held = 0;
    for holds in HOLDS {
        for stage in STAGES {
            for (depth, heard) in [(0, true), (1, false), (2, true)] {
                for story in stories(stage) {
                    let case = format!("{holds:?}, {stage:?}, {depth} down, {story:?}");
                    let [mut before, mut after] = [true, false].map(|seen| {
                        let mut program = Program::new(depth, holds, stage, seen);
                        program.host.set_listening(heard);
                        program
                    });
                    let mut differs = |what: &str, one: &Value, other: &Value| {
                        for each in differences("", one, other) {
                            wrong.push(format!("{case}, heard: {heard}: {what}: {each}"));
                        }
                    };
                    let served = json!(before.states_shared());
                    differs(
                        "the states as served",
                        &served,
                        &json!(after.states_shared()),
                    );
                    for &step in &story {
                        let lines = [&mut before, &mut after].map(|program| {
                            let lines = program.does(step);
                            let lines = lines.iter().map(|line| program.shared(line, ""));
                            lines.collect::<Vec<Value>>()
                        });
                        held += lines[0]
                            .iter()
                            .filter(|line| line["params"]["event"]["method"] == "held")
                            .count();
                        let told = format!("the lines of {step:?}");
                        differs(&told, &json!(lines[0]), &json!(lines[1]));
                        let states = [&mut before, &mut after].map(Program::states_shared);
                        let told = format!("the states after {step:?}");
                        differs(&told, &json!(states[0]), &json!(states[1]));
                    }
                    let [mut entries, log] = [before.log(), after.log()];
                    // What ended before the net was served is in no log of it.
                    let ended = entries.len().saturating_sub(log.len());
                    differs("the log", &json!(entries.split_off(ended)), &json!(log));
                    before.gate.open();
                    after.gate.open();
                }
            }
        }
    }
    assert!(held > 100, "the stories tell of held nets");
    assert!(
        wrong.is_empty(),
        "{} differences, the net served before its firing began first:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A net that a firing had taken before the net around was served is known from
/// there on, whether or not a viewer has read its state: once a bus has boarded the
/// ferry, its `Unload` is told enabled.
#[test]
fn a_net_a_firing_took_before_is_told_what_is_enabled_as_it_is_let_go() {
    for seen in [true, false] {
        let mut program = Program::unread(1, Holds::Boards, Stage::InFlight, seen);
        let lines = program.does(Step::Return);
        let mut events = lines.iter().map(|line| &line["params"]["event"]);
        let told = events.find(|event| event["params"]["transitions"].get("Unload").is_some());
        let told = told.unwrap_or_else(|| panic!("seen: {seen}: {lines:?}"));
        assert_eq!(told["method"], "enabled");
    }
}

/// A net whose `Look` reads the bus in `Buses`, its function run out of its limit
/// and gone on, or, with `returned`, returned since: the net has not looked. With
/// `replaced`, another net has taken on that function, in which it has no
/// transition of that name.
fn abandoned(gate: &Gate, returned: bool, replaced: bool) -> Net {
    let hand = ManualTime::new(UNIX_EPOCH);
    let mut b = exposed();
    b.clock(Clock::real().source(hand.clone()));
    let buses = b.place_nested::<Net>("Buses");
    b.seed(buses, [bus()]);
    let held = gate.clone();
    let reads = (ReadArc::new(buses).named("bus"),);
    let look = b
        .transition("Look", reads, (), move |_: &Net| held.pass())
        .real_time_limit(LIMIT)
        .id();
    let mut net = b.build().expect("a net");
    let (tell, heard) = channel();
    net.wake_on_return(move || {
        let _ = tell.send(());
    });
    net.fire(look).expect("launched");
    gate.arrivals(1);
    hand.move_on(LIMIT);
    net.catch_up().expect("it runs out of time");
    assert_eq!(net.abandoned().len(), 1);
    if returned {
        gate.let_one();
        heard.recv_timeout(PATIENCE).expect("its function");
    }
    if !replaced {
        return net;
    }
    let mut b = exposed();
    b.clock(Clock::real().source(hand));
    let places = [b.place::<u32>("In"), b.place::<u32>("Out")];
    let takes = (TakeArc::new(places[0]).named("number"),);
    let puts = (places[1].named("number").passing_on("number"),);
    b.transition("Drive", takes, puts, |n: Lent<u32>| (n.pass_on(),))
        .inline();
    let mut other = b.build().expect("another net");
    other.continue_abandoned(&net);
    other
}

fn parsed(lines: Vec<Outgoing>) -> Vec<Value> {
    let lines = lines.into_iter().filter_map(|outgoing| match outgoing {
        Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("JSON")),
        Outgoing::Exit => None,
    });
    lines.collect()
}

/// A factory may hand over a net whose function was abandoned before. What the
/// function keeps is told as it returns, and the runner is woken for one that
/// had returned before the net was loaded.
#[test]
fn a_net_loaded_with_an_abandoned_function_is_told_what_the_function_let_go_of() {
    for returned in [false, true] {
        let gate = Gate::new();
        let held = gate.clone();
        let factory = move |_: &Params| Ok::<_, LoadError>(abandoned(&held, returned, false));
        let entry = NetEntry::new("net", factory);
        let mut owner = Owner::new(vec![entry], Default::default(), PATIENCE);
        let wakes = Wakes::of(&mut owner);
        let asks = |owner: &mut Owner, method: &str, params: Value| {
            let request = Request {
                id: "1".into(),
                method: method.into(),
                params,
            };
            parsed(owner.handle(Input::Request(request)))
        };
        asks(&mut owner, "load", json!({"net": "net"}));
        if !returned {
            let state = asks(&mut owner, "get_state", json!({}))[0]["result"].take();
            assert_eq!(state["abandoned"][0]["transition"], "Look", "{state}");
            let places = &state["marking"]["places"];
            let bus = &places["Buses"]["tokens"][0]["nets"][0]["nested_id"];
            let ask = json!({ "nested_id": bus });
            let held_by = asks(&mut owner, "get_state", ask)[0]["result"]["held_by"].take();
            assert_eq!(held_by, json!([{"firing": 1, "transition": "Look"}]));
            gate.let_one();
        }
        wakes.take(1);
        let lines = parsed(owner.handle(Input::Returned));
        let told: Vec<(&Value, &Value)> = lines
            .iter()
            .map(|line| (&line["method"], &line["params"]["event"]["method"]))
            .collect();
        assert_eq!(
            told[..2],
            [
                (&json!("function_returned"), &Value::Null),
                (&json!("nested"), &json!("held"))
            ],
            "returned: {returned}: {lines:?}"
        );
        assert_eq!(lines[0]["params"]["transition"], "Look");
        assert_eq!(lines[1]["params"]["path"][0]["place"], "Buses");
        assert_eq!(lines[1]["params"]["event"]["params"]["held_by"], json!([]));
    }
}

/// A program may put another net in the place of one, which takes on its
/// abandoned functions, and then serve it: a state and the return name the
/// transition as the net that is gone called it, in the net served and in one
/// inside it.
#[test]
fn a_function_taken_on_before_its_net_was_served_keeps_its_transition_s_name() {
    for inside in [false, true] {
        let gate = Gate::new();
        let net = abandoned(&gate, false, true);
        let id = net.id().to_string();
        let net = if inside { around(net) } else { net };
        let mut host = Host::new("net", net);
        let params = if inside {
            json!({ "nested_id": id })
        } else {
            json!({})
        };
        let ask = json!({"id": "1", "method": "get_state", "params": params});
        let answer: Value = serde_json::from_str(&host.request(&ask.to_string())[0]).expect("JSON");
        let listed = &answer["result"]["abandoned"];
        assert_eq!(
            listed[0]["transition"], "Look",
            "inside: {inside}: {answer}"
        );
        assert_eq!(listed[0].get("generation"), None, "no runner counted it");
        let (tell, heard) = channel();
        host.change(|net| {
            net.wake_on_return(move || {
                let _ = tell.send(());
            });
        });
        gate.let_one();
        heard.recv_timeout(PATIENCE).expect("its function");
        let (_, lines) = host.change(|net| net.catch_up_deep().map(drop));
        let line: Value = serde_json::from_str(&lines[0]).expect("JSON");
        let event = if inside {
            &line["params"]["event"]
        } else {
            &line
        };
        assert_eq!(event["method"], "function_returned", "{lines:?}");
        assert_eq!(event["params"]["transition"], "Look", "inside: {inside}");
        assert_eq!(event["params"].get("generation"), None);
    }
}

/// A net that a program puts into the net served may have a function abandoned
/// before, of which the runner heard nothing: it is told what the function let go
/// of, whether it returns in the change that puts the net in or in a later one.
#[test]
fn a_net_put_in_with_an_abandoned_function_is_told_what_the_function_let_go_of() {
    for at_once in [false, true] {
        let gate = Gate::new();
        let net = abandoned(&gate, at_once, false);
        let mut b = exposed();
        b.clock(Clock::real().source(ManualTime::new(UNIX_EPOCH)));
        let inside = b.place_nested::<Net>("Inside");
        let mut host = Host::new("net", b.build().expect("a net"));
        let (tell, heard) = channel();
        let (_, mut lines) = host.change(|around| {
            around.wake_on_return(move || {
                let _ = tell.send(());
            });
            around.put(inside, net);
            if at_once {
                around.catch_up_deep().expect("a landing");
            }
        });
        if !at_once {
            let held = lines.iter().any(|line| line.contains(r#""method":"held""#));
            assert!(!held, "{lines:?}");
            gate.let_one();
            heard.recv_timeout(PATIENCE).expect("its function");
            (_, lines) = host.change(|net| net.catch_up_deep().map(drop).expect("a landing"));
        }
        let told = lines.iter().map(|line| {
            let line: Value = serde_json::from_str(line).expect("JSON");
            line["params"]["event"].clone()
        });
        let told: Vec<Value> = told
            .skip_while(|event| event["method"] != "function_returned")
            .collect();
        assert_eq!(told[0]["params"]["transition"], "Look", "{lines:?}");
        assert_eq!(told[1]["method"], "held", "at once: {at_once}: {lines:?}");
        assert_eq!(told[1]["params"]["held_by"], json!([]));
    }
}
