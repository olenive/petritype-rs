//! A JSON command whose token does not decode tells the other reasons it is
//! refused for (`rules/from-outside.md` 2), as a command of tokens of another
//! type does: each other token that does not decode, then what the net
//! refuses the rest for, in the order of every write. So a program that
//! writes by JSON does not meet one after another.
#![cfg(feature = "serde")]

use std::error::Error;
use std::sync::{Arc, Mutex};

use petritype::{
    Command, CommandError, EncapsulatedRefusal, JsonCommand, Lent, Net, NetBuilder, NetError,
    ReadArc, TakeArc, TokenId,
};
use serde_json::{Value, json};

/// A reason by its kind, as its variant names it.
fn kind(reason: &CommandError) -> &'static str {
    match reason {
        CommandError::InvalidToken { .. } => "InvalidToken",
        CommandError::Net(reason) => match reason {
            NetError::KeyRefused { .. } => "KeyRefused",
            NetError::EncapsulatedNet {
                why: EncapsulatedRefusal::NotAPort,
                ..
            } => "NotAPort",
            NetError::EncapsulatedNet {
                why: EncapsulatedRefusal::Around { .. },
                ..
            } => "Around",
            NetError::NoSuchToken { .. } => "NoSuchToken",
            NetError::PlaceFull { .. } => "PlaceFull",
            NetError::BelowMinimum { .. } => "BelowMinimum",
            NetError::BeingRead { .. } => "BeingRead",
            other => panic!("no reason here: {other}"),
        },
        other => panic!("no reason of a write: {other}"),
    }
}

fn kinds(refused: &CommandError) -> Vec<&'static str> {
    let CommandError::InvalidToken { also, .. } = refused else {
        panic!("a token that does not decode leads: {refused}");
    };
    assert!(also.iter().all(|each| match each {
        CommandError::InvalidToken { also, .. } => also.is_empty(),
        _ => true,
    }));
    std::iter::once(refused).chain(&**also).map(kind).collect()
}

/// What the key function was asked, in order.
type Asked = Arc<Mutex<Vec<i64>>>;

/// `Shelf` is no port, keeps 1, holds 3 at most, has a key, which no jar
/// below 0 has, and starts with 7 and 8. `Weigh`, reserved, reads its
/// oldest jar.
fn shop() -> (Net, Asked) {
    let asked = Asked::default();
    let keep = Arc::clone(&asked);
    let mut b = NetBuilder::new();
    let shelf = b.place::<i64>("Shelf");
    b.serializable(shelf);
    b.capacity(shelf, 3);
    b.minimum(shelf, 1);
    b.seed(shelf, [7, 8]);
    b.key(shelf, "label", move |jar: &i64| {
        keep.lock().unwrap().push(*jar);
        if *jar < 0 { f64::NAN } else { *jar as f64 }
    });
    let turns = b.place::<i64>("Turns");
    b.seed(turns, [1]);
    b.transition(
        "Weigh",
        (
            ReadArc::new(shelf).named("jar"),
            TakeArc::new(turns).named("turn"),
        ),
        (),
        |_: &i64, _: Lent<i64>| (),
    )
    .waits_for_launch();
    let mut net = b.build().expect("a shop");
    net.check_kept_answers(false);
    let weigh = net.transition_named("Weigh").expect("declared");
    net.fire(weigh).expect("enabled").expect("reserved");
    asked.lock().unwrap().clear();
    (net, asked)
}

fn on_the_shelf(net: &Net) -> Vec<TokenId> {
    let shelf = net.place_named("Shelf").expect("declared");
    net.tokens(shelf).map(|(token, _)| token).collect()
}

fn extend(tokens: &[Value]) -> JsonCommand {
    JsonCommand::Extend {
        place: "Shelf".into(),
        tokens: tokens.to_vec(),
    }
}

#[test]
fn every_reason_is_told_in_its_order_and_nothing_changes() {
    let (net, _) = shop();
    let oldest = on_the_shelf(&net)[0];
    let replace = |token| JsonCommand::Replace {
        place: "Shelf".into(),
        token,
        value: json!("x"),
    };
    let set = |tokens: &[Value]| JsonCommand::SetTokens {
        place: "Shelf".into(),
        tokens: tokens.to_vec(),
    };
    let cases: [(JsonCommand, &[&str]); 5] = [
        (
            extend(&[json!("x"), json!(-1), json!(true), json!(1)]),
            &[
                "InvalidToken",
                "InvalidToken",
                "KeyRefused",
                "NotAPort",
                "PlaceFull",
            ],
        ),
        (extend(&[json!("x")]), &["InvalidToken", "NotAPort"]),
        (
            set(&[json!(1), json!(2), json!(3), json!("x")]),
            &["InvalidToken", "NotAPort", "PlaceFull", "BeingRead"],
        ),
        (replace(oldest), &["InvalidToken", "NotAPort", "BeingRead"]),
        (
            replace(TokenId::new(99)),
            &["InvalidToken", "NotAPort", "NoSuchToken"],
        ),
    ];
    for (command, expected) in cases {
        let (mut net, asked) = shop();
        let before = (on_the_shelf(&net), net.state_counter());
        let given = match &command {
            JsonCommand::Extend { tokens, .. } | JsonCommand::SetTokens { tokens, .. } => {
                tokens.iter().filter_map(Value::as_i64).collect()
            }
            _ => Vec::new(),
        };
        let case = format!("{command:?}");
        asked.lock().unwrap().clear();
        let refused = net.apply_json(command).expect_err("it does not decode");
        assert_eq!(kinds(&refused), expected, "{case}: {refused}");
        assert_eq!(*asked.lock().unwrap(), given, "{case}: each key once");
        assert!(refused.source().is_some(), "what serde said of the first");
        let after = (on_the_shelf(&net), net.state_counter());
        assert_eq!(after, before, "{case}");
    }
}

