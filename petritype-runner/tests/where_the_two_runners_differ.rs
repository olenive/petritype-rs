//! What this runner does where the Python runner does otherwise, each a row
//! of `dev-docs/LIBRARY_DIFFERENCES.md` that no other test holds. A test
//! here says what is so, not what is right: change it with its row.

use std::time::Duration;

use petritype::{Net, NetBuilder};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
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

fn owner_of(build: impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static) -> Owner {
    let entry = NetEntry::new("yard", build);
    Owner::new(vec![entry], Default::default(), Duration::from_secs(30))
}

/// `load` with a parameter the net does not declare loads it all the same,
/// where `set_param` with one is `invalid_params`.
#[test]
fn a_load_takes_a_parameter_the_net_does_not_declare() {
    let mut owner = owner_of(|_| Ok(NetBuilder::new().build()?));
    let loaded = send(
        &mut owner,
        "load",
        json!({"net": "yard", "params": {"spped": 3}}),
    );
    let answer = loaded.last().expect("an answer");
    assert_eq!(answer["result"]["status"], "loaded", "{answer}");
    let set = send(
        &mut owner,
        "set_param",
        json!({"param": "spped", "value": 3}),
    );
    assert_eq!(set[0]["error"]["code"], "invalid_params");
}
