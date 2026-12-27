//! What every reader does with a field it does not know, and with an
//! optional field left out (PROTOCOL.md §2): it reads the
//! message as if the unknown field were absent, so that a version can grow
//! without a bump, and it reads a missing optional field as absent.
//!
//! The messages are those a runner writes for a small net: `describe`,
//! `get_state` with its topology, and the notifications of a firing.

use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, TakeArc};
use petritype_runner::protocol::{
    Describe, DistinctResult, Firings, InnerNet, NetDescription, Notification, PlaceTokens,
    Pressed, QueryResult, Request, Response, State, SubnetEntry, TokenValue, Topology, Transition,
    TransitionDetail,
};
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, ParamSpec, Params};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::gate;

use gate::{Wakes, settle};

/// `Inbox -Double-> Out`, one token in `Inbox`.
fn doubler(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.serializable(inbox);
    b.serializable(out);
    b.port(inbox);
    b.seed(inbox, [21]);
    b.transition(
        "Double",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        |n: Lent<u32>| (*n * 2,),
    );
    Ok(b.build()?)
}

/// An owner over `doubler`, and the returns of its functions.
struct Runner {
    owner: Owner,
    wakes: Wakes,
}

fn new_owner() -> Runner {
    let nets = vec![
        NetEntry::new("doubler", doubler)
            .description("doubles")
            .param(ParamSpec::new("size", "u32").default(2)),
    ];
    let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
    let wakes = Wakes::of(&mut owner);
    Runner { owner, wakes }
}

/// The lines the owner writes for `request`, and those of each transition
/// function's return while a firing is in flight.
fn lines(runner: &mut Runner, request: Value) -> Vec<Value> {
    let request = Request::parse(&request.to_string()).expect("a request");
    settle(
        &mut runner.owner,
        &runner.wakes,
        Input::Request(request),
        true,
    )
    .into_iter()
    .filter_map(|outgoing| match outgoing {
        Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
        Outgoing::Exit => None,
    })
    .collect()
}

/// The last line `request` is answered with: its response.
fn answer(runner: &mut Runner, request: Value) -> Value {
    lines(runner, request).pop().expect("a response")
}

/// `value` with the field `"unheard_of"` added to the object at `path`, a
/// list of keys and indexes from the top.
fn with_unknown(value: &Value, path: &[Value]) -> Value {
    let mut grown = value.clone();
    let mut object = &mut grown;
    for step in path {
        object = match step {
            Value::String(key) => &mut object[key.as_str()],
            Value::Number(index) => &mut object[index.as_u64().unwrap() as usize],
            _ => unreachable!("a key or an index"),
        };
    }
    object
        .as_object_mut()
        .unwrap_or_else(|| panic!("an object at {path:?} in {value}"))
        .insert("unheard_of".into(), json!({"a": [1, 2]}));
    grown
}

/// Reads `value` as `T`, and again with an unknown field at each of
/// `paths`: the same each time.
fn ignores_unknown<T: DeserializeOwned + PartialEq + std::fmt::Debug>(
    value: &Value,
    paths: &[&[Value]],
) {
    let read: T = serde_json::from_value(value.clone()).expect("the message as written");
    for path in paths {
        let grown: T = serde_json::from_value(with_unknown(value, path))
            .unwrap_or_else(|error| panic!("an unknown field at {path:?} refused: {error}"));
        assert_eq!(grown, read, "an unknown field at {path:?}");
    }
}

/// A request, a state with its topology, a notification and an answer,
/// each with a field the reader does not know, are read as if it were
/// absent; so is a request whose `params` hold one, which the runner
/// answers as it answers the request without it.
#[test]
fn every_reader_ignores_a_field_it_does_not_know() {
    // A request.
    let request = json!({"id": "1", "method": "get_state", "params": {"token_limit": 5}});
    let plain = Request::parse(&request.to_string()).unwrap();
    for path in [&[][..], &[json!("params")][..]] {
        let grown = Request::parse(&with_unknown(&request, path).to_string()).unwrap();
        let mut without = grown.clone();
        without.params.as_object_mut().unwrap().remove("unheard_of");
        assert_eq!(
            without, plain,
            "a request with an unknown field at {path:?}"
        );
    }

    let mut owner = new_owner();
    let mut twin = new_owner();
    // An answer: `describe`.
    let describe = answer(
        &mut owner,
        json!({"id": "1", "method": "describe", "params": {}}),
    );
    ignores_unknown::<Response>(&describe, &[&[]]);
    ignores_unknown::<Describe>(
        &describe["result"],
        &[
            &[],
            &[json!("nets"), json!(0)],
            &[json!("nets"), json!(0), json!("params"), json!(0)],
        ],
    );

    // The runner answers a request with an unknown field in its params as
    // it answers the request without one.
    let load = json!({"id": "2", "method": "load", "params": {"net": "doubler", "threads": 4}});
    assert_eq!(
        lines(&mut owner, with_unknown(&load, &[json!("params")])),
        lines(&mut twin, load),
    );

    // A state, with its topology.
    let state = answer(
        &mut owner,
        json!({"id": "3", "method": "get_state", "params": {}}),
    )["result"]
        .clone();
    ignores_unknown::<State>(
        &state,
        &[
            &[],
            &[json!("topology")],
            &[json!("topology"), json!("places"), json!(0)],
            &[json!("topology"), json!("transitions"), json!(0)],
            &[
                json!("topology"),
                json!("transitions"),
                json!(0),
                json!("detail"),
            ],
            &[json!("topology"), json!("arcs"), json!(0)],
            &[json!("marking")],
            &[json!("marking"), json!("places"), json!("Inbox")],
            &[
                json!("marking"),
                json!("places"),
                json!("Inbox"),
                json!("tokens"),
                json!(0),
            ],
            &[json!("progress")],
            &[json!("transitions"), json!("Double")],
            &[json!("transitions"), json!("Double"), json!("counts")],
        ],
    );
    ignores_unknown::<Topology>(&state["topology"], &[&[]]);

    // The notifications of a firing.
    let fired = lines(
        &mut owner,
        json!({"id": "4", "method": "fire", "params": {"wait": true}}),
    );
    let notifications: Vec<&Value> = fired
        .iter()
        .filter(|line| line.get("id").is_none())
        .collect();
    assert!(notifications.len() >= 3, "{fired:?}");
    for notification in notifications {
        ignores_unknown::<Notification>(notification, &[&[], &[json!("params")]]);
    }
}

