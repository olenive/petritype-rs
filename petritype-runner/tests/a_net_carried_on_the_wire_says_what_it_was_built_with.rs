//! On the wire the saved form of a net a token carries, and of a subnet in
//! one, gives what the net was built with, `built_with`, where a parameter
//! was changed since: `get_token` writes it, and an `inject` of that form
//! gives a net of the same shape and values.

use std::time::Duration;

use petritype::{BuildError, Lent, Net, NetBuilder, Params, Stepping, TakeArc, Templates};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

/// `pumps`, 2, and a transition for each.
fn rack(params: &Params) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let water = b.place::<i64>("Water");
    b.serializable(water);
    let pumps = params.get("pumps").and_then(Value::as_u64).unwrap_or(2);
    b.param("pumps", pumps);
    for number in 1..=pumps {
        let input = (TakeArc::new(water).named("n"),);
        b.transition(format!("Pump {number}"), input, (), |_: Lent<i64>| {});
    }
    b.build()
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Rack", rack);
    let racks = templates.clone();
    // A trailer holds a rack, whose `pumps` it sets once it is built.
    templates.register("Trailer", move |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let mut rack = racks.build("Rack", &Params::new()).expect("a rack");
        rack.set_param("pumps", 3_u64).expect("a parameter");
        b.subnet_place("Rack", rack);
        b.build()
    });
    templates
}

fn yard() -> Result<Net, BuildError> {
    let templates = templates();
    let mut b = NetBuilder::new();
    b.exposed();
    b.templates(&templates);
    let bays = b.place_nested::<Net>("Bays");
    b.serializable(bays);
    b.stepping(bays, Stepping::Passive);
    let mut rack = templates.build("Rack", &Params::new()).expect("a rack");
    rack.set_param("pumps", 3_u64).expect("a parameter");
    let trailer = templates.build("Trailer", &Params::new());
    b.seed(bays, [rack, trailer.expect("a trailer")]);
    b.build()
}

struct Wire(Owner);

impl Wire {
    fn ask(&mut self, method: &str, params: Value) -> Value {
        let request = Request {
            id: "1".into(),
            method: method.into(),
            params,
        };
        let told = self.0.handle(Input::Request(request));
        let answer = told.into_iter().rev().find_map(|outgoing| match outgoing {
            Outgoing::Line(line) => {
                let line: Value = serde_json::from_str(&line).expect("a JSON line");
                line.get("id").is_some().then_some(line)
            }
            Outgoing::Exit => None,
        });
        answer.expect("an answer")
    }

    fn form(&mut self, token: &str) -> Value {
        let answer = self.ask("get_token", json!({"id": token}));
        answer["result"]["value"].clone()
    }
}

fn pumps(form: &Value) -> [Value; 3] {
    ["params", "built_with", "switched_on"].map(|key| form[key].clone())
}

#[test]
fn an_inject_of_what_get_token_wrote_gives_the_same_net() {
    let entry = NetEntry::new("yard", |_: &Params| Ok(yard()?));
    let mut wire = Wire(Owner::new(
        vec![entry],
        Default::default(),
        Duration::from_secs(30),
    ));
    assert_eq!(
        wire.ask("load", json!({"net": "yard"}))["result"]["status"],
        "loaded"
    );
    let two_say_three = [
        json!({"pumps": 3}),
        json!({"pumps": 2}),
        json!({"Pump 1": true, "Pump 2": true}),
    ];
    let rack = wire.form("0");
    assert_eq!(pumps(&rack), two_say_three);
    let trailer = wire.form("1");
    assert_eq!(pumps(&trailer["marking"]["Rack"][0]), two_say_three);
    assert_eq!(
        trailer.get("built_with"),
        None,
        "nothing of its own changed"
    );
    for form in [rack, trailer] {
        let answer = wire.ask("inject", json!({"place": "Bays", "token": form}));
        let token = answer["result"]["id"].as_str();
        let token = token.unwrap_or_else(|| panic!("{answer}")).to_owned();
        assert_eq!(wire.form(&token), form);
    }

    let mut form = wire.form("0");
    form["built_with"] = json!({"hoses": 1});
    let answer = wire.ask("inject", json!({"place": "Bays", "token": form}));
    assert_eq!(answer["error"]["code"], "invalid_token", "{answer}");
    let message = answer["error"]["message"].as_str().expect("words");
    let reasons = "template \"Rack\": in \"built_with\": the net declares no parameter \"hoses\"; \
                   also, in \"built_with\": the saved net gives no parameter \"pumps\"";
    assert!(message.ends_with(reasons), "{message}");
}

/// `get_token` shows a net that no template built in its saved form, which
/// names none; an `inject` of it is refused, since nothing could build it.
#[test]
fn a_net_no_template_built_is_shown_without_a_name_and_is_not_injected() {
    let entry = NetEntry::new("shed", |params: &Params| {
        let mut b = NetBuilder::new();
        b.exposed();
        let bays = b.place_nested::<Net>("Bays");
        b.serializable(bays);
        b.stepping(bays, Stepping::Passive);
        b.seed(bays, [rack(params)?]);
        Ok(b.build()?)
    });
    let mut wire = Wire(Owner::new(
        vec![entry],
        Default::default(),
        Duration::from_secs(30),
    ));
    wire.ask("load", json!({"net": "shed"}));
    let answer = wire.ask("get_token", json!({"id": "0"}));
    assert_eq!(answer["result"]["kind"], "json", "{answer}");
    let form = answer["result"]["value"].clone();
    assert_eq!(
        form,
        json!({
            "marking": {"Water": []}, "params": {"pumps": 2},
            "switched_on": {"Pump 1": true, "Pump 2": true}, "stepping": {}, "counts": {},
            "highest_firing": 0,
        })
    );
    let answer = wire.ask("inject", json!({"place": "Bays", "token": form}));
    assert_eq!(answer["error"]["code"], "invalid_token", "{answer}");
    let message = answer["error"]["message"].as_str().expect("words");
    let why = "a saved net names the template that rebuilds it, and this one names none: build \
               the net and load the saved form into it";
    assert!(message.ends_with(why), "{message}");
}
