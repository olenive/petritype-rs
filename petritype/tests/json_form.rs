//! A token may have no JSON form: its own `Serialize` refuses. [`Net::json`],
//! [`Snapshot::json`](petritype::Snapshot::json) and
//! [`Match::json`](petritype::Match::json) say so with [`NoJsonForm`], and a save
//! and [`Command::to_json`] refuse it. A `NaN` or an infinity is written, as its
//! text (`a_token_may_be_a_real_that_is_not_a_number.rs`).
#![cfg(feature = "serde")]

use petritype::serde_json::{self, json};
use petritype::{Command, CommandError, Net, NetBuilder, NetError, PlaceId, Query, TokenId};
use serde::{Serialize, Serializer};

/// A reading, of which one below 0 has no JSON form.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
struct Reading {
    sensor: String,
    #[serde(serialize_with = "unless_below_0")]
    value: f64,
}

fn unless_below_0<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    match *value < 0.0 {
        true => Err(serde::ser::Error::custom(format!(
            "{value} is not written down"
        ))),
        false => serializer.serialize_f64(*value),
    }
}

/// A token whose `Serialize` always refuses.
#[derive(Debug, Clone)]
struct Secret;

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("a secret is not written down"))
    }
}

impl<'de> serde::Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(_: D) -> Result<Secret, D::Error> {
        Ok(Secret)
    }
}

/// `Readings` holding a reading and three below 0, and `Secrets` holding one
/// secret, both serializable ports.
fn readings() -> (Net, PlaceId, Vec<TokenId>, PlaceId) {
    let mut b = NetBuilder::new();
    let readings = b.place::<Reading>("Readings");
    let secrets = b.place::<Secret>("Secrets");
    b.serializable(readings);
    b.serializable(secrets);
    b.port(readings);
    b.port(secrets);
    b.key(readings, "sensor", |reading: &Reading| {
        reading.sensor.clone()
    });
    let seed = |sensor: &str, value: f64| Reading {
        sensor: sensor.to_owned(),
        value,
    };
    b.seed(
        readings,
        [
            seed("a", 2.5),
            seed("b", -1.0),
            seed("c", -2.0),
            seed("d", f64::NEG_INFINITY),
        ],
    );
    b.seed(secrets, [Secret]);
    let net = b.build().expect("the net builds");
    let tokens = net.tokens(readings.id()).map(|(token, _)| token).collect();
    (net, readings.id(), tokens, secrets.id())
}

#[test]
fn a_token_whose_serialize_refuses_has_no_json_form() {
    let (net, place, tokens, secrets) = readings();
    assert_eq!(
        net.json(place, tokens[0]),
        Some(Ok(json!({"sensor": "a", "value": 2.5})))
    );
    for (token, number) in tokens[1..].iter().zip(["-1", "-2", "-inf"]) {
        let none = net
            .json(place, *token)
            .expect("a serializable place")
            .expect_err("no JSON form");
        assert_eq!(none.message, format!("{number} is not written down"));
        assert_eq!(
            none.to_string(),
            format!("the token has no JSON form: {}", none.message)
        );
        assert!(
            net.debug(place, *token).unwrap().contains(number),
            "the label is as before"
        );
    }
    let (secret, _) = net.tokens(secrets).next().unwrap();
    let refused = net.json(secrets, secret).unwrap().unwrap_err();
    assert_eq!(refused.message, "a secret is not written down");

    // A snapshot and a query say the same.
    let taken = net.snapshot().expect("every place clones");
    assert_eq!(taken.json(place, tokens[1]), net.json(place, tokens[1]));
    let matches = net.query(&Query::new()).expect("a query");
    let json: Vec<bool> = matches
        .iter()
        .filter(|found| found.place == place)
        .map(|found| found.json.as_ref().expect("serializable").is_ok())
        .collect();
    assert_eq!(json, [true, false, false, false]);
    let secret = matches.iter().find(|found| found.place == secrets).unwrap();
    assert_eq!(
        secret.json,
        Some(Err(refused)),
        "the refusal, where its text stood in for the token"
    );
}

#[test]
fn a_save_refuses_a_token_whose_serialize_refuses() {
    let (mut net, place, _, secrets) = readings();
    // The secret refuses on its own account; take it out first.
    let (secret, _) = net.tokens(secrets).next().unwrap();
    net.remove(secrets, secret)
        .expect("a write from the program");
    let error = net.export_marking().expect_err("no JSON form");
    let NetError::CannotSerialize {
        place: refused,
        name,
        source,
        ..
    } = &error
    else {
        panic!("CannotSerialize, not {error:?}");
    };
    assert_eq!((*refused, name.as_str()), (place, "Readings"));
    assert_eq!(source.to_string(), "-1 is not written down");
    assert!(serde_json::to_string(&net).is_err(), "nor is the net saved");

    let command = Command::put(
        net.place_ref::<Reading>("Readings").unwrap(),
        Reading {
            sensor: "e".into(),
            value: -1.0,
        },
    );
    let refused = command.to_json(&net).expect_err("no JSON form");
    assert!(
        matches!(&refused, CommandError::CannotEncodeToken { name, .. } if name == "Readings"),
        "{refused:?}"
    );
}
