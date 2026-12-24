//! A `load` with a parameter the net does not declare is refused,
//! `invalid_params`, naming it (PROTOCOL.md §6.2), as `set_param` refuses
//! one: a misspelling is told, where the net would run at its default. No
//! factory is called, nothing is told and the net loaded before stays.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use petritype::{Net, NetBuilder};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, ParamSpec, Params};
use serde_json::{Value, json};

fn lines(owner: &mut Owner, input: Input) -> Vec<Value> {
    let lines = owner.handle(input).into_iter();
    lines
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("JSON")),
            Outgoing::Exit => None,
        })
        .collect()
}

fn send(owner: &mut Owner, method: &str, params: Value) -> Vec<Value> {
    let request = Request {
        id: "1".into(),
        method: method.into(),
        params,
    };
    lines(owner, Input::Request(request))
}

/// `yard`, whose factory reads `speed`, 1 unless given, and counts its calls.
fn yard(calls: &Arc<AtomicU32>) -> Owner {
    let calls = Arc::clone(calls);
    let build = move |params: &Params| -> Result<Net, LoadError> {
        calls.fetch_add(1, Ordering::SeqCst);
        let mut b = NetBuilder::new();
        let speeds = b.place::<u64>("Speed");
        b.serializable(speeds);
        b.seed(speeds, [params["speed"].as_u64().expect("a number")]);
        Ok(b.build()?)
    };
    let entry = NetEntry::new("yard", build).param(ParamSpec::new("speed", "u64").default(1));
    Owner::new(vec![entry], Default::default(), Duration::from_secs(30))
}

#[test]
fn a_load_with_a_parameter_the_net_does_not_declare_is_refused_naming_it() {
    let calls = Arc::default();
    let mut owner = yard(&calls);
    let mut load =
        |params: Value| send(&mut owner, "load", json!({"net": "yard", "params": params}));
    for (params, said) in [
        (json!({"spped": 3}), "\"spped\""),
        (json!({"speed": 3, "spped": 3}), "\"spped\""),
        (
            json!({"size": 1, "spped": 3, "speed": 3}),
            "\"size\", \"spped\"",
        ),
        (json!({"spped": null}), "\"spped\""),
    ] {
        assert_eq!(
            load(params.clone()),
            [json!({"id": "1", "error": {
                "code": "invalid_params",
                "message": format!("net \"yard\" has no parameter {said}"),
            }})],
            "{params}: nothing is told beside it"
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0, "no net is built");

    let loaded = load(json!({"speed": 7}));
    assert_eq!(loaded.last().unwrap()["result"]["status"], "loaded");
    load(json!({"spped": 9}));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let state = send(&mut owner, "get_state", json!({}));
    let speed = &state[0]["result"]["marking"]["places"]["Speed"]["tokens"][0]["label"];
    assert_eq!(
        (speed, &state[0]["result"]["generation"]),
        (&json!("7"), &json!(1))
    );
}
