//! A press whose command meets the net's own code failing is answered as
//! the same command from a request is (PROTOCOL.md §5.2, §6.6): a fire
//! control's fire that meets a priority that is not a number, a timing
//! that fails, or a guard, a filter or a priority function that panics, as
//! a named `fire` is, `net_function_failed` in the words of the fire with
//! the press named as what was refused, and nothing fires; a launch
//! control's launch that meets a parameter whose copy panics as a `launch`
//! is. A command that writes a place is answered `pressed`, the guard it
//! wakes told failing in the `enabled` that follows, as for an `inject`;
//! and a control whose own function panics is `internal`.

use std::time::{Duration, SystemTime};

use petritype::control::{Control, ControlKind, Value as Pressing};
use petritype::{Command, Filter, Guard, Lent, Net, NetBuilder, Param, Priority, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

/// An owner of the nets here, each request followed while a firing is in
/// flight.
struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    /// An owner with `net` loaded on a simulated clock that stands still.
    fn loaded(net: &str) -> H {
        let mut owner = Owner::new(nets(), Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            next: 0,
        };
        let clock = json!({"kind": "simulated", "start": "2030-01-01T00:00:00.000Z"});
        let lines = h.send("load", json!({"net": net, "threads": 2, "clock": clock}));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:?}"
        );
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

    /// The error `method` is answered with, its lines nothing but the
    /// answer: a refusal tells no event.
    fn error(&mut self, method: &str, params: Value) -> (String, String) {
        let lines = self.send(method, params.clone());
        assert_eq!(lines.len(), 1, "{method} {params}: {lines:#?}");
        let error = &lines[0]["error"];
        (
            error["code"].as_str().expect("an error").to_owned(),
            error["message"].as_str().expect("a message").to_owned(),
        )
    }

    fn state(&mut self) -> Value {
        let lines = self.send("get_state", json!({}));
        lines.last().unwrap()["result"].clone()
    }
}

/// How the net's own code fails as `Weigh` is fired.
#[derive(Clone, Copy, Debug)]
enum How {
    /// Its priority function answers NaN.
    NanPriority,
    /// Its timing answers no instant.
    NoInstant,
    /// Its timing panics.
    TimingPanics,
    /// Its guard panics.
    GuardPanics,
    /// Its arc's filter panics.
    FilterPanics,
    /// Its priority function panics.
    PriorityPanics,
}

const HOWS: [How; 3] = [How::NanPriority, How::NoInstant, How::TimingPanics];

/// The ways the net's own code panics as it is asked, which a press's
/// command, and not the control, meets.
const PANICS: [How; 3] = [How::GuardPanics, How::FilterPanics, How::PriorityPanics];

impl How {
    fn net(self) -> &'static str {
        match self {
            How::NanPriority => "nan-priority",
            How::NoInstant => "no-instant",
            How::TimingPanics => "timing-panics",
            How::GuardPanics => "guard-panics",
            How::FilterPanics => "filter-panics",
            How::PriorityPanics => "priority-panics",
        }
    }
}

/// `Parcels [1] -Weigh-> Weighed`, failing as `how` says, with the fire
/// control `weigh` and the button `weigh_by_hand`, whose own function
/// gives the same fire.
fn scales(how: How) -> Net {
    let mut b = NetBuilder::new();
    let parcels = b.place::<u32>("Parcels");
    let weighed = b.place::<u32>("Weighed");
    b.seed(parcels, [1]);
    let mut arc = TakeArc::new(parcels);
    if let How::FilterPanics = how {
        arc = arc.filter(Filter::function("sieve", |_: &u32| -> bool {
            panic!("the sieve is torn")
        }));
    }
    let mut weigh = b.transition(
        "Weigh",
        (arc.named("parcel"),),
        (weighed.named("weighed").passing_on("parcel"),),
        |parcel: Lent<u32>| (parcel.pass_on(),),
    );
    match how {
        How::NanPriority => {
            weigh.priority(Priority::function("rank", ("parcel",), |_: &u32| f64::NAN));
        }
        How::NoInstant => {
            weigh.timing(Timing::function("never", (), |_: SystemTime| None));
        }
        How::TimingPanics => {
            weigh.timing(Timing::function(
                "broken_clock",
                (),
                |_: SystemTime| -> Option<SystemTime> { panic!("no clock today") },
            ));
        }
        How::GuardPanics => {
            weigh.guard(Guard::function("scale", ("parcel",), |_: &u32| -> bool {
                panic!("the scale is broken")
            }));
        }
        How::FilterPanics => {}
        How::PriorityPanics => {
            weigh.priority(Priority::function("rank", ("parcel",), |_: &u32| -> f64 {
                panic!("no rank today")
            }));
        }
    }
    let weigh = weigh.id();
    b.control(Control::fire("weigh", "Weigh", weigh));
    b.control(Control::button(
        "weigh_by_hand",
        "Weigh by hand",
        move |_, _| Ok(Some(Command::fire(weigh))),
    ));
    b.build().expect("the scales")
}

