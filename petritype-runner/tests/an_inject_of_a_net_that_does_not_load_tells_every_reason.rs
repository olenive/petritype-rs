//! An `inject` of a token that carries a net whose saved form does not load
//! is one `invalid_token` whose message tells every reason the net does not
//! load (PROTOCOL.md §12.5), in the order of §3: what is given, at every
//! depth, then the capacities; and the names that are not there and what
//! the net leaves out, told alone. The reasons and their order are the Python runner's for the same
//! requests on the same conformance nets, `kiln` and `harbour`.

use std::time::Duration;

use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

#[path = "../examples/parcel_runner/nets.rs"]
#[allow(
    dead_code,
    reason = "the conformance nets, of which this uses the two that carry nets with a capacity and \
              with a subnet"
)]
mod nets;

/// Why the net `token` does not load, a text for each reason, as an
/// `inject` of it at `place` is refused: a place of nets that is no port, of
/// the net `name`, the one net `registry` carries.
fn inject(registry: Vec<NetEntry>, name: &str, place: &str, token: Value) -> Vec<String> {
    let mut owner = Owner::new(registry, Default::default(), Duration::from_secs(30));
    let mut ask = |method: &str, params: Value| -> Vec<Value> {
        let request = Request {
            id: "1".into(),
            method: method.into(),
            params,
        };
        owner
            .handle(Input::Request(request))
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("a JSON line")),
                Outgoing::Exit => None,
            })
            .collect()
    };
    let loaded = ask("load", json!({ "net": name }));
    assert_eq!(
        loaded.last().expect("an answer")["result"]["status"],
        "loaded"
    );
    let answer = ask("inject", json!({"place": place, "token": token}));
    let [answer] = &answer[..] else {
        panic!("a refusal changes nothing and tells nothing: {answer:?}");
    };
    let error = &answer["error"];
    assert_eq!(error["code"], "invalid_token", "{answer}");
    // The net's reasons are one reason of the write's; the other is that the
    // place is no port.
    let also = error["data"]["also"].as_array().expect("the other reason");
    assert_eq!(also.len(), 1, "{answer}");
    assert_eq!(also[0]["code"], "encapsulated_net");
    let message = error["message"].as_str().expect("words");
    let message = message
        .strip_suffix(also[0]["message"].as_str().expect("words"))
        .and_then(|message| message.strip_suffix("; also, "))
        .expect("told last");
    let lead = format!("place {place:?}: token does not parse as petritype::net::Net: template ");
    message
        .strip_prefix(&lead)
        .unwrap_or_else(|| panic!("{message}"))
        .split("; also, ")
        .map(str::to_owned)
        .collect()
}

fn crate_of_pots(token: Value) -> Vec<String> {
    inject(nets::kiln_registry(), "kiln", "Crates", token)
}

fn ship(token: Value) -> Vec<String> {
    inject(nets::harbour_registry(), "harbour", "Quay", token)
}

/// What the form leaves out is told alone too, after the names that are not
/// there, at every depth.
#[test]
fn what_the_net_leaves_out_is_told_alone() {
    assert_eq!(
        crate_of_pots(json!({"template": "crate", "marking": {"Slots": [7]}})),
        ["\"crate\": the saved net leaves out \"params\", \"switched_on\", \"stepping\""]
    );
    assert_eq!(
        ship(json!({"template": "Ship", "params": {}, "switched_on": {}, "stepping": {}})),
        [
            "\"Ship\": the saved net leaves out \"marking\"",
            "the saved net gives no switch for transition \"Stow\"",
            "the saved net gives no stepping rule for place \"Hold\"",
            "the saved net gives no entry for subnet place \"Hold\"",
        ]
    );
    assert_eq!(
        ship(json!({
            "template": "Ship",
            "marking": {"Deck": [1], "Attic": [], "Hold": [{"switched_on": {"Settle": 1}}]},
            "params": {}, "switched_on": {"Stow": true}, "stepping": {"Hold": "inner_first"},
        })),
        [
            "\"Ship\": no place named \"Attic\"",
            "in subnet place \"Hold\": the saved net leaves out \"template\", \"marking\", \
             \"params\", \"stepping\"",
        ]
    );
}

