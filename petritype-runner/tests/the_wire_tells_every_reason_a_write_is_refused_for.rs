//! An `inject` or a press whose write is refused for several reasons answers
//! with the first one's code and tells the others in `data.also`, each its
//! code and its words, in the order of PROTOCOL.md §3, with each net named as
//! a request addresses it. `data` is absent where there is one reason. A
//! transition function's refused write fails its firing's try, which says
//! each reason in its words.
//!
//! The codes, and the words of each reason that follows another, are the
//! Python runner's for the same requests on the same nets, but for each
//! library's quotes and its words for a key and a type.

use std::time::Duration;

use petritype::control::Control;
use petritype::{Command, Lent, Net, NetBuilder, NetError, ReadArc, Stepping, TakeArc, Timing};
use petritype_runner::protocol::{ErrorCode, OtherReason, RefusedWrite, Request};
use petritype_runner::{Input, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

/// `Reference` is no port, keeps 1, holds 2 at most; `Read` reads its oldest
/// book, waiting for its launch.
fn library(name: &'static str) -> Net {
    let mut templates = petritype::Templates::new();
    templates.register(name, |_: &petritype::Params| {
        let mut b = NetBuilder::new();
        let reference = b.place::<String>("Reference");
        b.serializable(reference);
        b.capacity(reference, 2);
        b.minimum(reference, 1);
        b.seed(reference, ["atlas".to_owned()]);
        b.key(reference, "title", |book: &String| {
            assert!(book != "torn", "no title");
            book.clone()
        });
        let desk = b.place::<i64>("Desk");
        b.port(desk);
        b.seed(desk, [1, 2, 3, 4]);
        let door = b.place::<String>("Door");
        b.serializable(door);
        b.port(door);
        b.capacity(door, 1);
        b.transition(
            "Read",
            (
                ReadArc::new(reference).named("book"),
                TakeArc::new(desk).named("seat"),
            ),
            (),
            |_: &String, _: Lent<i64>| (),
        )
        .waits_for_launch()
        .auto_concurrency(4);
        b.serializable_param("lamps", 3_i64);
        b.control(Control::button("remove", "Remove", |_, net| {
            let reference = net.place_named("Reference").expect("declared");
            let (token, _) = net.tokens(reference).next().expect("a book");
            Ok(Some(Command::Remove {
                place: reference,
                token,
                net: None,
            }))
        }));
        b.control(Control::button("give", "Give", |_, net| {
            Ok(Some(Command::Extend {
                place: net.place_named("Reference").expect("declared"),
                tokens: vec![
                    Box::new(5_i64),
                    Box::new("torn".to_owned()),
                    Box::new("new".to_owned()),
                ],
                net: None,
            }))
        }));
        b.control(Control::button("lamps", "Lamps", |_, _| {
            Ok(Some(Command::set_param("lamps", "many")))
        }));
        b.build()
    });
    templates
        .build(name, &petritype::Params::new())
        .expect("a library")
}

/// `Visit` reads the library's token, waiting for its launch.
fn town() -> Net {
    let mut b = NetBuilder::new();
    let libraries = b.place_nested::<Net>("Libraries");
    b.stepping(libraries, Stepping::Passive);
    b.seed(libraries, [library("Library")]);
    let days = b.place::<i64>("Days");
    b.seed(days, [1, 2]);
    b.transition(
        "Visit",
        (
            ReadArc::new(libraries).named("library"),
            TakeArc::new(days).named("day"),
        ),
        (),
        |_: &Net, _: Lent<i64>| (),
    )
    .waits_for_launch()
    .auto_concurrency(2);
    b.build().expect("a town")
}

/// `Swap` brings a library with two firings reserved in for the one there.
fn exchange() -> Net {
    let mut b = NetBuilder::new();
    let libraries = b.place_nested::<Net>("Libraries");
    b.seed(libraries, [library("Library")]);
    b.control(Control::button("swap", "Swap", |_, net| {
        let mut busy = library("Branch");
        let read = busy.transition_named("Read").expect("declared");
        for _ in 0..2 {
            busy.fire(read).expect("enabled").expect("reserved");
        }
        let libraries = net.place_ref::<Net>("Libraries").expect("declared");
        Ok(Some(Command::set_tokens(libraries, [busy])))
    }));
    b.build().expect("an exchange")
}

/// `Donate` puts a book into `Returns`, a full place that is no port and
/// that no arc's reach names, of the library it took, and drops the refusal;
/// its second try does the same.
fn van() -> Net {
    let mut inner = NetBuilder::new();
    let returns = inner.place::<i64>("Returns");
    inner.capacity(returns, 1);
    inner.seed(returns, [1]);
    let inner = inner.build().expect("a library");
    let mut b = NetBuilder::new();
    let libraries = b.place_nested::<Net>("Libraries");
    b.stepping(libraries, Stepping::Passive);
    b.seed(libraries, [inner]);
    b.transition(
        "Donate",
        (TakeArc::new(libraries).named("library"),),
        (libraries.named("out").passing_on("library"),),
        |library: Lent<Net>| {
            let returns = library.place_ref::<i64>("Returns").expect("declared");
            drop(library.net().put(returns, 2));
            (library.pass_on(),)
        },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(Duration::ZERO));
    b.build().expect("a van")
}

struct H(Owner);

impl H {
    fn loaded(name: &'static str, net: fn() -> Net) -> H {
        let entry = NetEntry::new(name, move |_| Ok(net()));
        let mut h = H(Owner::new(
            vec![entry],
            Default::default(),
            Duration::from_secs(30),
        ));
        let answer = h.ask("load", json!({ "net": name }));
        assert!(answer.get("result").is_some(), "{answer}");
        h
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.lines(method, params)
            .into_iter()
            .find(|line: &Value| line.get("id").is_some())
            .expect("an answer")
    }

    /// Every line a request is met with.
    fn lines(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.0
            .handle(Input::Request(Request {
                id: "1".into(),
                method: method.into(),
                params,
            }))
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("a JSON line")),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn error(&mut self, method: &str, params: Value) -> Value {
        let answer = self.ask(method, params);
        assert!(answer.get("error").is_some(), "{answer}");
        answer["error"].clone()
    }

    fn fire(&mut self, transition: &str) {
        let answer = self.ask("fire", json!({ "transition": transition }));
        assert!(answer.get("result").is_some(), "{answer}");
    }
}

fn also(error: &Value) -> Vec<&str> {
    error["data"]["also"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|each| each["code"].as_str().expect("a code"))
        .collect()
}

fn message(value: &Value) -> &str {
    value["message"].as_str().expect("words")
}

#[test]
fn a_press_tells_the_minimum_and_the_firing_that_reads_the_token() {
    let mut h = H::loaded("library", || library("library"));
    h.fire("Read");
    let state = h.ask("get_state", json!({}));
    let token = &state["result"]["marking"]["places"]["Reference"]["tokens"][0]["id"];
    let token = token.as_str().expect("an id");
    let reads = format!("firing 1 of transition \"Read\" reads token {token}, until it lands");
    assert_eq!(
        h.error("press", json!({"control": "remove"})),
        json!({
            "code": "below_minimum",
            "message": format!(
                "place \"Reference\" keeps 1, and it would be left with 0 of the 1 present; also, \
                 {reads}"
            ),
            "data": {"also": [{"code": "tokens_being_read", "message": reads}]},
        })
    );
}

#[test]
fn one_reason_has_no_data_and_a_press_is_from_inside_the_net() {
    let mut h = H::loaded("library", || library("library"));
    let one = h.error("press", json!({"control": "remove"}));
    assert_eq!(one["code"], "below_minimum");
    assert!(one.get("data").is_none(), "{one}");
    let one = h.error("press", json!({"control": "lamps"}));
    assert_eq!(one["code"], "invalid_params");
    assert!(one.get("data").is_none(), "{one}");
    let given = h.error("press", json!({"control": "give"}));
    assert_eq!(given["code"], "invalid_token");
    assert_eq!(also(&given), ["invalid_token", "place_full"]);
    assert_eq!(
        message(&given["data"]["also"][0]),
        "place \"Reference\" refuses a token whose key \"title\" cannot be read: its key function \
         panicked: no title"
    );
}

#[test]
fn an_inject_at_a_place_that_is_no_port() {
    let mut h = H::loaded("library", || library("library"));
    let before = h.ask("get_state", json!({}))["result"]["marking"].clone();
    for (token, lead, others) in [
        (json!("new"), "encapsulated_net", &[][..]),
        (json!("torn"), "invalid_token", &["encapsulated_net"]),
        (json!(5), "invalid_token", &["encapsulated_net"]),
    ] {
        let error = h.error("inject", json!({"place": "Reference", "token": token}));
        assert_eq!(
            (error["code"].as_str(), also(&error)),
            (Some(lead), others.to_vec())
        );
        if !others.is_empty() {
            let words = message(&error["data"]["also"][0]);
            assert!(
                words.starts_with(
                    "net \"library\" is encapsulated and place \"Reference\" is not one of its \
                     ports, so from outside it is not written. To make it land, "
                ),
                "{words}"
            );
        }
    }
    let after = h.ask("get_state", json!({}))["result"]["marking"].clone();
    assert_eq!(before, after, "nothing changes");
}

#[test]
fn a_token_that_does_not_decode_at_a_place_that_is_full() {
    let mut h = H::loaded("library", || library("library"));
    h.ask("inject", json!({"place": "Door", "token": "one"}));
    let error = h.error("inject", json!({"place": "Door", "token": 5}));
    assert_eq!(error["code"], "invalid_token");
    assert_eq!(also(&error), ["place_full"]);
    assert!(message(&error).starts_with("place \"Door\": token does not parse as "));
    assert!(message(&error).ends_with(
        "; also, place \"Door\" has a capacity of 1 and holds 1, so it has room for 0 and not for 1"
    ));
}

/// Into a library a visitor holds, inside an encapsulated town, by a token
/// that decodes to none.
#[test]
fn each_reason_names_its_net_as_a_request_addresses_it() {
    let mut h = H::loaded("town", town);
    h.fire("Visit");
    h.fire("Visit");
    let state = h.ask("get_state", json!({}));
    let net = &state["result"]["marking"]["places"]["Libraries"]["tokens"][0]["nets"][0];
    for token in [json!(5), json!("torn")] {
        let error = h.error(
            "inject",
            json!({"place": "Reference", "token": token, "path": net["path"]}),
        );
        assert_eq!(error["code"], "invalid_token");
        assert_eq!(
            also(&error),
            [
                "encapsulated_net",
                "encapsulated_net",
                "held_by_firing",
                "held_by_firing"
            ]
        );
        let inner = format!(
            "net \"Library\" (nested_id {})",
            net["nested_id"].as_str().expect("an id")
        );
        let said: Vec<&str> = (0..4)
            .map(|at| message(&error["data"]["also"][at]))
            .collect();
        assert!(said[0].starts_with(&format!(
            "{inner} is encapsulated and place \"Reference\" is not one of its ports"
        )));
        assert!(said[1].starts_with(&format!(
            "{inner} is inside net \"town\", which is encapsulated, so from outside net \"town\" \
             nothing"
        )));
        assert_eq!(
            said[2..],
            [1, 2].map(|firing| format!(
                "firing {firing} of transition \"Visit\" of net \"town\" reads the token that \
                 carries the net, until it lands"
            ))
        );
        for each in said {
            assert!(message(&error).contains(each.trim_end_matches('.')));
        }
        assert!(!error.to_string().contains("NetId("), "{error}");
    }
}

#[test]
fn every_reason_is_told_in_the_data_and_three_of_a_kind_in_the_message() {
    let mut h = H::loaded("library", || library("library"));
    for _ in 0..4 {
        h.fire("Read");
    }
    let error = h.error("press", json!({"control": "remove"}));
    assert_eq!(error["code"], "below_minimum");
    assert_eq!(also(&error), ["tokens_being_read"; 4]);
    assert!(message(&error).contains("firing 3 of"));
    assert!(!message(&error).contains("firing 4 of"));
    assert!(message(&error).ends_with("until it lands, and 1 more"));
}

/// A press that brings in nets with firings is `carrier_busy`, each firing a
/// reason, its net, which is not loaded, named by its template.
#[test]
fn a_press_that_brings_in_a_net_with_a_firing_is_carrier_busy() {
    let mut h = H::loaded("exchange", exchange);
    let error = h.error("press", json!({"control": "swap"}));
    assert_eq!(error["code"], "carrier_busy");
    assert_eq!(also(&error), ["carrier_busy"]);
    assert_eq!(
        message(&error["data"]["also"][0]),
        "a token given carries net \"Branch\" (not loaded), and firing 2 of its transition \"Read\" \
         is reserved"
    );
}

/// A transition function's refused write is one failure of its try, its
/// words each reason's on `try_failed`, on `failed` and in the log, with no
/// field of its own.
#[test]
fn a_function_s_refused_write_is_told_whole_in_the_words_of_its_failure() {
    let mut h = H::loaded("van", van);
    let library = h.ask("get_state", json!({}))["result"]["marking"]["places"]["Libraries"]
        ["tokens"][0]["nets"][0]["nested_id"]
        .clone();
    let net = format!(
        "the net with nested_id {}",
        library.as_str().expect("an id")
    );
    let expected = format!(
        "cannot put a token into \"Returns\" from outside {net}, which is encapsulated: from \
         outside it, tokens are written only at its ports, and \"Returns\" is not one. Mark the \
         place as a port, start the net with the token in its definition, or declare the net \
         exposed; also, the arc that hands the transition function {net} does not name place \
         \"Returns\" in its reaching, and a transition function changes only the places its arc \
         reaches. Name it there, .reaching([\"Returns\"]), beside any place the arc names \
         already; also, place \"Returns\" has a capacity of 1 and holds 1, so it has room for 0 \
         and not for 1"
    );
    let mut lines = h.lines("fire", json!({"transition": "Donate", "wait": true}));
    lines.extend(h.lines("catch_up", json!({})));
    for method in ["try_failed", "failed"] {
        let told: Vec<_> = lines
            .iter()
            .filter(|line| line["method"] == method)
            .collect();
        assert_eq!(told.len(), 1, "{method}: {lines:#?}");
        assert_eq!(told[0]["params"]["error"], expected, "{method}");
        assert_eq!(told[0]["params"]["kind"], "transition_function");
        assert!(told[0]["params"].get("also").is_none());
    }
    let log = h.ask("get_log", json!({}));
    let entries = log["result"]["entries"].as_array().expect("entries");
    assert_eq!(entries.last().expect("one")["error"], expected);
}

#[test]
fn the_protocol_s_type_reads_the_data_and_a_code_it_does_not_know() {
    let data = json!({"also": [
        {"code": "place_full", "message": "full"},
        {"code": "of_a_later_version", "message": "?"},
    ]});
    let read: RefusedWrite = serde_json::from_value(data.clone()).expect("it reads");
    assert_eq!(
        read.also,
        [
            OtherReason {
                code: ErrorCode::PlaceFull,
                message: "full".into()
            },
            OtherReason {
                code: ErrorCode::Other("of_a_later_version".into()),
                message: "?".into()
            }
        ]
    );
    assert_eq!(serde_json::to_value(read).expect("it writes"), data);
}

/// The library's own refusal of the same press tells the same kinds.
#[test]
fn the_wire_tells_the_reasons_the_library_does() {
    let mut net = library("library");
    let read = net.transition_named("Read").expect("declared");
    net.fire(read).expect("enabled");
    let refused = net
        .press("remove", petritype::control::Value::None)
        .unwrap_err();
    assert!(matches!(
        refused,
        petritype::PressError::Write(NetError::BelowMinimum { ref also, .. })
            if matches!(also[..], [NetError::BeingRead { .. }])
    ));
}