/// `Parcels -Weigh-> Weighed`, `Parcels` empty and open to `inject`, whose
/// guard panics on 13 and lets any other parcel through; the inject control
/// `add` puts the number its slider is set to, and the button `jam`
/// panics.
fn intake(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let parcels = b.place::<u32>("Parcels");
    let weighed = b.place::<u32>("Weighed");
    b.serializable(parcels);
    b.port(parcels);
    b.transition(
        "Weigh",
        (TakeArc::new(parcels).named("parcel"),),
        (weighed.named("weighed").passing_on("parcel"),),
        |parcel: Lent<u32>| (parcel.pass_on(),),
    )
    .guard(Guard::function(
        "heavy_enough",
        ("parcel",),
        |parcel: &u32| {
            assert!(*parcel != 13, "an unlucky parcel");
            true
        },
    ));
    let slider = ControlKind::Slider {
        start: 0.0,
        stop: 20.0,
        step: 1.0,
    };
    let add = Control::inject("add", "Add", parcels, |value, _| match value {
        Pressing::Number(n) => n as u32,
        other => unreachable!("a slider's number, not {other:?}"),
    });
    b.control(add.with_kind(slider)?);
    b.control(Control::button("jam", "Jam", |_, _| {
        panic!("the button jammed")
    }));
    Ok(b.build()?)
}

/// A parameter whose copy panics, as a transition function is handed it.
#[derive(serde::Serialize, serde::Deserialize)]
struct Brittle;

impl Clone for Brittle {
    fn clone(&self) -> Brittle {
        panic!("brittle")
    }
}

/// `Crates [1] -Ship-> Shipped`, `Ship` waiting for its launch and handed
/// the parameter `glass`, whose copy panics; the launch control `ship`.
fn shipping(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let crates = b.place::<u32>("Crates");
    let shipped = b.place::<u32>("Shipped");
    b.seed(crates, [1]);
    b.param("glass", Brittle);
    let ship = b
        .transition(
            "Ship",
            (
                TakeArc::new(crates).named("crate"),
                Param::<Brittle>::named("glass"),
            ),
            (shipped.named("shipped").passing_on("crate"),),
            |crate_: Lent<u32>, _: Brittle| (crate_.pass_on(),),
        )
        .inline()
        .waits_for_launch()
        .id();
    b.control(Control::launch("ship", "Ship", ship));
    Ok(b.build()?)
}

fn nets() -> Vec<NetEntry> {
    let mut nets: Vec<NetEntry> = HOWS
        .iter()
        .chain(&PANICS)
        .map(|how| {
            let how = *how;
            NetEntry::new(how.net(), move |_: &Params| Ok(scales(how)))
        })
        .collect();
    nets.push(NetEntry::new("intake", intake));
    nets.push(NetEntry::new("shipping", shipping));
    nets
}

/// A fire control's press, and a button's whose own function gives the
/// same fire, that meet a choice that cannot be made are answered as the
/// named `fire` that meets it: `net_function_failed`, its words those of
/// the fire with the press named as what was refused, and nothing fired.
#[test]
fn a_press_that_fires_meets_a_failing_choice_as_a_named_fire_does() {
    for how in HOWS {
        let mut h = H::loaded(how.net());
        let (code, fired) = h.error("fire", json!({"transition": "Weigh"}));
        assert_eq!(code, "net_function_failed", "{how:?}: {fired}");
        let after = fired
            .strip_prefix("firing \"Weigh\" by name met an error before any launch: ")
            .unwrap_or_else(|| panic!("{how:?}: {fired}"));
        for control in ["weigh", "weigh_by_hand"] {
            let (code, message) = h.error("press", json!({"control": control}));
            assert_eq!(
                (code.as_str(), message.as_str()),
                (
                    "net_function_failed",
                    format!("a press of {control:?} met an error before any launch: {after}")
                        .as_str()
                ),
                "{how:?}"
            );
        }
        let state = h.state();
        assert_eq!(
            state["progress"]["counts"],
            json!({"reserved": 0, "launched": 0, "landed": 0, "failed": 0}),
            "{how:?}: nothing fired"
        );
        assert_eq!(state["marking"]["places"]["Parcels"]["count"], 1, "{how:?}");
    }
}