/// `reasons` each begin as `expected` says.
fn assert_begin(reasons: &[String], expected: &[&str]) {
    assert_eq!(reasons.len(), expected.len(), "{reasons:#?}");
    for (reason, expected) in reasons.iter().zip(expected) {
        assert!(reason.starts_with(expected), "{reason:?}: {expected:?}");
    }
}

#[test]
fn each_token_that_does_not_decode_and_then_the_capacity() {
    let pot = |id: &str| json!({ "id": id });
    assert_begin(
        &crate_of_pots(json!({
            "template": "crate",
            "marking": {"Slots": [pot("a"), {"id": 7}, pot("b"), "x"]},
            "params": {}, "switched_on": {}, "stepping": {},
            "counts": [],
        })),
        &[
            "\"crate\": place \"Slots\": token does not parse as ",
            "place \"Slots\": token does not parse as ",
            "counts must be an object of transition name to ",
            "place \"Slots\" has a capacity of 2 and holds 0, so it has room for 2 and not for 4",
        ],
    );
}

#[test]
fn a_subnet_s_reasons_each_in_its_turn() {
    assert_begin(
        &ship(json!({
            "template": "Ship",
            "marking": {"Deck": [1], "Hold": [{
                "template": "Hold",
                "marking": {"Hatch": [2], "Bay": 3},
                "params": {},
                "switched_on": {"Settle": "no"},
                "stepping": {},
                "counts": {"Settle": {"landed": -1, "failed": 0}},
            }]},
            "params": {},
            "switched_on": {"Stow": 1},
            "stepping": {"Hold": "sideways"},
            "counts": {"Stow": 1},
        })),
        &[
            "\"Ship\": place \"Deck\": token does not parse as ",
            "in subnet place \"Hold\": place \"Hatch\": token does not parse as ",
            "in subnet place \"Hold\": the tokens of \"Bay\" must be a list, not a number",
            "switched_on must be an object of transition name to boolean, not 1 for \"Stow\"",
            "stepping must be an object of place name to \"inner_first\", \"take_turns\", \
             \"outer_first\" or \"passive\", not \"sideways\" for \"Hold\"",
            "counts must be an object of transition name to ",
            "in subnet place \"Hold\": switched_on must be ",
            "in subnet place \"Hold\": counts must be ",
        ],
    );
}

#[test]
fn the_names_that_are_not_there_are_told_alone() {
    assert_eq!(
        crate_of_pots(json!({
            "template": "crate",
            "marking": {"Slots": [7, 7, 7], "Loft": [], "Attic": []},
            "params": {"heat": 1}, "switched_on": {"Fly": 1}, "swiched_on": {},
            "stepping": {"Slots": "passive"},
        })),
        [
            "\"crate\": a saved net has no key \"swiched_on\"",
            "the net declares no parameter \"heat\"",
            "no transition named \"Fly\"",
            "the net has no stepping rule for place \"Slots\"",
            "no place named \"Attic\"",
            "no place named \"Loft\"",
        ]
    );
    assert_eq!(
        ship(json!({
            "template": "Ship",
            "marking": {"Deck": [1], "Attic": [], "Hold": [{
                "template": "Ship", "marking": {"Roof": []}, "params": {}, "switched_on": {},
                "stepping": {}, "lamps": 1,
            }]},
            "params": {}, "switched_on": {"Stow": true}, "stepping": {"Hold": "inner_first"},
        })),
        [
            "\"Ship\": in subnet place \"Hold\": the saved net is a \"Ship\", this net a \"Hold\"",
            "no place named \"Attic\"",
            "in subnet place \"Hold\": a saved net has no key \"lamps\"",
        ]
    );
}
