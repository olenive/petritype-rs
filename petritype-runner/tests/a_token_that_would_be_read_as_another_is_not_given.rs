//! A token whose JSON would be read back as another is shown as text on the wire
//! (`rules/from-outside.md` 10; PROTOCOL.md §6.4): `get_token` gives no `value`
//! and a `query` no `json`.

use std::time::Duration;

use petritype::NetBuilder;
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// An order, or a refund, whose JSON an order takes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Slip {
    Order { id: u32 },
    Refund { id: u32, why: String },
}

fn answer(owner: &mut Owner, method: &str, params: Value) -> Value {
    let request = Request {
        id: "q".to_owned(),
        method: method.to_owned(),
        params,
    };
    let lines = owner.handle(Input::Request(request)).into_iter();
    let mut answers = lines.filter_map(|line| match line {
        Outgoing::Line(line) => Some(serde_json::from_str::<Value>(&line).unwrap()),
        Outgoing::Exit => None,
    });
    let answer = answers.find(|line| line["id"] == "q").expect("answered");
    assert!(answer["error"].is_null(), "{answer}");
    answer["result"].clone()
}

#[test]
fn a_look_at_it_and_a_query_give_no_json() {
    let entry = NetEntry::new("till", |_: &Params| {
        let mut b = NetBuilder::new();
        let till = b.place::<Slip>("Till");
        b.serializable(till);
        let why = "torn".to_owned();
        b.seed(till, [Slip::Order { id: 1 }, Slip::Refund { id: 2, why }]);
        Ok(b.build()?)
    });
    let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
    answer(&mut owner, "load", json!({"net": "till", "threads": 1}));
    let mut look = |id| answer(&mut owner, "get_token", json!({"id": id}));
    let order = look("0");
    assert_eq!(
        (&order["kind"], &order["value"]),
        (&json!("json"), &json!({"id": 1}))
    );
    let refund = look("1");
    assert_eq!(refund["kind"], "text", "{refund}");
    assert!(refund.get("value").is_none(), "{refund}");
    assert!(
        refund["text"].as_str().unwrap().contains("torn"),
        "{refund}"
    );

    let found = answer(&mut owner, "query", json!({}));
    let found = found["matches"].as_array().expect("a list");
    assert_eq!(found.len(), 2);
    assert_eq!(found[0]["json"], json!({"id": 1}));
    assert!(found[1].get("json").is_none(), "{found:?}");
}