/// A net in a token is refused for the encapsulated net around too.
#[test]
fn a_net_a_scope_lends_tells_the_encapsulated_nets_around() {
    let mut b = NetBuilder::new();
    let shops = b.place_nested::<Net>("Shops");
    b.stepping(shops, petritype::Stepping::Passive);
    let mut inner = NetBuilder::new();
    let shelf = inner.place::<i64>("Shelf");
    inner.serializable(shelf);
    b.seed(shops, [inner.build().expect("a shop")]);
    let mut street = b.build().expect("a street");
    let (token, _) = street.tokens(shops.id()).next().expect("a shop");
    let refused = street
        .nested_scope(shops.id(), token, |nets| {
            nets[0].1.apply_json(extend(&[json!("x"), json!("y")]))
        })
        .expect("no firing holds it")
        .expect_err("it does not decode");
    assert_eq!(
        kinds(&refused),
        ["InvalidToken", "InvalidToken", "NotAPort", "Around"]
    );
}

/// Decoding alone judges no place, which may stand otherwise once the
/// command is applied: it tells each token that does not decode.
#[test]
fn decoding_alone_tells_each_token_that_does_not_decode() {
    let (net, asked) = shop();
    let refused = Command::from_json(&net, extend(&[json!("x"), json!(-1), json!([])]));
    let refused = refused.expect_err("two do not decode");
    assert_eq!(kinds(&refused), ["InvalidToken", "InvalidToken"]);
    assert!(asked.lock().unwrap().is_empty());
}

/// What is named does not exist, or no token could be read there: told
/// alone.
#[test]
fn a_place_that_decodes_nothing_is_told_alone() {
    let (mut net, _) = shop();
    for (place, serializable) in [("Attic", true), ("Turns", false)] {
        let refused = net.apply_json(JsonCommand::Extend {
            place: place.into(),
            tokens: vec![json!("x")],
        });
        match refused {
            Err(CommandError::NoSuchPlaceName { .. }) => assert!(serializable),
            Err(CommandError::NotSerializable { .. }) => assert!(!serializable),
            other => panic!("told alone: {other:?}"),
        }
    }
}

/// The words are the first token's, then each other reason's without the act
/// refused, of one kind the first three and how many more, with the net
/// named as the caller asks.
#[test]
fn the_words_say_each_reason() {
    let (mut net, _) = shop();
    let id = net.id();
    let five: Vec<Value> = ["a", "b", "c", "d", "e"].map(Value::from).into();
    let refused = net.apply_json(extend(&five)).expect_err("none decodes");
    let one = |text: &str, id: &str| {
        format!(
            "place \"Shelf\"{id}: token does not parse as i64: invalid type: string {text:?}, \
             expected i64"
        )
    };
    let said = |place: &str, net: &str| {
        format!(
            "{}; also, {}; also, {}, and 2 more; also, {net} is encapsulated and place \"Shelf\" is \
             not one of its ports, so from outside it is not written. To make it land, start the \
             net with the token in its definition, mark the place as a port, or declare the net \
             exposed; also, place \"Shelf\"{place} has a capacity of 3 and holds 2, so it has room \
             for 1 and not for 5",
            one("a", place),
            one("b", place),
            one("c", place)
        )
    };
    let own = format!("net \"{id:?}\"");
    assert_eq!(refused.to_string(), said(" (PlaceId(0))", &own));
    assert_eq!(refused.message_naming(None, None), said("", &own));
    let shop = Some(("the shop", "the shop"));
    assert_eq!(refused.message_naming(shop, None), said("", "the shop"));

    let one_alone = Command::from_json(&net, extend(&five[..1])).expect_err("it does not decode");
    assert_eq!(one_alone.to_string(), one("a", " (PlaceId(0))"));
    assert_eq!(one_alone.message_naming(shop, None), one("a", ""));
}

/// A transition function that fails with such an error has it told with no
/// id of the library's, in every reason.
#[test]
fn a_firing_that_fails_with_one_says_each_reason_by_names() {
    let mut b = NetBuilder::new();
    let starts = b.place::<i64>("Starts");
    b.seed(starts, [1]);
    b.transition(
        "Stock",
        (TakeArc::new(starts).named("start"),),
        (),
        |_: Lent<i64>| -> Result<(), CommandError> {
            let (mut shop, _) = shop();
            shop.apply_json(extend(&[json!("x"), json!("y")])).map(drop)
        },
    )
    .inline();
    let mut net = b.build().expect("it builds");
    net.record_events(true);
    net.fire(None).expect("it fires");
    let failed: Vec<String> = net
        .drain_events_naming(|_| "the shop".into())
        .into_iter()
        .filter_map(|event| match event {
            petritype::Event::Failed { error, .. } => Some(error),
            _ => None,
        })
        .collect();
    let [said] = &failed[..] else {
        panic!("one failure: {failed:?}");
    };
    assert_eq!(said.matches("; also, ").count(), 3, "{said}");
    assert!(said.contains("; also, the shop is encapsulated"), "{said}");
    assert!(!said.contains("Id("), "{said}");
}
