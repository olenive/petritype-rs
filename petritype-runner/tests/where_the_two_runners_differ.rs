//! What this runner does where the Python runner does otherwise, each a row
//! of `dev-docs/LIBRARY_DIFFERENCES.md` that no other test holds. A test
//! here says what is so, not what is right: change it with its row.

use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, NetError, PassOn, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes};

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

/// The `error` of a `function_returned` that is a write refused once the
/// function was abandoned spells the library's id of the net. PROTOCOL.md
/// §3 and §7.1 have it named as a request addresses it, by its nested id.
#[test]
fn a_write_refused_once_abandoned_is_told_with_the_library_s_id_of_its_net() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut owner = owner_of(move |_| {
        let mut b = NetBuilder::new();
        let bays = b.place::<u32>("Bays");
        b.port(bays);
        let shed = b.build()?;
        let mut b = NetBuilder::new();
        let sheds = b.place_nested::<Net>("Sheds");
        b.seed(sheds, [shed]);
        let held = held.clone();
        b.transition(
            "Park",
            (TakeArc::new(sheds).reaching(["Bays"]).named("shed"),),
            (sheds.named("out").passing_on("shed"),),
            move |shed: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                held.pass();
                let bays = shed.net().place_ref::<u32>("Bays").expect("a port");
                shed.net().put(bays, 1)?;
                Ok((shed.pass_on(),))
            },
        );
        Ok(b.build()?)
    });
    let wakes = Wakes::of(&mut owner);
    send(&mut owner, "load", json!({"net": "yard"}));
    send(&mut owner, "fire", json!({}));
    gate.arrivals(1);
    let cancelled = send(&mut owner, "reset", json!({}));
    assert!(
        cancelled
            .iter()
            .any(|line| line["params"]["abandoned"] == json!(true))
    );
    gate.open();
    wakes.take(1);
    let returned = lines(&mut owner, Input::Returned);
    let told = returned
        .iter()
        .find(|line| line["method"] == "function_returned")
        .unwrap_or_else(|| panic!("{returned:#?}"));
    let error = told["params"]["error"].as_str().expect("its error");
    assert!(error.contains("of net \"NetId("), "{error}");
}
