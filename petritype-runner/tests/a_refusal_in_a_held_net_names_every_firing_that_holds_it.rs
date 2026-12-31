//! A `launch` or a `cancel` refused in a net that several firings hold names
//! each of them by its id and transition, in the order holders are listed: the
//! first to begin first; at one moment, the firing of the net nearer the
//! loaded net; then by id (PROTOCOL.md §12.3). An `inject` tells each as a
//! reason of its own, in the same order, and says the first three. What the
//! net waits for names the first of them (§5).

use std::time::Duration;

use petritype::{Net, NetBuilder, ReadArc, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

/// As they are begun, which is not as they are declared.
const BEGIN: [&str; 4] = ["Peek", "Taste", "Pour", "Sniff"];

/// Declares `name`, which reads `place` and waits for its launch.
fn reads(b: &mut NetBuilder, name: &str, place: petritype::PlaceRef<u32>) {
    b.transition(name, (ReadArc::new(place).named("keg"),), (), |_: &u32| ())
        .waits_for_launch()
        .inline();
}

/// A cellar: the port `Keg`, the port `Vat` of an amount, and `Leak`, never fired; with `deep`, a cellar
/// of its own at `Crypt`, whose keg `Listen` reads.
fn cellar(deep: bool) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let keg = b.place::<u32>("Keg");
    b.port(keg);
    b.serializable(keg);
    b.seed(keg, [9]);
    let vat = b.quantitative_place::<i64>("Vat");
    b.port(vat);
    let dregs = b.place::<u32>("Dregs");
    b.transition(
        "Leak",
        (TakeArc::new(dregs).named("dregs"),),
        (),
        |_: petritype::Lent<u32>| (),
    )
    .waits_for_launch()
    .inline();
    if deep {
        let crypt = b.subnet_place("Crypt", cellar(false));
        let keg = b.port_of::<u32>(crypt, "Keg");
        reads(&mut b, "Listen", keg);
    }
    b.build().expect("a cellar")
}

/// A tavern whose transitions `names` each read the keg of its `Cellar`.
fn tavern(deep: bool, names: &[&str]) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let inside = b.subnet_place("Cellar", cellar(deep));
    let keg = b.port_of::<u32>(inside, "Keg");
    for name in names {
        reads(&mut b, name, keg);
    }
    let mut net = b.build().expect("a tavern");
    net.had_its_turn();
    net
}

/// `Spot`, which holds a tavern, and `Look` and `Stare`, which read it.
fn yard() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let spot = b.place_nested::<Net>("Spot");
    b.seed(spot, [tavern(false, &["Peek", "Pour"])]);
    for name in ["Look", "Stare"] {
        b.transition(name, (ReadArc::new(spot).named("net"),), (), |_: &Net| ())
            .waits_for_launch()
            .inline();
    }
    b.build().expect("a yard")
}

struct H(Owner);

