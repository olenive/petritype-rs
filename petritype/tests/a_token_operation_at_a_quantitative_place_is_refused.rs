//! A call that names a place by its id or by a string, and puts, takes,
//! lists or moves tokens there, is refused at a quantitative place with
//! `NetError::QuantitativePlace`, naming the place, and changes nothing. A
//! typed call takes a `PlaceRef`, which a `QuantityRef` is not, so it does
//! not compile (`tests/ui/fail_token_operation_on_quantitative_place.rs`).

use petritype::control::Control;
use petritype::{
    Command, CommandError, Filter, Net, NetBuilder, NetError, PlaceId, PressError, QuantityRef,
    Query, TokenId,
};

struct Tavern {
    net: Net,
    till: QuantityRef<i64>,
    orders: PlaceId,
    /// The place this net has for the port `Keg` of its subnet `Cellar`.
    keg: PlaceId,
}

fn tavern() -> Tavern {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place("Keg");
    b.seed_amount(keg, 1.5);
    b.port(keg);
    let cellar = b.build().expect("a cellar");

    let mut b = NetBuilder::new();
    let till = b.quantitative_place("Till");
    b.seed_amount(till, 20);
    b.port(till);
    let orders = b.place::<String>("Orders");
    b.key(orders, "name", |order: &String| order.clone());
    b.seed(orders, ["ale".to_owned()]);
    b.port(orders);
    b.subnet_place("Cellar", cellar);
    b.control(Control::button("Pay", "Pay", move |_, _| {
        Ok(Some(extend(till.id())))
    }));
    let mut net = b.build().expect("a tavern");
    net.record_events(true);
    let (keg, _) = net
        .places()
        .find(|(_, info)| info.name == "Keg")
        .expect("the port");
    Tavern {
        net,
        till,
        orders: orders.id(),
        keg,
    }
}

fn extend(place: PlaceId) -> Command {
    Command::Extend {
        place,
        tokens: vec![Box::new(3_i64)],
        net: None,
    }
}

/// What a refused call may not change.
fn stands(tavern: &mut Tavern) -> impl PartialEq + std::fmt::Debug + use<> {
    let net = &mut tavern.net;
    let told: Vec<_> = net.drain_events().collect();
    (
        net.any_level(tavern.till.id()),
        net.any_level(tavern.keg),
        net.count(tavern.orders),
        net.state_counter(),
        told,
    )
}

const RULE: &str = "is a quantitative place, which holds a number and no tokens";

/// `refused` is told alone, naming the place as a reader outside the process
/// is told it.
fn assert_refused(refused: &NetError, act: &str, port: bool) {
    let NetError::QuantitativePlace { name, subnet, .. } = refused else {
        panic!("another refusal: {refused}");
    };
    let place = if port {
        assert_eq!((&**name, subnet.as_deref()), ("Keg", Some("Cellar")));
        "port \"Keg\" of subnet place \"Cellar\""
    } else {
        assert_eq!((&**name, subnet.as_deref()), ("Till", None));
        "place \"Till\""
    };
    assert_eq!(
        refused.message_naming(None, None),
        format!("{act} {place} is refused: {place} {RULE}")
    );
    assert_eq!(refused.reasons().count(), 1);
}

type Call = fn(&mut Net, PlaceId) -> Result<(), NetError>;

const TOKEN: TokenId = TokenId::new(1);

const CALLS: [(&str, Call); 12] = [
    ("a removal from", |net, place| net.remove(place, TOKEN)),
    ("an Extend at", |net, place| {
        net.apply(extend(place)).map(drop).map_err(core)
    }),
    ("an Extend at", |net, place| {
        let tokens = Vec::new();
        let command = Command::Extend {
            place,
            tokens,
            net: None,
        };
        net.apply(command).map(drop).map_err(core)
    }),
    ("a SetTokens at", |net, place| {
        let command = Command::SetTokens {
            place,
            tokens: Vec::new(),
            net: Some(net.id()),
        };
        net.apply(command).map(drop).map_err(core)
    }),
    ("a Remove at", |net, place| {
        let command = Command::Remove {
            place,
            token: TOKEN,
            net: None,
        };
        net.apply(command).map(drop).map_err(core)
    }),
    ("a Replace at", |net, place| {
        let command = Command::Replace {
            place,
            token: TOKEN,
            value: Box::new(3_i64),
            net: None,
        };
        net.apply(command).map(drop).map_err(core)
    }),
    ("asking for the tokens of", |net, place| {
        net.query(&naming(net, place)).map(drop)
    }),
    ("asking for the tokens of", |net, place| {
        net.query_ids(&naming(net, place)).map(drop)
    }),
    ("asking for the tokens of", |net, place| {
        net.check_query(&naming(net, place).with_filter(Filter::equal("name", "ale")))
    }),
    ("asking for the tokens of", |net, place| {
        net.matches(&naming(net, place), place, TOKEN).map(drop)
    }),
    ("asking for the tokens of", |net, place| {
        net.first_match(place, &Filter::equal("name", "ale"))
            .map(drop)
    }),
    ("an Extend at", |net, place| {
        let refused = net.reasons_against_extend(place, None, &[]);
        Err(refused.into_iter().next().expect("a reason"))
    }),
];