/// These fields the contract marks optional are read as absent when left
/// out: a described net's `mode`, a transition's `detail` and the
/// `params` in it, as a Python runner's topology, whose `detail` holds
/// others, sends them.
#[test]
fn a_reader_takes_a_missing_mode_detail_or_detail_params_as_absent() {
    let net: NetDescription =
        serde_json::from_value(json!({"name": "doubler", "params": []})).unwrap();
    assert_eq!(net.mode, None, "a hosting hint left out");
    let written = serde_json::to_value(&net).unwrap();
    assert_eq!(
        written,
        json!({"name": "doubler", "params": []}),
        "and not written"
    );

    let transition = json!({"name": "Sort", "runs": "thread", "waits_for_launch": false,
        "real_time_limit": 300.0, "auto_concurrency": 1, "per_thread": 1, "priority": 0.0,
        "tries": 1, "switched_off_when_failed": false});
    for (detail, told) in [
        (None, None),
        (
            Some(json!({"signature": "(parcel: Parcel) -> Sorted"})),
            Some(TransitionDetail::default()),
        ),
    ] {
        let mut transition = transition.clone();
        if let Some(detail) = detail {
            transition["detail"] = detail;
        }
        let read: Transition = serde_json::from_value(transition.clone())
            .unwrap_or_else(|error| panic!("{transition}: {error}"));
        assert_eq!(read.detail, told, "{transition}");
    }
}

/// Reads `value`, whole, as `T` and writes it back the same, and refuses it
/// where it leaves out one of `fields`, which the protocol always sends,
/// naming the field.
fn needs<T: DeserializeOwned + serde::Serialize>(value: Value, fields: &[&str]) {
    let read: T = serde_json::from_value(value.clone())
        .unwrap_or_else(|error| panic!("{value}, whole, refused: {error}"));
    assert_eq!(serde_json::to_value(&read).unwrap(), value);
    for field in fields {
        let mut without = value.clone();
        without.as_object_mut().unwrap().remove(*field).unwrap();
        let refused = serde_json::from_value::<T>(without)
            .err()
            .unwrap_or_else(|| panic!("{value} is read without {field:?}"));
        assert!(
            refused
                .to_string()
                .contains(&format!("missing field `{field}`")),
            "{refused}"
        );
    }
}

/// An answer always says whether the net runs and how often that has
/// changed, and the stamp of the net it is about, and an entry of `nets` and
/// a `subnet` the stamp of the net they name (PROTOCOL.md §4, §6, §12.2,
/// §12.7), so a reader refuses one that does not.
#[test]
fn a_reader_refuses_an_answer_without_running_or_a_stamp() {
    let fields = ["marking_stamp", "running", "running_stamp"];
    needs::<PlaceTokens>(
        json!({"place": "Inbox", "marking_stamp": 3, "running": true, "running_stamp": 1,
               "count": 0, "offset": 0, "limit": 200, "tokens": [], "has_more": false}),
        &fields,
    );
    needs::<TokenValue>(
        json!({"id": "1", "place": "Inbox", "type_name": "u32", "kind": "json", "value": 21,
               "marking_stamp": 3, "running": true, "running_stamp": 1}),
        &fields,
    );
    needs::<QueryResult>(
        json!({"marking_stamp": 3, "running": true, "running_stamp": 1, "count": 0,
               "matches": []}),
        &fields,
    );
    needs::<DistinctResult>(
        json!({"marking_stamp": 3, "running": true, "running_stamp": 1, "key": "size",
               "values": []}),
        &fields,
    );
    needs::<Pressed>(
        json!({"status": "pressed", "marking_stamp": 3, "running": true, "running_stamp": 1}),
        &fields,
    );
    needs::<Firings>(
        json!({"firings": [], "marking_stamp": 3, "running": true, "running_stamp": 1}),
        &fields,
    );
    needs::<InnerNet>(
        json!({"name": "bin", "nested_id": "3", "path": [{"place": "Lot", "token": "0", "net": "bin"}],
               "marking_stamp": 3, "count": 0}),
        &fields[..1],
    );
    needs::<SubnetEntry>(
        json!({"nested_id": "3", "path": [{"place": "Level"}], "marking_stamp": 3, "count": 0}),
        &fields[..1],
    );
}