impl H {
    /// `net` loaded on a simulated clock that stands still.
    fn new(net: &'static str) -> H {
        let entries = vec![
            NetEntry::new("tavern", |_| {
                Ok(tavern(false, &["Pour", "Peek", "Sniff", "Taste"]))
            }),
            NetEntry::new("deep", |_| Ok(tavern(true, &["Pour", "Taste"]))),
            NetEntry::new("yard", |_| Ok(yard())),
        ];
        let mut h = H(Owner::new(
            entries,
            Default::default(),
            Duration::from_secs(30),
        ));
        h.result(
            "load",
            json!({"net": net, "clock": {"kind": "simulated", "start": "2026-12-12T09:00:00.000Z"}}),
        );
        h
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        let request = Request {
            id: "1".into(),
            method: method.into(),
            params,
        };
        self.0
            .handle(Input::Request(request))
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("a JSON line")),
                Outgoing::Exit => None,
            })
            .find(|line: &Value| line.get("id").is_some())
            .expect("an answer")
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let answer = self.ask(method, params);
        assert!(answer.get("result").is_some(), "{method}: {answer}");
        answer["result"].clone()
    }

    fn fire(&mut self, name: &str) {
        self.result("fire", json!({"transition": name}));
    }

    /// The error of `method`, sent to the net at `path`, with that net as a
    /// refusal names it.
    fn refused(&mut self, method: &str, mut params: Value, path: &Value) -> (Value, String) {
        let state = self.result("get_state", json!({"path": path}));
        let id = state["nested_id"].as_str().expect("a nested id").to_owned();
        params["path"] = path.clone();
        let error = self.ask(method, params)["error"].clone();
        (error, format!("the net with nested_id {id}"))
    }

    /// The message of a `launch` and of a `cancel` of `Leak` in the net at
    /// `path`, the same but for the act, after `is refused: `.
    fn launch_refused(&mut self, path: &Value) -> String {
        let [launch, cancel] =
            [("launch", "a launch"), ("cancel", "a cancel")].map(|(method, act)| {
                let (error, net) = self.refused(method, json!({"transition": "Leak"}), path);
                assert_eq!(error["code"], "held_by_firing", "{error}");
                assert!(error.get("data").is_none(), "{error}");
                let message = error["message"].as_str().expect("a message");
                let act = format!("{act} into {net} is refused: ");
                let why = message.strip_prefix(&act);
                why.unwrap_or_else(|| panic!("{act}: {message}")).to_owned()
            });
        assert_eq!(launch, cancel);
        launch
    }

    /// The messages of the reasons after the first that an `inject` tells.
    fn inject_also(&mut self, params: Value, path: &Value) -> (String, Vec<String>) {
        let (error, _) = self.refused("inject", params, path);
        assert_eq!(error["code"], "held_by_firing", "{error}");
        let message = error["message"].as_str().expect("a message").to_owned();
        let also = error["data"]["also"].as_array().expect("other reasons");
        let also = also.iter().map(|each| {
            assert_eq!(each["code"], "held_by_firing", "{error}");
            each["message"].as_str().expect("a message").to_owned()
        });
        (message, also.collect())
    }
}

/// How `firing` of `name`, reserved, holds the subnet of `place`, which the
/// net asked about is `inside`, or is.
fn at_port(firing: u64, name: &str, place: &str, inside: bool) -> String {
    let inside = if inside { ", which it is inside," } else { "" };
    format!(
        "the subnet of place {place:?}{inside} is held still while firing {firing} of transition \
         {name:?}, which has an arc on one of its ports, is reserved"
    )
}

fn joined(reasons: &[String]) -> String {
    reasons.join("; also, ")
}

const ENDED: &str = "; the change can be made once those firings have ended";

#[test]
fn a_launch_and_a_cancel_name_every_firing_at_a_port_the_first_to_begin_first() {
    let mut h = H::new("tavern");
    let path = json!([{"place": "Cellar"}]);
    h.fire("Peek");
    let only = at_port(1, "Peek", "Cellar", false);
    assert_eq!(
        h.launch_refused(&path),
        format!("{only}; the change can be made once that firing has ended")
    );
    for name in &BEGIN[1..] {
        h.fire(name);
    }
    let each: Vec<String> = (1..)
        .zip(BEGIN)
        .map(|(firing, name)| at_port(firing, name, "Cellar", false))
        .collect();
    assert_eq!(h.launch_refused(&path), format!("{}{ENDED}", joined(&each)));

    // An inject says the first three, and tells every one.
    let (message, also) = h.inject_also(json!({"place": "Keg", "token": 1}), &path);
    assert_eq!(also, each[1..]);
    assert!(
        message.ends_with(&format!("; also, {}, and 1 more", joined(&each[1..3]))),
        "{message}"
    );
}

