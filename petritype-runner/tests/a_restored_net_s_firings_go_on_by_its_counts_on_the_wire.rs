//! A net a factory restores from a save numbers its firings on the wire from
//! the highest number the save keeps, or, where it keeps none, from what its
//! counts record, and a `reset`, which builds it again, goes on
//! from the larger of the old net's number and the new one's
//! (`rules/from-outside.md` 12).

use std::time::Duration;

use petritype::{BuildError, Lent, Net, NetBuilder, Params, TakeArc, Templates};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

/// `Sell` sells a jar.
fn shop() -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let shelf = b.place::<i64>("Shelf");
    b.serializable(shelf);
    b.seed(shelf, [1, 2, 3]);
    b.transition(
        "Sell",
        (TakeArc::new(shelf).named("jar"),),
        (),
        |_: Lent<i64>| (),
    )
    .inline();
    b.build()
}

/// The numbers of the firings `method` launched.
fn launched(owner: &mut Owner, method: &str, params: Value) -> Vec<u64> {
    let request = Request {
        id: "1".into(),
        method: method.into(),
        params,
    };
    owner
        .handle(Input::Request(request))
        .into_iter()
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("a line")),
            Outgoing::Exit => None,
        })
        .inspect(|line: &Value| assert!(line.get("error").is_none(), "{line}"))
        .filter(|line| line["method"] == "launched")
        .map(|line| line["params"]["firing"].as_u64().expect("a number"))
        .collect()
}

#[test]
fn a_loaded_restored_net_and_a_reset_go_on_by_the_save() {
    for (highest, first) in [(None, 8), (Some(11), 12)] {
        let mut templates = Templates::new();
        templates.register("Shop", |_: &Params| shop());
        let built = templates.build("Shop", &Params::new()).expect("it builds");
        let mut saved = built.to_json().expect("it saves");
        saved["counts"] = json!({"Sell": {"landed": 6, "failed": 1}});
        let form = saved.as_object_mut().expect("an object");
        match highest {
            Some(highest) => form.insert("highest_firing".into(), json!(highest)),
            None => form.remove("highest_firing"),
        };
        let market = NetEntry::new("market", move |_| {
            Ok(templates.restore(saved.clone()).expect("it restores"))
        });
        let mut owner = Owner::new(vec![market], Default::default(), Duration::from_secs(30));
        let sell = json!({"transition": "Sell", "wait": true});
        launched(&mut owner, "load", json!({"net": "market"}));
        assert_eq!(launched(&mut owner, "fire", sell.clone()), [first]);
        launched(&mut owner, "reset", json!({}));
        assert_eq!(
            launched(&mut owner, "fire", sell),
            [first + 1],
            "the larger of the two"
        );
    }
}
