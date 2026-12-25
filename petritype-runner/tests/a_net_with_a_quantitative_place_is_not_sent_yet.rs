//! The protocol carries no quantitative place yet: a `load` or a `reset` of a
//! net that holds one, itself, in a subnet or in a net a token carries, is
//! refused, `load_failed`, and a net that arrives with one while the
//! runner's net runs, or that a host serves, is refused as it is read.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Host, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

fn send(owner: &mut Owner, method: &str, params: Value) -> Vec<Value> {
    let request = Request {
        id: "1".into(),
        method: method.into(),
        params,
    };
    let lines = owner.handle(Input::Request(request)).into_iter();
    lines
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("JSON")),
            Outgoing::Exit => None,
        })
        .collect()
}

/// The code and the message of the one error among `lines`.
fn error(lines: Vec<Value>) -> (String, String) {
    let errors: Vec<_> = lines.iter().filter_map(|line| line.get("error")).collect();
    let [error] = errors[..] else {
        panic!("one error: {lines:?}");
    };
    let said = |key: &str| error[key].as_str().expect("words").to_owned();
    (said("code"), said("message"))
}

fn words(places: &str) -> String {
    format!(
        "sending over the wire is not built yet for a net with a quantitative place, whose number \
         would be left out: this one has {places}"
    )
}

fn cellar() -> Net {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place("Keg");
    b.seed_amount(keg, 1.5);
    b.quantitative_place::<i64>("Till");
    b.build().expect("a cellar")
}

fn tavern() -> Net {
    let mut b = NetBuilder::new();
    b.subnet_place("Cellar", cellar());
    b.build().expect("a tavern")
}

fn carrier() -> Net {
    let mut b = NetBuilder::new();
    let cellars = b.place_nested::<Net>("Cellars");
    b.seed(cellars, [cellar()]);
    b.build().expect("a carrier")
}

fn owner(build: impl Fn() -> Net + Send + Sync + 'static) -> Owner {
    let entry = NetEntry::new("net", move |_: &Params| Ok::<_, LoadError>(build()));
    Owner::new(vec![entry], Default::default(), Duration::from_secs(30))
}

const OWN: &str = "\"Keg\", \"Till\"";
const INSIDE: &str = "\"Keg\" of subnet place \"Cellar\", \"Till\" of subnet place \"Cellar\"";

#[test]
fn a_load_is_refused_wherever_the_place_is() {
    type Build = fn() -> Net;
    let nets: [(Build, &str); 3] = [(cellar, OWN), (tavern, INSIDE), (carrier, OWN)];
    for (build, places) in nets {
        let refused = send(&mut owner(build), "load", json!({"net": "net"}));
        assert_eq!(error(refused), ("load_failed".to_owned(), words(places)));
    }
}

#[test]
fn a_reset_that_builds_one_is_refused_and_the_net_loaded_stays() {
    let built = AtomicBool::new(false);
    let mut owner = owner(move || {
        if built.swap(true, Ordering::SeqCst) {
            return cellar();
        }
        let mut b = NetBuilder::new();
        b.place::<String>("Orders");
        b.build().expect("a net of tokens")
    });
    send(&mut owner, "load", json!({"net": "net"}));
    let refused = error(send(&mut owner, "reset", json!({})));
    assert_eq!(refused, ("load_failed".to_owned(), words(OWN)));
    let state = send(&mut owner, "get_state", json!({}));
    assert!(
        state[0]["result"]["marking"]["places"]["Orders"].is_object(),
        "{state:?}"
    );
}

#[test]
fn a_net_that_arrives_as_the_runner_s_net_runs_is_refused_as_it_is_read() {
    let mut owner = owner(|| {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        b.seed(orders, ["dig".to_owned()]);
        let cellars = b.place_nested::<Net>("Cellars");
        b.transition(
            "Dig",
            (TakeArc::new(orders).named("order"),),
            (cellars.named("cellar"),),
            |_: Lent<String>| (cellar(),),
        )
        .inline();
        b.build().expect("a street")
    });
    send(&mut owner, "load", json!({"net": "net"}));
    assert!(
        send(&mut owner, "get_state", json!({}))[0]
            .get("result")
            .is_some()
    );
    send(&mut owner, "fire", json!({"transition": "Dig"}));
    let refused = error(send(&mut owner, "get_state", json!({})));
    assert_eq!(refused, ("internal".to_owned(), words(OWN)));
}

#[test]
fn a_net_a_host_serves_is_refused_as_it_is_read() {
    let mut host = Host::new("cellar", cellar());
    let asked = json!({"id": "1", "method": "get_state", "params": {}}).to_string();
    let answered = host.request(&asked);
    let lines = answered
        .iter()
        .map(|line| serde_json::from_str(line).expect("JSON"));
    let refused = error(lines.collect());
    assert_eq!(refused, ("internal".to_owned(), words(OWN)));
}
