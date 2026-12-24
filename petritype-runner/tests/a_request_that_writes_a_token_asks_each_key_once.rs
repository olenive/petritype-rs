//! A request that brings a token into a place asks each key of that token
//! once, whether it is carried out or refused: an `inject` into the loaded
//! net, at a port, or into a net inside, and a `press` whose control writes.
//! A `load` and a `reset` ask each key of the tokens the net starts with
//! once.
//!
//! Each key function records its key's name and the token it is handed,
//! `size 3`; the weight of a token of 14 panics.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::control::Control;
use petritype::{Command, Net, NetBuilder, PlaceRef};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

/// What the key functions were asked, in order.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn note(&self, key: &str, token: i64) {
        self.0.lock().unwrap().push(format!("{key} {token}"));
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }

    fn keyed(&self, b: &mut NetBuilder, place: PlaceRef<i64>) {
        let asked = self.clone();
        b.key(place, "size", move |token: &i64| {
            asked.note("size", *token);
            *token
        });
        let asked = self.clone();
        b.key(place, "weight", move |token: &i64| {
            asked.note("weight", *token);
            assert!(*token != 14, "no scales");
            0.5
        });
    }
}

/// Both keys of each token, asked once each, token by token.
fn once(tokens: &[i64]) -> Vec<String> {
    tokens
        .iter()
        .flat_map(|token| [format!("size {token}"), format!("weight {token}")])
        .collect()
}

/// A `Shelf` with room for 3, which holds 1; `Store`, which is no port of
/// it; and controls that add to the shelf and set it.
fn shop(asked: &Asked) -> Net {
    let mut b = NetBuilder::new();
    let shelf = b.place::<i64>("Shelf");
    let store = b.place::<i64>("Store");
    b.port(shelf);
    b.capacity(shelf, 3);
    for place in [shelf, store] {
        b.serializable(place);
        asked.keyed(&mut b, place);
    }
    b.seed(shelf, [1]);
    b.control(Control::inject("add", "Add", shelf, |_, _| 3));
    b.control(Control::button("set", "Set", move |_, _| {
        Ok(Some(Command::set_tokens(shelf, [4, 5])))
    }));
    let mut net = b.build().expect("a shop");
    net.check_kept_answers(false);
    net
}

/// The shop loaded, and a street around another as its subnet `Corner`.
fn owner(asked: &Asked) -> Owner {
    let (one, other) = (asked.clone(), asked.clone());
    let nets = vec![
        NetEntry::new("shop", move |_| Ok(shop(&one))),
        NetEntry::new("street", move |_| {
            let mut b = NetBuilder::new();
            b.exposed();
            b.subnet_place("Corner", shop(&other));
            let mut net = b.build()?;
            net.check_kept_answers(false);
            Ok(net)
        }),
    ];
    Owner::new(nets, Default::default(), Duration::from_secs(30))
}

/// The answer to `method` of `params`.
fn ask(owner: &mut Owner, method: &str, params: Value) -> Value {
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
            _ => None,
        })
        .find(|line: &Value| line.get("id").is_some())
        .expect("an answer")
}

fn code(answer: &Value) -> Option<&str> {
    answer["error"]["code"].as_str()
}

#[test]
fn a_write_of_the_loaded_net_asks_each_key_once() {
    let asked = Asked::default();
    let mut owner = owner(&asked);
    ask(&mut owner, "load", json!({"net": "shop"}));
    assert_eq!(asked.take(), once(&[1]), "a load");
    for (method, params, refused, tokens) in [
        (
            "inject",
            json!({"place": "Shelf", "token": 2}),
            None,
            &[2][..],
        ),
        ("press", json!({"control": "add"}), None, &[3]),
        (
            "inject",
            json!({"place": "Shelf", "token": 6}),
            Some("place_full"),
            &[6],
        ),
        ("press", json!({"control": "add"}), Some("place_full"), &[3]),
        (
            "inject",
            json!({"place": "Store", "token": 6}),
            Some("encapsulated_net"),
            &[6],
        ),
        (
            "inject",
            json!({"place": "Shelf", "token": 14}),
            Some("invalid_token"),
            &[14],
        ),
        ("press", json!({"control": "set"}), None, &[4, 5]),
        ("reset", json!({}), None, &[1]),
    ] {
        let case = format!("{method} {params}");
        let answer = ask(&mut owner, method, params);
        assert_eq!(code(&answer), refused, "{case}: {answer}");
        assert_eq!(asked.take(), once(tokens), "{case}");
    }
}

#[test]
fn a_write_of_a_net_inside_asks_each_key_once() {
    let asked = Asked::default();
    let mut owner = owner(&asked);
    ask(&mut owner, "load", json!({"net": "street"}));
    assert_eq!(asked.take(), once(&[1]), "a load");
    let path = json!([{"place": "Corner"}]);
    for (params, refused, token) in [
        (json!({"place": "Shelf", "token": 2, "path": path}), None, 2),
        (
            json!({"place": "Store", "token": 3, "path": path}),
            Some("encapsulated_net"),
            3,
        ),
        // At the port, of the street, which takes tokens at its own ports
        // or, exposed, at any place.
        (
            json!({"place": "Corner", "port": "Shelf", "token": 4}),
            None,
            4,
        ),
        (
            json!({"place": "Corner", "port": "Shelf", "token": 5}),
            Some("place_full"),
            5,
        ),
        (
            json!({"place": "Shelf", "token": 6, "path": path}),
            Some("place_full"),
            6,
        ),
    ] {
        let case = params.to_string();
        let answer = ask(&mut owner, "inject", params);
        assert_eq!(code(&answer), refused, "{case}: {answer}");
        assert_eq!(asked.take(), once(&[token]), "{case}");
    }
}
