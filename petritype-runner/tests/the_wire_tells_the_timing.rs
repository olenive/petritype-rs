//! What the engine knows about time, told over the wire: a transition's
//! timing and net-time deadline in the topology; since when a timed
//! transition has been enabled, when it is due and whether its timing
//! failed in its state and its `enabled`; what is next due with the clock;
//! a firing's `due_at` and `deadline_at`, and its failure past its
//! deadline; the refusal `not_due`; and a run that goes `until` an
//! instant, stops for the clock, or wakes at the next due instant. No test
//! sleeps: clocks stand still, or follow a `ManualTime` the test moves by
//! hand, and gates hold functions open.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::control::Control;
use petritype::{Clock, Lent, ManualTime, Net, NetBuilder, Parameter, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{
    Hosting, Input, LoadError, NetEntry, Outgoing, Owner, ParamSpec, Params, StatusCell,
};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

/// The start of every simulated clock here.
const START: &str = "2030-01-01T00:00:00.000Z";

fn start() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_893_456_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The instant `seconds` after the start, as the wire writes it.
fn at(seconds: u64) -> String {
    format!(
        "2030-01-01T{:02}:{:02}:{:02}.000Z",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// A clock that stands still at the start.
fn still() -> Value {
    json!({"kind": "simulated", "start": START})
}

/// The load parameter an oven's factory reads.
fn proof() -> ParamSpec {
    ParamSpec::new("proof", "Duration")
}

/// `Dough [1] -Bake-> Bread`, `Bake` inline and timed `after <proof>`, the
/// parameter `proof` a length that may cross the wire, 300 seconds unless
/// `load` gives one; `Bake` has the fire control `bake`. On `source`, when
/// given, as the clock's source of real time.
fn oven(params: &Params, source: Option<&ManualTime>) -> Result<Net, LoadError> {
    #[derive(serde::Deserialize)]
    struct Given {
        #[serde(default = "five_minutes", with = "petritype_runner::protocol::seconds")]
        proof: Duration,
    }
    fn five_minutes() -> Duration {
        secs(300)
    }
    let given: Given = serde_json::from_value(Value::Object(params.clone()))
        .map_err(|error| LoadError::InvalidParams(error.to_string()))?;
    let mut b = NetBuilder::new();
    if let Some(source) = source {
        b.clock(Clock::real().source(source.clone()));
    }
    b.exposed();
    b.serializable_param("proof", given.proof);
    let dough = b.place::<u32>("Dough");
    let bread = b.place::<u32>("Bread");
    b.seed(dough, [1]);
    let bake = b
        .transition(
            "Bake",
            (TakeArc::new(dough).named("dough"),),
            (bread.named("bread").passing_on("dough"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .timing(Timing::after(Parameter::named("proof")))
        .id();
    b.control(Control::fire("bake", "Bake", bake));
    Ok(b.build()?)
}

/// `Tray [1] -Glaze-> Tray`: `Glaze`'s transition function waits at `gate`
/// on a thread of its own, and each of its firings must land within ten
/// seconds of its launch on the net's clock. On `source`, when given.
fn glazier(gate: &Gate, source: Option<&ManualTime>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    if let Some(source) = source {
        b.clock(Clock::real().source(source.clone()));
    }
    let tray = b.place::<u32>("Tray");
    b.seed(tray, [1]);
    let gate = gate.clone();
    b.transition(
        "Glaze",
        (TakeArc::new(tray).named("tray"),),
        (tray.named("tray").passing_on("tray"),),
        move |n: Lent<u32>| {
            gate.pass();
            (n.pass_on(),)
        },
    )
    .real_time_limit(secs(3_600))
    .net_time_deadline(Timing::after(secs(10)));
    Ok(b.build()?)
}

/// `Bell [1] -Ring-> Bell`, `Ring` inline and timed every ten seconds.
fn ticker(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let bell = b.place::<u32>("Bell");
    b.seed(bell, [1]);
    b.transition(
        "Ring",
        (TakeArc::new(bell).named("bell"),),
        (bell.named("bell").passing_on("bell"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .inline()
    .timing(Timing::every(secs(10)));
    Ok(b.build()?)
}

/// `In [1] -Work-> Out`: `Work`'s net-time deadline is its launch, and it
/// waits for its launch where `waits`.
fn at_the_launch(waits: bool) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let mut work = b.transition(
        "Work",
        (TakeArc::new(inbox).named("x"),),
        (out.named("y").passing_on("x"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    work.net_time_deadline(Timing::after(Duration::ZERO));
    if waits {
        work.waits_for_launch();
    }
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
    /// Whether the owner's wakes are followed, a transition function's
    /// return awaited and a limit's tick fed; off where a clock follows a
    /// `ManualTime`, whose wakes are the test's to bring.
    follow: bool,
}

impl H {
    fn over(nets: Vec<NetEntry>) -> H {
        let mut owner = Owner::new(nets, StatusCell::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        H {
            owner,
            wakes,
            next: 0,
            follow: false,
        }
    }

    fn bakery() -> H {
        H::over(vec![
            NetEntry::new("oven", |params: &Params| oven(params, None)).param(proof()),
            NetEntry::new("oven-24/7", |params: &Params| oven(params, None))
                .param(proof())
                .hosting(Hosting::Continuous),
            NetEntry::new("ticker", ticker),
        ])
    }

    fn raw(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, self.follow)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.raw(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().unwrap();
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }

    fn error(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let error = lines.last().unwrap()["error"].clone();
        assert!(error.is_object(), "{method}: an error, not {lines:#?}");
        error
    }

    fn load(&mut self, net: &str, clock: Value) {
        self.result("load", json!({"net": net, "threads": 2, "clock": clock}));
    }

    fn state(&mut self) -> Value {
        self.result("get_state", json!({}))
    }
}

/// The methods of `lines`, the answer as `answer`.
fn methods(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            line["method"]
                .as_str()
                .map_or_else(|| "answer".to_owned(), str::to_owned)
        })
        .collect()
}

/// The params of the first line of `method` among `lines`.
fn first<'a>(lines: &'a [Value], method: &str) -> &'a Value {
    &lines
        .iter()
        .find(|line| line["method"] == method)
        .unwrap_or_else(|| panic!("a {method}: {lines:#?}"))["params"]
}

// ----- A: the topology tells what is declared ------------------------------------

/// Each timed transition's entry carries its `timing` in a filter's shape,
/// a length in seconds and an anchor as an instant is written, a time and
/// an offset as declared, a designer's function by its name alone, and an
/// argument that is a net parameter as `{"parameter"}`; a transition with
/// a net-time deadline carries it in the same shape. Neither is there
/// where nothing is declared.
#[test]
fn the_topology_tells_each_timing_and_deadline_as_declared() {
    let entry = NetEntry::new("bakehouse", |_: &Params| {
        let mut b = NetBuilder::new();
        b.param("proof", secs(300));
        let place = |b: &mut NetBuilder, name: &str| {
            let place = b.place::<u32>(name);
            b.seed(place, [1]);
            place
        };
        let names = [
            "Bake", "Restock", "Open", "Light", "Sweep", "Glaze", "Count",
        ];
        let places: Vec<_> = names.iter().map(|name| place(&mut b, name)).collect();
        let function = |_: Lent<u32>| {};
        let arc = |at: usize| (TakeArc::new(places[at]).named("in"),);
        b.transition("Bake", arc(0), (), function)
            .timing(Timing::after(Parameter::named("proof")));
        b.transition("Restock", arc(1), (), function)
            .timing(Timing::every(secs(60)).anchor(start() + secs(7)));
        b.transition("Open", arc(2), (), function)
            .timing(Timing::daily_at("08:00", "+01:00"));
        b.transition("Light", arc(3), (), function)
            .timing(Timing::function("first_light", (), |at: SystemTime| {
                at.checked_add(secs(5))
            }));
        b.transition("Sweep", arc(4), (), function)
            .timing(Timing::every(secs(1_800)))
            .net_time_deadline(Timing::daily_at("18:00:30", "-05:30"));
        b.transition("Glaze", arc(5), (), function)
            .net_time_deadline(Timing::after(Duration::from_millis(1_500)));
        b.transition("Count", arc(6), (), function);
        Ok(b.build()?)
    });
    let mut h = H::over(vec![entry]);
    h.load("bakehouse", still());
    let state = h.state();
    let entry = |name: &str| -> Value {
        state["topology"]["transitions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|transition| transition["name"] == name)
            .cloned()
            .unwrap()
    };
    let timing = |name: &str| entry(name)["timing"].clone();
    let deadline = |name: &str| entry(name)["net_time_deadline"].clone();
    assert_eq!(
        timing("Bake"),
        json!({"function": "after", "length": {"parameter": "proof"}})
    );
    assert_eq!(
        timing("Restock"),
        json!({"function": "every", "length": 60.0, "anchor": "2030-01-01T00:00:07.000Z"})
    );
    assert_eq!(
        timing("Open"),
        json!({"function": "daily_at", "time": "08:00", "utc_offset": "+01:00"})
    );
    assert_eq!(timing("Light"), json!({"function": "first_light"}));
    assert_eq!(
        (timing("Sweep"), deadline("Sweep")),
        (
            json!({"function": "every", "length": 1800.0}),
            json!({"function": "daily_at", "time": "18:00:30", "utc_offset": "-05:30"})
        ),
        "no anchor where none was given"
    );
    assert_eq!(
        deadline("Glaze"),
        json!({"function": "after", "length": 1.5})
    );
    for name in ["Bake", "Restock", "Open", "Light"] {
        assert!(entry(name).get("net_time_deadline").is_none(), "{name}");
    }
    for name in ["Glaze", "Count"] {
        assert!(entry(name).get("timing").is_none(), "{name}");
    }
    assert!(entry("Count").get("net_time_deadline").is_none());
    // A topology read back is the one written.
    let topology: petritype_runner::protocol::Topology =
        serde_json::from_value(state["topology"].clone()).unwrap();
    assert_eq!(serde_json::to_value(&topology).unwrap(), state["topology"]);
}

/// A parameter that holds a length is a number of seconds on the wire: a
/// factory decodes the one `load` gives to a length, and `set_param` takes
/// one, which works the due instant out again from the same start, told by
/// its `enabled`. Anything else is `invalid_params`, nothing changed.
#[test]
fn a_length_parameter_is_a_number_of_seconds_on_the_wire() {
    let mut h = H::bakery();
    h.result(
        "load",
        json!({"net": "oven", "params": {"proof": 120}, "clock": still()}),
    );
    assert_eq!(h.state()["transitions"]["Bake"]["due"], at(120));
    let lines = h.send("set_param", json!({"param": "proof", "value": 60.5}));
    assert_eq!(
        methods(&lines),
        ["param_changed", "enabled", "answer"],
        "{lines:#?}"
    );
    let bake = &first(&lines, "enabled")["transitions"]["Bake"];
    assert_eq!(
        (&bake["enabled_since"], &bake["due"]),
        (&json!(START), &json!("2030-01-01T00:01:00.500Z")),
        "from the same start"
    );
    for value in [json!("60"), json!(-1), json!({"secs": 60, "nanos": 0})] {
        assert_eq!(
            h.error("set_param", json!({"param": "proof", "value": value}))["code"],
            "invalid_params",
            "{value}"
        );
    }
    assert_eq!(
        h.state()["transitions"]["Bake"]["due"],
        "2030-01-01T00:01:00.500Z"
    );
}

// ----- B: the state tells what is kept -----------------------------------------

/// A timed transition enabled and not yet due tells since when and when it
/// is due, and is not firable; the clock tells what is next due in the
/// tree. Once the clock reads the due instant it is firable. An untimed
/// transition, and one not enabled, tells neither.
#[test]
fn the_state_tells_since_when_a_transition_is_enabled_and_when_it_is_due() {
    let mut h = H::bakery();
    h.load("oven", still());
    let state = h.state();
    let bake = &state["transitions"]["Bake"];
    assert_eq!(
        (
            &bake["enabled"],
            &bake["firable"],
            &bake["enabled_since"],
            &bake["due"]
        ),
        (&json!(true), &json!(false), &json!(START), &json!(at(300)))
    );
    assert!(bake.get("timing_failed").is_none());
    assert_eq!(
        state["clock"],
        json!({"kind": "simulated", "now": START, "rate": 0, "next_due": at(300)})
    );
    h.result("advance", json!({}));
    let state = h.state();
    assert_eq!(state["transitions"]["Bake"]["firable"], true);
    assert_eq!(state["clock"]["next_due"], at(300), "due, not yet chosen");
    h.result("fire", json!({"transition": "Bake"}));
    let state = h.state();
    let bake = state["transitions"]["Bake"].as_object().unwrap();
    assert!(
        !bake.contains_key("enabled_since") && !bake.contains_key("due"),
        "not enabled: {bake:?}"
    );
    assert!(state["clock"].get("next_due").is_none(), "nothing due");
}

/// An `advance` that brings a timed transition due is a change like any
/// other: its `enabled`, carrying since when and when it is due, follows
/// its `clock`, which carries what is next due, and both come before the
/// answer. An `enabled` tells the three when they change.
#[test]
fn an_advance_that_brings_a_transition_due_is_told_by_its_enabled() {
    let mut h = H::bakery();
    h.load("oven", still());
    let lines = h.send("advance", json!({"by": 100}));
    assert_eq!(methods(&lines), ["clock", "answer"], "nothing changed");
    assert_eq!(first(&lines, "clock")["next_due"], at(300));
    let lines = h.send("advance", json!({}));
    assert_eq!(
        methods(&lines),
        ["clock", "enabled", "answer"],
        "{lines:#?}"
    );
    assert_eq!(
        first(&lines, "clock"),
        &json!({"now": at(300), "rate": 0, "next_due": at(300),
                "marking_stamp": 0, "running": false, "running_stamp": 0})
    );
    assert_eq!(
        first(&lines, "enabled")["transitions"],
        json!({"Bake": {"enabling_degree": 1, "waiting_for_free_token": false, "firable": true,
                        "waiting_for_thread": false, "enabled_since": START, "due": at(300)}})
    );
    // A timed transition in a net inside comes due too: that net's
    // `enabled`, after the loaded net's.
    let annexed = NetEntry::new("annexed", |params: &Params| {
        let mut b = NetBuilder::new();
        b.subnet_place("Annex", oven(params, None)?);
        Ok(b.build()?)
    })
    .param(proof());
    let mut inside = H::over(vec![annexed]);
    inside.load("annexed", still());
    let lines = inside.send("advance", json!({}));
    assert_eq!(methods(&lines), ["clock", "nested", "answer"], "{lines:#?}");
    let nested = first(&lines, "nested");
    assert_eq!(nested["path"], json!([{"place": "Annex"}]));
    assert_eq!(
        nested["event"]["params"]["transitions"]["Bake"]["firable"],
        true
    );

    // Its firing: enabled again it is not, and its entry says so.
    let lines = h.send("fire", json!({"transition": "Bake"}));
    let enabled = lines
        .iter()
        .rev()
        .find(|line| line["method"] == "enabled")
        .unwrap();
    assert_eq!(
        enabled["params"]["transitions"]["Bake"],
        json!({"enabling_degree": 0, "waiting_for_free_token": false, "firable": false,
               "waiting_for_thread": false})
    );
}

/// A firing of a timed transition tells the due instant it was chosen for
/// wherever its launch or its reservation is told: its `reserved`, its
/// `launched`, its entry in the state, and its log entry. An untimed
/// transition's firing tells none.
#[test]
fn a_firing_tells_when_it_was_due() {
    let gate = Gate::new();
    let held = gate.clone();
    let entry = NetEntry::new("proofer", move |_: &Params| {
        let mut b = NetBuilder::new();
        let batch = b.place::<u32>("Batch");
        let jar = b.place::<u32>("Jar");
        b.seed(batch, [1]);
        b.seed(jar, [1]);
        let gate = held.clone();
        b.transition(
            "Proof",
            (TakeArc::new(batch).named("batch"),),
            (),
            move |_: Lent<u32>| gate.pass(),
        )
        .waits_for_launch()
        .timing(Timing::after(secs(30)));
        b.transition(
            "Stir",
            (TakeArc::new(jar).named("jar"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline();
        Ok(b.build()?)
    });
    let mut h = H::over(vec![entry]);
    h.load("proofer", still());
    let lines = h.send("fire", json!({"transition": "Stir"}));
    assert!(first(&lines, "launched").get("due_at").is_none());
    h.result("advance", json!({}));
    let lines = h.send("fire", json!({"transition": "Proof"}));
    assert_eq!(first(&lines, "reserved")["due_at"], at(30));
    let reserved = &h.state()["transitions"]["Proof"]["reserved"][0];
    assert_eq!(reserved["due_at"], at(30));
    let lines = h.send("launch", json!({"transition": "Proof"}));
    let launched = first(&lines, "launched");
    assert_eq!(
        (&launched["launched_at"], &launched["due_at"]),
        (&json!(at(30)), &json!(at(30)))
    );
    assert!(launched.get("deadline_at").is_none(), "none declared");
    gate.arrivals(1);
    let flying = &h.state()["transitions"]["Proof"]["in_flight"][0];
    assert_eq!(flying["due_at"], at(30));
    gate.open();
    h.wakes.take(1);
    h.raw(Input::Returned);
    let entries = h.result("get_log", json!({}))["entries"].clone();
    assert!(entries[0].get("due_at").is_none(), "Stir: {entries:#?}");
    assert_eq!(entries[1]["due_at"], at(30), "{entries:#?}");
}

/// A firing of a transition with a net-time deadline tells it with its
/// launch: its `launched`, its entry in flight and its log entry. Held
/// open past it, once the holder has advanced to it and the net looks, it
/// fails `deadline_passed`, abandoned: so the `failed`, the answer that
/// waited for it and the state's `abandoned` entry tell it, and the
/// function's return is told.
#[test]
fn a_firing_past_its_deadline_fails_deadline_passed() {
    let gate = Gate::new();
    let held = gate.clone();
    let entry = NetEntry::new("glazier", move |_: &Params| glazier(&held, None));
    let mut h = H::over(vec![entry]);
    h.load("glazier", still());
    let lines = h.send("fire", json!({"transition": "Glaze", "wait": true}));
    assert_eq!(
        methods(&lines),
        ["launched", "enabled"],
        "answered once it ends"
    );
    let launched = first(&lines, "launched");
    assert_eq!(
        (&launched["launched_at"], &launched["deadline_at"]),
        (&json!(START), &json!(at(10)))
    );
    assert!(launched.get("due_at").is_none(), "untimed");
    gate.arrivals(1);
    let flying = &h.state()["transitions"]["Glaze"]["in_flight"][0];
    assert_eq!(flying["deadline_at"], at(10));
    assert_eq!(
        h.state()["clock"]["next_due"],
        at(10),
        "the deadline is due"
    );
    assert_eq!(
        h.result("advance", json!({})),
        json!({"now": at(10), "running": false, "running_stamp": 0})
    );
    let lines = h.raw(Input::Tick);
    let failed = first(&lines, "failed");
    assert_eq!(
        (&failed["kind"], &failed["abandoned"]),
        (&json!("deadline_passed"), &json!(true))
    );
    let answer = lines.iter().find(|line| line["id"] == "2").unwrap();
    assert_eq!(
        (
            &answer["result"]["firings"][0]["status"],
            &answer["result"]["firings"][0]["kind"]
        ),
        (&json!("failed"), &json!("deadline_passed"))
    );
    let abandoned = &h.state()["abandoned"];
    assert_eq!(
        abandoned,
        &json!([{"firing": 1, "transition": "Glaze", "kind": "deadline_passed",
                 "launched_at": START}])
    );
    let entry = &h.result("get_log", json!({}))["entries"][0];
    assert_eq!(
        (&entry["outcome"], &entry["deadline_at"]),
        (&json!("failed"), &json!(at(10)))
    );
    gate.open();
    h.wakes.take(1);
    let lines = h.raw(Input::Returned);
    assert_eq!(first(&lines, "function_returned")["firing"], 1);
    assert_eq!(h.state()["abandoned"], json!([]));
}

/// A firing whose deadline was its launch is told in one sentence however
/// it launched, by `fire`, `step`, the `launch` of a reservation and the
/// run a `start` began: on its `failed`, nothing abandoned, and as the run
/// stops on it.
#[test]
fn a_deadline_at_the_launch_is_told_in_one_sentence_whatever_launched_it() {
    let said = format!(
        "firing 1 of transition \"Work\" had not landed by its net-time deadline, {START}: its \
         deadline was its launch, so its transition function never started"
    );
    for method in ["fire", "step", "launch", "start"] {
        let waits = method == "launch";
        let entry = NetEntry::new("at-the-launch", move |_: &Params| at_the_launch(waits));
        let mut h = H::over(vec![entry]);
        h.load("at-the-launch", still());
        let lines = if waits {
            let fired = h.send("fire", json!({}));
            assert!(
                methods(&fired).contains(&"reserved".to_owned()),
                "reserved, not launched: {fired:#?}"
            );
            h.send("launch", json!({"transition": "Work"}))
        } else {
            h.send(method, json!({}))
        };
        let failed = first(&lines, "failed");
        assert_eq!(
            (&failed["kind"], failed.get("abandoned"), &failed["error"]),
            (&json!("deadline_passed"), None, &json!(said)),
            "{method}"
        );
        if method == "start" {
            let stopped = first(&lines, "execution_stopped");
            assert_eq!(
                (
                    &stopped["reason"],
                    &stopped["error_type"],
                    &stopped["message"]
                ),
                (&json!("transition_failed"), &json!("error"), &json!(said)),
                "{method}"
            );
        }
    }
}

// ----- C: requests -------------------------------------------------------------

/// A named `fire`, or a press that fires, of a timed transition enabled
/// and not yet due is refused `not_due`, naming the transition, its net and
/// the instant it is due, after `not_enabled` and before `outranked`.
/// Nothing changes.
#[test]
fn a_transition_not_yet_due_is_refused_not_due() {
    let entry = NetEntry::new("counter", |_: &Params| {
        let mut b = NetBuilder::new();
        let dough = b.place::<u32>("Dough");
        let broom = b.place::<u32>("Broom");
        b.seed(dough, [1]);
        b.seed(broom, [1]);
        b.transition(
            "Sweep",
            (TakeArc::new(broom).named("broom"),),
            (broom.named("broom").passing_on("broom"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(1.0);
        b.transition(
            "Bake",
            (TakeArc::new(dough).named("dough"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(300)));
        Ok(b.build()?)
    });
    let mut h = H::over(vec![
        NetEntry::new("oven", |params: &Params| oven(params, None)).param(proof()),
        entry,
    ]);
    h.load("oven", still());
    let error = h.error("fire", json!({"transition": "Bake"}));
    assert_eq!(error["code"], "not_due");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("\"Bake\"")
            && message.contains("net \"oven\"")
            && message.contains(&at(300)),
        "names the transition, its net and when it is due: {message}"
    );
    assert_eq!(
        h.error("press", json!({"control": "bake"}))["code"],
        "not_due"
    );
    h.result("switch_off", json!({"transition": "Bake"}));
    assert_eq!(
        h.error("fire", json!({"transition": "Bake"}))["code"],
        "not_enabled",
        "not enabled comes first"
    );
    // Held back by a firable transition of higher priority, and not due:
    // not due comes first.
    h.load("counter", still());
    let before = h.state()["marking_stamp"].clone();
    assert_eq!(
        h.error("fire", json!({"transition": "Bake"}))["code"],
        "not_due"
    );
    assert_eq!(h.state()["marking_stamp"], before, "nothing changed");
}

/// On a clock that stands still, `advance` is refused `due_first` past a
/// timed transition's due instant, and past a firing's deadline, each named
/// with its net, the loaded net by the name `load` gave it, and the instant.
#[test]
fn advance_is_refused_due_first_by_a_timed_transition_and_by_a_deadline() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut h = H::over(vec![
        NetEntry::new("oven", |params: &Params| oven(params, None)).param(proof()),
        NetEntry::new("glazier", move |_: &Params| glazier(&held, None)),
    ]);
    h.load("oven", still());
    let error = h.error("advance", json!({"to": at(301)}));
    let message = error["message"].as_str().unwrap();
    assert_eq!(error["code"], "due_first");
    assert_eq!(
        message,
        format!(
            "the clock stands still, and transition \"Bake\" of net \"oven\" is due to fire at \
             {}, before the instant asked: advance to that first, and it happens when its net \
             next chooses",
            at(300)
        )
    );
    h.load("glazier", still());
    h.send("fire", json!({"transition": "Glaze"}));
    gate.arrivals(1);
    let error = h.error("advance", json!({"by": 11}));
    let message = error["message"].as_str().unwrap();
    assert_eq!(error["code"], "due_first");
    assert_eq!(
        message,
        format!(
            "the clock stands still, and firing 1 of transition \"Glaze\" of net \"glazier\" \
             reaches its net_time_deadline at {}, before the instant asked: advance to that \
             first, and it ends when its net next lands or fails it",
            at(10)
        )
    );
    gate.open();
}

/// On a clock that stands still, `advance {by: 0}` and `advance {to: now}`
/// succeed even when a parameter change moved a due instant strictly before
/// the current reading, while an unnamed `advance` or any positive move is
/// still refused `due_first`.
#[test]
fn zero_advance_succeeds_over_the_wire_when_what_is_due_lies_before_now() {
    let mut h = H::over(vec![
        NetEntry::new("oven", |params: &Params| oven(params, None)).param(proof()),
    ]);
    h.load("oven", still());
    assert_eq!(
        h.result("advance", json!({})),
        json!({"now": at(300), "running": false, "running_stamp": 0})
    );
    h.result("set_param", json!({"param": "proof", "value": 0}));
    assert_eq!(
        h.result("advance", json!({"by": 0})),
        json!({"now": at(300), "running": false, "running_stamp": 0})
    );
    assert_eq!(
        h.result("advance", json!({"to": at(300)})),
        json!({"now": at(300), "running": false, "running_stamp": 0})
    );
    assert_eq!(h.error("advance", json!({}))["code"], "due_first");
    assert_eq!(
        h.error("advance", json!({"by": 0.001}))["code"],
        "due_first"
    );
}

/// A timing that fails is told as a failing priority function is: its
/// transition is not firable and tells `timing_failed`, with no due
/// instant; a named `fire` meets it, `net_function_failed`, and a run
/// stops on it, `transition_failed`.
#[test]
fn a_timing_that_fails_is_told_as_a_failing_priority() {
    let entry = NetEntry::new("broken", |_: &Params| {
        let mut b = NetBuilder::new();
        let dough = b.place::<u32>("Dough");
        b.seed(dough, [1]);
        b.transition(
            "Bake",
            (TakeArc::new(dough).named("dough"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::function("never", (), |_: SystemTime| None));
        Ok(b.build()?)
    });
    let mut h = H::over(vec![entry]);
    h.load("broken", still());
    let bake = h.state()["transitions"]["Bake"].clone();
    assert_eq!(
        (&bake["enabled"], &bake["firable"], &bake["timing_failed"]),
        (&json!(true), &json!(false), &json!(true))
    );
    assert!(bake.get("due").is_none());
    assert_eq!(
        h.error("fire", json!({"transition": "Bake"}))["code"],
        "net_function_failed"
    );
    let lines = h.send("start", json!({}));
    let stopped = first(&lines, "execution_stopped");
    assert_eq!(stopped["reason"], "transition_failed", "{lines:#?}");
}

/// A timing whose function panics is told with the panic's words, of the
/// loaded net or one inside, as a panicking guard is: in the answer to a
/// `fire` and in the stop of a run.
#[test]
fn a_timing_that_panics_is_told_with_the_panic_s_words() {
    fn oven() -> NetBuilder {
        let mut b = NetBuilder::new();
        b.transition("Bake", (), (), || ())
            .inline()
            .timing(Timing::function(
                "sundial",
                (),
                |_: SystemTime| -> Option<SystemTime> { panic!("no sun") },
            ));
        b
    }
    for inside in [false, true] {
        let entry = NetEntry::new("bakery", move |_: &Params| {
            if !inside {
                return Ok(oven().build()?);
            }
            let mut b = NetBuilder::new();
            b.subnet_place("Oven", oven().build()?);
            Ok(b.build()?)
        });
        let mut h = H::over(vec![entry]);
        h.load("bakery", still());
        let net = if inside {
            let id = &h.state()["marking"]["places"]["Oven"]["subnet"]["nested_id"];
            let id = id.as_str().expect("its nested id").to_owned();
            format!(" inside the net with nested_id {id}")
        } else {
            String::new()
        };
        let words = format!("the timing of transition \"Bake\"{net} panicked: no sun");
        let refused = h.error("fire", json!({}));
        assert_eq!(refused["code"], "net_function_failed");
        let message = refused["message"].as_str().expect("words");
        assert!(message.ends_with(&words), "{message}");
        let lines = h.send("start", json!({}));
        let stopped = first(&lines, "execution_stopped");
        let message = stopped["message"].as_str().expect("words");
        assert!(message.ends_with(&words), "{message}");
    }
}

/// A transition whose timing failed tells its priority, and what outranks
/// it, as the Python runner writes them (PROTOCOL.md §5.2): in a state and
/// in an `enabled`.
#[test]
fn a_transition_whose_timing_failed_tells_its_priority_and_what_outranks_it() {
    let entry = NetEntry::new("bakery", |_: &Params| {
        let mut b = NetBuilder::new();
        b.exposed();
        let coal = b.place::<u32>("Coal");
        b.serializable(coal);
        b.transition("Bake", (), (), || ())
            .inline()
            .timing(Timing::function("never", (), |_: SystemTime| None))
            .priority(1.0);
        b.transition(
            "Stoke",
            (TakeArc::new(coal).named("coal"),),
            (),
            |_: Lent<u32>| (),
        )
        .inline()
        .priority(2.0);
        Ok(b.build()?)
    });
    let mut h = H::over(vec![entry]);
    h.load("bakery", still());
    let zeros = json!({"reserved": 0, "launched": 0, "landed": 0, "failed": 0});
    let mut bake = json!({
        "switched_on": true, "enabled": true, "enabling_degree": 1,
        "waiting_for_free_token": false, "firable": false, "waiting_for_thread": false,
        "reserved": [], "in_flight": [], "between_tries": [], "counts": zeros,
        "priority": 1.0, "enabled_since": START, "timing_failed": true,
    });
    assert_eq!(h.state()["transitions"]["Bake"], bake);
    let lines = h.send("inject", json!({"place": "Coal", "token": 1}));
    let by = json!({"transition": "Stoke", "priority": 2.0});
    bake["outranked_by"] = by.clone();
    assert_eq!(h.state()["transitions"]["Bake"], bake);
    let enabled = first(&lines, "enabled");
    assert_eq!(enabled["transitions"]["Bake"]["outranked_by"], by);
}

/// An instant after the last a clock keeps, 9999-12-31T23:59:59.999Z, is
/// `invalid_params` wherever a request gives one: a clock's start in
/// `load`, an `advance` and a run's `until`.
#[test]
fn an_instant_after_the_last_a_clock_keeps_is_invalid_params() {
    let mut h = H::bakery();
    let past = "10000-01-01T00:00:00.000Z";
    let lines = h.send(
        "load",
        json!({"net": "oven", "clock": {"kind": "simulated", "start": past}}),
    );
    assert_eq!(lines.last().unwrap()["error"]["code"], "invalid_params");
    h.load("oven", still());
    for (method, params) in [
        ("advance", json!({"to": past})),
        ("advance", json!({"by": 1e12})),
        ("start", json!({"until": past})),
    ] {
        assert_eq!(
            h.error(method, params.clone())["code"],
            "invalid_params",
            "{method} {params}"
        );
    }
}

// ----- D: a run ----------------------------------------------------------------

/// A run given `until` on a clock that stands still advances the clock as
/// the library's run does, each advance told by its `clock` before what
/// follows from it: to each due instant at or before `until`, where `Ring`
/// fires, telling it was due then, and at last to `until`, where it stops,
/// `until_reached`. `until` that is no instant, or before the reading, is
/// `invalid_params`.
#[test]
fn a_run_on_a_still_clock_advances_to_each_due_instant_and_stops_at_until() {
    let mut h = H::bakery();
    h.load("ticker", still());
    for until in [json!("soon"), json!(5), json!("2029-12-31T23:59:59.000Z")] {
        assert_eq!(
            h.error("start", json!({"until": until}))["code"],
            "invalid_params",
            "{until}"
        );
    }
    let lines = h.send("start", json!({"until": at(35)}));
    let shown: Vec<String> = lines
        .iter()
        .filter_map(|line| match line["method"].as_str() {
            Some("clock") => Some(format!("clock {}", line["params"]["now"])),
            Some("launched") => Some(format!("launched {}", line["params"]["due_at"])),
            Some("execution_stopped") => Some(format!("stopped {}", line["params"]["reason"])),
            _ => None,
        })
        .collect();
    let clock = |n| format!("clock \"{}\"", at(n));
    let launched = |n| format!("launched \"{}\"", at(n));
    assert_eq!(
        shown,
        [
            clock(10),
            launched(10),
            clock(20),
            launched(20),
            clock(30),
            launched(30),
            clock(35),
            "stopped \"until_reached\"".to_owned(),
        ],
        "{lines:#?}"
    );
    let state = h.state();
    assert_eq!(
        (&state["running"], &state["clock"]["now"]),
        (&json!(false), &json!(at(35)))
    );
}

/// `start` refuses an `until` that is no instant, is after the last instant
/// a clock keeps or is before the clock's reading, `invalid_params`, before
/// it refuses to start while a function the engine abandoned still runs,
/// `function_still_running`. An `until` equal to the reading is taken: on a
/// clock that stands still the run stops there at once, `until_reached`,
/// with no `clock` line. A `start` without `until` runs with none, whatever
/// an earlier one gave.
#[test]
fn start_checks_its_until_before_a_function_still_running() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut h = H::over(vec![
        NetEntry::new("glazier", move |_: &Params| glazier(&held, None)),
        NetEntry::new("ticker", ticker),
    ]);
    h.load("glazier", still());
    h.send("fire", json!({"transition": "Glaze"}));
    gate.arrivals(1);
    assert_eq!(
        h.result("advance", json!({})),
        json!({"now": at(10), "running": false, "running_stamp": 0})
    );
    let lines = h.raw(Input::Tick);
    assert_eq!(first(&lines, "failed")["abandoned"], true, "{lines:#?}");
    for until in [
        json!("soon"),
        json!("10000-01-01T00:00:00.000Z"),
        json!(at(9)),
    ] {
        assert_eq!(
            h.error("start", json!({"until": until}))["code"],
            "invalid_params",
            "{until}"
        );
    }
    for params in [
        json!({"until": at(10)}),
        json!({"until": at(20)}),
        json!({}),
    ] {
        assert_eq!(
            h.error("start", params.clone())["code"],
            "function_still_running",
            "{params}"
        );
    }
    gate.open();
    h.wakes.take(1);
    h.raw(Input::Returned);

    h.load("ticker", still());
    let lines = h.send("start", json!({"until": START}));
    assert_eq!(
        methods(&lines),
        ["answer", "execution_stopped"],
        "{lines:#?}"
    );
    assert_eq!(lines[1]["params"]["reason"], "until_reached");
    let lines = h.send("start", json!({"until": at(15)}));
    assert_eq!(
        lines.last().unwrap()["params"]["reason"],
        "until_reached",
        "{lines:#?}"
    );
    let lines = h.send("start", json!({}));
    let stopped = &lines.last().unwrap()["params"];
    assert_eq!(
        (&stopped["reason"], &stopped["waiting"]["kind"]),
        (&json!("waiting"), &json!("clock")),
        "no `until` is left from the run before: {lines:#?}"
    );
    assert_eq!(h.state()["clock"]["now"], at(15));
}

/// A run on a clock that stands still, with nothing to launch, nothing in
/// flight and the net waiting for the clock, stops `waiting` for it,
/// carrying what is next due; a `"24/7"` net idles instead, its `idle`
/// carrying both, and an `advance` wakes it. A launch waited for is told
/// before the clock, the clock beside it.
#[test]
fn a_run_on_a_still_clock_stops_or_idles_waiting_for_the_clock() {
    let mut h = H::bakery();
    h.load("oven", still());
    let lines = h.send("start", json!({}));
    let bake = json!({
        "kind": "clock",
        "words": format!("waits for the clock: transition \"Bake\" is due to fire at {}", at(300)),
        "transition": "Bake",
        "at": at(300),
        "what": "fire",
        "switched_off": false,
    });
    assert_eq!(
        first(&lines, "execution_stopped"),
        &json!({"reason": "waiting", "next_due": at(300), "waiting": bake,
                "marking_stamp": 0, "running": false, "running_stamp": 2})
    );
    h.load("oven-24/7", still());
    let lines = h.send("start", json!({}));
    assert_eq!(
        first(&lines, "idle"),
        &json!({"idle_since": START, "next_due": at(300), "waiting": bake,
                "marking_stamp": 0, "running": true, "running_stamp": 3})
    );
    let lines = h.send("advance", json!({}));
    assert_eq!(
        methods(&lines)[..3],
        ["clock", "enabled", "answer"],
        "{lines:#?}"
    );
    assert_eq!(
        first(&lines, "launched")["due_at"],
        at(300),
        "the run fires it"
    );

    let entry = NetEntry::new("both", |_: &Params| {
        let mut b = NetBuilder::new();
        let batch = b.place::<u32>("Batch");
        let dough = b.place::<u32>("Dough");
        b.seed(batch, [1]);
        b.seed(dough, [1]);
        b.transition(
            "Proof",
            (TakeArc::new(batch).named("batch"),),
            (),
            |_: Lent<u32>| {},
        )
        .waits_for_launch();
        b.transition(
            "Bake",
            (TakeArc::new(dough).named("dough"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(300)));
        Ok(b.build()?)
    });
    let mut h = H::over(vec![entry]);
    h.load("both", still());
    let lines = h.send("start", json!({}));
    let stopped = first(&lines, "execution_stopped");
    assert_eq!(
        (
            &stopped["reason"],
            &stopped["waiting"]["kind"],
            &stopped["waiting"]["transition"],
            &stopped["waiting"]["clock"]["transition"]
        ),
        (
            &json!("waiting"),
            &json!("launch"),
            &json!("Proof"),
            &json!("Bake")
        )
    );
    assert!(stopped.get("next_due").is_none(), "{stopped}");
}

/// A firing's net-time deadline wakes the runner whether or not its net
/// runs, as its real-time limit does (PROTOCOL.md §6.3): on a clock that
/// moves, `Glaze`, fired by name and held open, fails once the clock reads
/// its deadline, ten seconds on, well before its limit.
#[test]
fn a_firing_s_deadline_wakes_the_runner_whether_or_not_its_net_runs() {
    let hand = ManualTime::new(start());
    let gate = Gate::new();
    let (held, glazing) = (gate.clone(), hand.clone());
    let mut h = H::over(vec![NetEntry::new("glazier", move |_: &Params| {
        glazier(&held, Some(&glazing))
    })]);
    h.load(
        "glazier",
        json!({"kind": "simulated", "start": START, "rate": 1}),
    );
    let lines = h.send("fire", json!({"transition": "Glaze"}));
    assert_eq!(first(&lines, "launched")["transition"], "Glaze");
    gate.arrivals(1);
    assert_eq!(h.owner.wake_in(), Some(secs(10)), "not running");
    hand.move_on(secs(10));
    let lines = h.raw(Input::Tick);
    assert_eq!(first(&lines, "failed")["kind"], "deadline_passed");
    gate.open();
    h.wakes.take(1);
    h.raw(Input::Returned);
}

/// On a clock that moves, a run does not stop or idle while the net waits
/// for the clock: the runner's one timer is set for the next due instant
/// and, when it goes off, the run fires. A firing's deadline wakes it too.
/// Not running, the runner sets no timer for the next due instant. With
/// `until`, the run stops once the clock reads it, `until_reached`, a
/// `"24/7"` net's too.
#[test]
fn a_run_on_a_moving_clock_wakes_at_the_next_due_instant() {
    let hand = ManualTime::new(start());
    let gate = Gate::new();
    let (on, held, glazing) = (hand.clone(), gate.clone(), hand.clone());
    let moving = json!({"kind": "simulated", "start": START, "rate": 1});
    let mut h = H::over(vec![
        NetEntry::new("oven", move |params: &Params| oven(params, Some(&on))).param(proof()),
        NetEntry::new("glazier", move |_: &Params| glazier(&held, Some(&glazing)))
            .hosting(Hosting::Continuous),
    ]);
    h.load("oven", moving.clone());
    assert_eq!(h.owner.wake_in(), None, "not running: no timer");
    let lines = h.send("start", json!({}));
    assert_eq!(methods(&lines), ["answer"], "no stop, no idle: {lines:#?}");
    assert_eq!(h.owner.wake_in(), Some(secs(300)));
    hand.move_on(secs(120));
    assert_eq!(h.owner.wake_in(), Some(secs(180)));
    // The timer goes off: what is due now is the run's, no longer a wait.
    hand.move_on(secs(180));
    let lines = h.raw(Input::Tick);
    let launched = first(&lines, "launched");
    assert_eq!(
        (&launched["launched_at"], &launched["due_at"]),
        (&json!(at(300)), &json!(at(300)))
    );

    // A deadline: the run's own firing, held open, fails once the clock
    // reads it.
    h.load("glazier", moving.clone());
    h.send("start", json!({}));
    gate.arrivals(1);
    assert_eq!(
        h.owner.wake_in(),
        Some(secs(10)),
        "the deadline, before the limit"
    );
    hand.move_on(secs(10));
    let lines = h.raw(Input::Tick);
    assert_eq!(first(&lines, "failed")["kind"], "deadline_passed");
    h.send("stop", json!({}));
    gate.open();
    h.wakes.take(1);
    h.raw(Input::Returned);

    // `until`, on a clock that moves: the run stops once it reads it. The
    // clock is made afresh by the load, at its start.
    h.load("oven", moving);
    assert_eq!(h.state()["clock"]["now"], START);
    h.send("start", json!({"until": at(10)}));
    assert_eq!(h.owner.wake_in(), Some(secs(10)), "until comes before Bake");
    hand.move_on(secs(10));
    let lines = h.raw(Input::Tick);
    assert_eq!(
        first(&lines, "execution_stopped")["reason"],
        "until_reached",
        "{lines:#?}"
    );
    assert_eq!(h.owner.wake_in(), None);
}