/// `Listen` of the cellar holds the crypt, and firings of the tavern hold the
/// cellar around it: the first to begin is told first, and where all began at
/// one moment, those of the net nearer the loaded one.
#[test]
fn firings_at_the_ports_of_two_nets_are_told_in_the_one_order_of_holders() {
    for apart in [false, true] {
        let mut h = H::new("deep");
        // The turn is the cellar's.
        h.result("fire", json!({}));
        if apart {
            h.result("advance", json!({"by": 1}));
        }
        h.fire("Taste");
        h.fire("Pour");
        let order = |inside: bool| {
            let listen = at_port(1, "Listen", "Crypt", false);
            let around = [(1, "Taste"), (2, "Pour")]
                .map(|(firing, name)| at_port(firing, name, "Cellar", inside));
            let [taste, pour] = around;
            match apart {
                true => [listen, taste, pour],
                false => [taste, pour, listen],
            }
        };
        let cellar = json!([{"place": "Cellar"}]);
        let crypt = json!([{"place": "Cellar"}, {"place": "Crypt"}]);
        let told = format!("{}{ENDED}", joined(&order(true)));
        assert_eq!(h.launch_refused(&crypt), told, "apart: {apart}");

        let (message, also) = h.inject_also(json!({"place": "Keg", "token": 1}), &crypt);
        assert_eq!(also, order(true)[1..], "apart: {apart}");
        assert!(message.contains(&order(true)[0]), "{message}");

        // At the crypt's port by the pair, on the cellar, which is held too.
        for pair in [
            json!({"place": "Crypt", "port": "Keg", "token": 1}),
            json!({"place": "Crypt", "port": "Vat", "amount": 1}),
        ] {
            let (message, also) = h.inject_also(pair, &cellar);
            assert_eq!(also, order(false)[1..], "apart: {apart}");
            assert!(message.contains(&order(false)[0]), "{message}");
        }
    }
}

/// The cellar stands in a tavern that a token carries: the yard's firings read
/// the token, and the tavern's read the keg.
#[test]
fn a_net_held_by_its_token_and_at_a_port_names_the_firings_of_both() {
    let mut h = H::new("yard");
    // The tavern's own turns, the yard's two switched off.
    for name in ["Look", "Stare"] {
        h.result("switch_off", json!({"transition": name}));
    }
    h.result("fire", json!({}));
    h.result("fire", json!({}));
    for name in ["Look", "Stare"] {
        h.result("switch_on", json!({"transition": name}));
    }
    let state = h.result("get_state", json!({}));
    let token = state["marking"]["places"]["Spot"]["tokens"][0]["id"].clone();
    let path = json!([{"place": "Spot", "token": token, "net": ""}, {"place": "Cellar"}]);
    let ports = joined(&[
        at_port(1, "Peek", "Cellar", false),
        at_port(2, "Pour", "Cellar", false),
    ]);
    assert_eq!(h.launch_refused(&path), format!("{ports}{ENDED}"));
    h.fire("Look");
    let ended = "; the change can be made once each firing that holds it has ended";
    assert_eq!(
        h.launch_refused(&path),
        format!("firing 1 of \"Look\" holds it; also, {ports}{ended}")
    );
    h.fire("Stare");
    assert_eq!(
        h.launch_refused(&path),
        format!("firing 1 of \"Look\" and firing 2 of \"Stare\" hold it; also, {ports}{ended}")
    );

    // An inject at the cellar's port by the pair, on the tavern that is held.
    let pair = json!({"place": "Cellar", "port": "Keg", "token": 1});
    let (message, also) = h.inject_also(pair, &json!([path[0]]));
    assert!(
        message.contains("firing 1 of \"Look\" holds it"),
        "{message}"
    );
    assert_eq!(also.len(), 3, "{also:?}");
    assert!(
        also[0].contains("firing 2 of transition \"Stare\""),
        "{also:?}"
    );
    assert_eq!(joined(&also[1..]), ports);
}

/// `Pour` is declared before `Taste`, and `Taste` took hold first. `Listen`, of
/// the cellar, is enabled.
#[test]
fn what_the_held_net_waits_for_names_the_firing_that_took_hold_first() {
    let mut h = H::new("deep");
    h.fire("Taste");
    h.fire("Pour");
    for (id, name) in (1..).zip(["Taste", "Pour"]) {
        let state = h.result("get_state", json!({"path": [{"place": "Cellar"}]}));
        let waiting = &state["waiting"];
        assert_eq!(waiting["kind"], "held", "{waiting}");
        assert_eq!(waiting["holder"]["firing"], id, "{waiting}");
        assert_eq!(waiting["holder"]["transition"], name, "{waiting}");
        h.result("cancel", json!({"transition": name}));
    }
}
