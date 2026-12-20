//! A transition function's note on the wire (PROTOCOL.md §5, §6.3, §8):
//! `landed` carries `"note"`, a string, the key absent when the function
//! set none; so does a landed firing's entry in the answer of `fire`,
//! `step`, `launch` and `press`, and its entry in the log; and a landing in
//! a net inside carries it in its nested line. Every function runs inline,
//! so that it lands within the call that launches it.

use std::time::Duration;

use petritype::control::{Control, ControlKind, Value as LaunchValue};
use petritype::{AskFiring, FiringInfo, Lent, Net, NetBuilder, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params, StatusCell};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

/// `Inbox [1, 2, 3, 5] -Sort-> Out`, whose transition function notes
/// `sorted N` for an odd parcel and nothing for an even one; and `Held [9]
/// -Release-> Out`, which waits for its launch and notes `held for the
/// REASON` for a launch that hands it a text. The controls: `sort` fires
/// `Sort`, and `release` launches `Release` with a text.
fn post(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let held = b.place::<u32>("Held");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2, 3, 5]);
    b.seed(held, [9]);
    let sort = b
        .transition(
            "Sort",
            (TakeArc::new(inbox).named("parcel"), AskFiring),
            (out.named("out").passing_on("parcel"),),
            |n: Lent<u32>, firing: FiringInfo| {
                if *n % 2 == 1 {
                    firing.note(&format!("sorted {}", *n));
                }
                (n.pass_on(),)
            },
        )
        .inline()
        .id();
    let release = b
        .transition(
            "Release",
            (TakeArc::new(held).named("held"), AskFiring),
            (out.named("out").passing_on("held"),),
            |n: Lent<u32>, firing: FiringInfo| {
                if let LaunchValue::Text(reason) = firing.launch_value() {
                    firing.note(&format!("held for the {reason}"));
                }
                (n.pass_on(),)
            },
        )
        .waits_for_launch()
        .inline()
        .id();
    b.control(Control::fire("sort", "Sort", sort));
    b.control(
        Control::launch("release", "Release", release)
            .with_kind(ControlKind::Text { placeholder: None })
            .expect("a launch control of any kind"),
    );
    Ok(b.build()?)
}

/// A subnet place `Hub`, whose net is `Todo [7] -Work-> Done`, its
/// transition function noting `worked inside`.
fn hub(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.seed(todo, [7]);
    b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"), AskFiring),
        (done.named("done").passing_on("todo"),),
        |n: Lent<u32>, firing: FiringInfo| {
            firing.note("worked inside");
            (n.pass_on(),)
        },
    )
    .inline();
    let inside = b.build()?;
    let mut b = NetBuilder::new();
    b.subnet_place("Hub", inside);
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    fn loaded(name: &'static str, factory: fn(&Params) -> Result<Net, LoadError>) -> H {
        let entry = NetEntry::new(name, factory);
        let mut owner = Owner::new(vec![entry], StatusCell::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            next: 0,
        };
        let lines = h.send("load", json!({"net": name}));
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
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
}

/// The `note` of each `landed` among `lines`, `None` where the key is
/// absent.
fn landed_notes(lines: &[Value]) -> Vec<Option<&str>> {
    lines
        .iter()
        .filter(|line| line["method"] == "landed")
        .map(|line| note(&line["params"]))
        .collect()
}

/// The `note` of an entry, `None` where the key is absent; a note that is
/// there is a string.
fn note(entry: &Value) -> Option<&str> {
    entry
        .get("note")
        .map(|note| note.as_str().expect("a string"))
}

/// The entries of the answer's `firings`, the answer being the last line.
fn answered(lines: &[Value]) -> &[Value] {
    lines.last().unwrap()["result"]["firings"]
        .as_array()
        .expect("an answer with firings")
}

#[test]
fn fire_step_launch_and_press_tell_the_note_of_each_landing() {
    let mut h = H::loaded("post", post);

    let fired = h.send("fire", json!({"transition": "Sort", "wait": true}));
    assert_eq!(landed_notes(&fired), [Some("sorted 1")]);
    assert_eq!(note(&answered(&fired)[0]), Some("sorted 1"));

    let fired = h.send("fire", json!({"transition": "Sort", "wait": true}));
    assert_eq!(landed_notes(&fired), [None], "the key is absent");
    assert_eq!(answered(&fired)[0]["status"], "landed");
    assert_eq!(note(&answered(&fired)[0]), None);

    let stepped = h.send("step", json!({"wait": true}));
    assert_eq!(landed_notes(&stepped), [Some("sorted 3")]);
    assert_eq!(answered(&stepped)[0]["transition"], "Sort");
    assert_eq!(note(&answered(&stepped)[0]), Some("sorted 3"));

    let launched = h.send(
        "launch",
        json!({"transition": "Release", "value": "parade", "wait": true}),
    );
    assert_eq!(landed_notes(&launched), [Some("held for the parade")]);
    assert_eq!(note(&answered(&launched)[0]), Some("held for the parade"));

    let pressed = h.send("press", json!({"control": "sort"}));
    assert_eq!(landed_notes(&pressed), [Some("sorted 5")]);
    assert_eq!(answered(&pressed)[0]["status"], "landed");
    assert_eq!(note(&answered(&pressed)[0]), Some("sorted 5"));

    let log = h.send("get_log", json!({}));
    let entries = log.last().unwrap()["result"]["entries"].as_array().unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry["transition"].as_str().unwrap(), note(entry)))
            .collect::<Vec<_>>(),
        [
            ("Sort", Some("sorted 1")),
            ("Sort", None),
            ("Sort", Some("sorted 3")),
            ("Release", Some("held for the parade")),
            ("Sort", Some("sorted 5")),
        ]
    );
}

#[test]
fn a_landing_in_a_net_inside_tells_its_note_in_its_nested_line() {
    let mut h = H::loaded("hub", hub);

    let fired = h.send("fire", json!({"wait": true}));
    let nested: Vec<&Value> = fired
        .iter()
        .filter(|line| line["method"] == "nested" && line["params"]["event"]["method"] == "landed")
        .map(|line| &line["params"]["event"]["params"])
        .collect();
    assert_eq!(nested.len(), 1, "{fired:?}");
    assert_eq!(note(nested[0]), Some("worked inside"));
    assert_eq!(answered(&fired)[0]["path"], json!([{"place": "Hub"}]));
    assert_eq!(note(&answered(&fired)[0]), Some("worked inside"));

    let log = h.send("get_log", json!({}));
    let entry = &log.last().unwrap()["result"]["entries"][0];
    assert_eq!(entry["path"], json!([{"place": "Hub"}]));
    assert_eq!(note(entry), Some("worked inside"));
}