/// A control whose command writes a place is answered `pressed` however
/// the guard it wakes fares: the guard that panics is told in the
/// `enabled` that follows, `enabling_failed`, as an `inject` of the same
/// token tells it. A control whose own function panics is `internal`, in
/// words that name it, and nothing changes.
#[test]
fn a_press_that_writes_is_pressed_and_a_control_that_panics_is_internal() {
    let told = |lines: &[Value]| -> Vec<Value> {
        lines
            .iter()
            .filter(|line| line.get("method").is_some())
            .map(|line| json!([line["method"], line["params"]["transitions"]]))
            .collect()
    };
    let mut h = H::loaded("intake");
    let pressed = h.send("press", json!({"control": "add", "value": 13}));
    let put = H::loaded("intake").send("inject", json!({"place": "Parcels", "token": 13}));
    assert_eq!(told(&pressed), told(&put), "{pressed:#?}");
    assert_eq!(
        told(&pressed),
        [
            json!(["added", null]),
            json!(["enabled", {"Weigh": {"enabling_degree": 0, "waiting_for_free_token": false,
                                        "firable": false, "waiting_for_thread": false,
                                        "enabling_failed": true}}]),
        ]
    );
    assert_eq!(
        pressed.last().unwrap()["result"]["status"],
        "pressed",
        "{pressed:#?}"
    );

    let stamp = h.state()["marking_stamp"].clone();
    let (code, message) = h.error("press", json!({"control": "jam"}));
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("internal", "control \"jam\" panicked: the button jammed")
    );
    assert_eq!(h.state()["marking_stamp"], stamp, "nothing changed");
}

/// A fire control's press, and a button's whose own function gives the
/// same fire, whose fire meets a guard, a filter or a priority function
/// that panics, are answered as the named `fire` that meets it:
/// `net_function_failed`, in its words with the press named as what was
/// refused, and nothing fires. The control asked nothing of the net that
/// panicked: its own function did not fail.
#[test]
fn a_press_that_fires_meets_a_panicking_guard_filter_or_priority_as_a_named_fire_does() {
    for how in PANICS {
        let mut h = H::loaded(how.net());
        let (code, fired) = h.error("fire", json!({"transition": "Weigh"}));
        assert_eq!(code, "net_function_failed", "{how:?}: {fired}");
        let after = fired
            .strip_prefix("firing \"Weigh\" by name met an error before any launch: ")
            .unwrap_or_else(|| panic!("{how:?}: {fired}"));
        assert!(
            after.starts_with("the net's own code panicked: "),
            "{how:?}: {after}"
        );
        for control in ["weigh", "weigh_by_hand"] {
            let (code, message) = h.error("press", json!({"control": control}));
            assert_eq!(
                (code.as_str(), message.as_str()),
                (
                    "net_function_failed",
                    format!("a press of {control:?} met an error before any launch: {after}")
                        .as_str()
                ),
                "{how:?}"
            );
        }
        let state = h.state();
        assert_eq!(
            state["progress"]["counts"],
            json!({"reserved": 0, "launched": 0, "landed": 0, "failed": 0}),
            "{how:?}: nothing fired"
        );
        assert_eq!(state["marking"]["places"]["Parcels"]["count"], 1, "{how:?}");
    }
}

/// A launch control's press whose launch meets a parameter whose copy
/// panics is answered as the `launch` that meets it: `net_function_failed`,
/// in its words with the press named as what was refused, and the
/// reservation stands.
#[test]
fn a_press_that_launches_meets_a_panicking_copy_as_a_launch_does() {
    let mut h = H::loaded("shipping");
    let lines = h.send("fire", json!({"transition": "Ship"}));
    assert!(
        lines.last().unwrap().get("result").is_some(),
        "reserved: {lines:#?}"
    );
    let (code, launched) = h.error("launch", json!({"transition": "Ship"}));
    assert_eq!(
        (code.as_str(), launched.as_str()),
        (
            "net_function_failed",
            "launching \"Ship\" met an error before any launch: the net's own code panicked: \
             brittle"
        )
    );
    let (code, message) = h.error("press", json!({"control": "ship"}));
    assert_eq!(
        (code.as_str(), message.as_str()),
        (
            "net_function_failed",
            "a press of \"ship\" met an error before any launch: the net's own code panicked: \
             brittle"
        )
    );
    let state = h.state();
    assert_eq!(
        state["transitions"]["Ship"]["reserved"]
            .as_array()
            .map(Vec::len),
        Some(1),
        "the reservation stands: {state}"
    );
}