/// A query of the tokens' own place and of `place`.
fn naming(net: &Net, place: PlaceId) -> Query {
    let orders = net.place_named("Orders").expect("a place of tokens");
    Query::new().in_places([orders, place])
}

fn core(refused: CommandError) -> NetError {
    match refused {
        CommandError::Net(refused) => refused,
        other => panic!("another refusal: {other}"),
    }
}

#[test]
fn a_call_that_names_one_by_its_id_is_refused() {
    let mut tavern = tavern();
    let before = stands(&mut tavern);
    for (act, call) in CALLS {
        for (place, port) in [(tavern.till.id(), false), (tavern.keg, true)] {
            let refused = call(&mut tavern.net, place).expect_err(act);
            assert_refused(&refused, act, port);
            assert_eq!(stands(&mut tavern), before, "{act}");
        }
    }
}

#[test]
fn its_words_name_the_place_by_its_id_too() {
    let mut tavern = tavern();
    let till = tavern.till.id();
    let refused = tavern.net.remove(till, TOKEN).expect_err("no tokens");
    assert_eq!(
        refused.to_string(),
        format!("a removal from place \"Till\" ({till:?}) is refused: place \"Till\" {RULE}")
    );
}

#[test]
fn a_control_s_command_is_refused() {
    let mut tavern = tavern();
    let before = stands(&mut tavern);
    let pressed = tavern.net.press("Pay", petritype::control::Value::None);
    let Err(PressError::Write(refused)) = pressed else {
        panic!("not refused as a write: {pressed:?}");
    };
    assert_refused(&refused, "an Extend at", false);
    assert_eq!(stands(&mut tavern), before);
}

#[test]
fn what_names_no_place_passes_it_by() {
    let Tavern { net, orders, .. } = tavern();
    let found = |query: Query| -> Vec<PlaceId> {
        let kept = net.query(&query).expect("not refused");
        kept.iter().map(|found| found.place).collect()
    };
    assert_eq!(found(Query::new()), [orders]);
    assert_eq!(
        found(Query::new().with_filter(Filter::equal("name", "ale"))),
        [orders]
    );
    let of_strings = Filter::function("short", |order: &String| order.len() < 4);
    assert_eq!(found(Query::new().with_filter(of_strings)), [orders]);
    assert_eq!(found(Query::new().with_prefix("T")), []);
    assert_eq!(net.distinct_values("name", None).len(), 1);
}

/// What answers with no error answers that no token is there: Python refuses
/// each of these.
#[test]
fn a_read_that_cannot_refuse_finds_no_token() {
    let Tavern { net, till, keg, .. } = tavern();
    for place in [till.id(), keg] {
        assert_eq!(net.count(place), 0);
        assert_eq!(net.tokens(place).count(), 0);
        assert_eq!(net.holding(place), petritype::Holding::default());
        assert_eq!(net.label(place, TOKEN), None);
        assert_eq!(net.distinct_values("name", Some(&[place])), []);
    }
}

#[cfg(feature = "serde")]
mod named_by_a_string {
    use petritype::JsonCommand;
    use petritype::serde_json::json;

    use super::*;

    #[test]
    fn a_command_as_json_is_refused_before_its_tokens_are_read() {
        let mut tavern = tavern();
        let before = stands(&mut tavern);
        let place = || "Till".to_owned();
        for (act, command) in [
            (
                "an Extend at",
                JsonCommand::Extend {
                    place: place(),
                    tokens: vec![json!("no number")],
                },
            ),
            (
                "a SetTokens at",
                JsonCommand::SetTokens {
                    place: place(),
                    tokens: Vec::new(),
                },
            ),
            (
                "a Remove at",
                JsonCommand::Remove {
                    place: place(),
                    token: TOKEN,
                },
            ),
            (
                "a Replace at",
                JsonCommand::Replace {
                    place: place(),
                    token: TOKEN,
                    value: json!(3),
                },
            ),
        ] {
            let read = Command::from_json(&tavern.net, command.clone()).expect_err(act);
            assert_refused(&core(read), act, false);
            let applied = tavern.net.apply_json(command).expect_err(act);
            assert_refused(&core(applied), act, false);
            assert_eq!(stands(&mut tavern), before, "{act}");
        }
    }

    #[test]
    fn a_command_at_one_is_not_written_as_json() {
        let tavern = tavern();
        let refused = extend(tavern.till.id()).to_json(&tavern.net);
        assert_refused(
            &core(refused.expect_err("no tokens")),
            "an Extend at",
            false,
        );
    }
}
