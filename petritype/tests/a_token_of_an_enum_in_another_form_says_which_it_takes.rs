//! A token given to a place of an enum in the form of none of its variants is
//! refused in words that name them, as the Python library's for a place of
//! several classes (`rules/from-outside.md` 11).
#![cfg(feature = "serde")]

use std::fmt::Debug;

use petritype::serde_json::{Value, json};
use petritype::{CommandError, JsonCommand, Net, NetBuilder, NetError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Sale {
    amount: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Refund {
    amount: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Till {
    Sale(Sale),
    Refund(Refund),
}

/// The words after `token does not parse as …: ` for `given` at a place of `T`,
/// by a command and by a load alike.
fn refused<T>(given: Value) -> String
where
    T: Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static,
{
    let mut b = NetBuilder::new();
    b.exposed();
    let place = b.place::<T>("Till");
    b.serializable(place);
    let mut net: Net = b.build().unwrap();
    let source = |refused: CommandError| match refused {
        CommandError::Net(NetError::InvalidToken { source, .. }) => source.to_string(),
        other => panic!("{other:?}"),
    };
    let mut marking = petritype::Marking::new();
    marking.insert("Till", vec![given.clone()]);
    let by_load = source(net.import_marking(&marking).expect_err("refused"));
    let command = JsonCommand::Extend {
        place: "Till".to_owned(),
        tokens: vec![given],
    };
    let by_command = source(net.apply_json(command).expect_err("refused"));
    assert_eq!(by_load, by_command);
    by_load
}

const EITHER: &str = "expected an object with one key, \"Sale\" or \"Refund\"";

#[test]
fn a_token_under_no_variant_s_name_is_told_the_names() {
    for (given, told) in [
        (json!({"amount": 5}), r#"{"amount": 5}"#),
        (
            json!({"Return": {"amount": 5}}),
            r#"{"Return": {"amount": 5}}"#,
        ),
        (
            json!({"Sale": {"amount": 5}, "Refund": {"amount": 5}}),
            r#"{"Refund": {"amount": 5}, "Sale": {"amount": 5}}"#,
        ),
        (json!({}), "{}"),
        (json!("x"), r#""x""#),
        (json!("Sale"), r#""Sale""#),
        (json!(5), "5"),
        (json!([1, "a"]), r#"[1, "a"]"#),
        (json!(null), "null"),
    ] {
        assert_eq!(refused::<Till>(given), format!("{EITHER}, got {told}"));
    }
}

/// What is wrong under a variant's name is told as serde tells it.
#[test]
fn what_is_wrong_under_the_right_name_is_told_of_that_variant() {
    assert_eq!(
        refused::<Till>(json!({"Sale": {"amounts": 5}})),
        "missing field `amount`"
    );
}

#[test]
fn an_option_takes_null_and_a_variant_that_holds_nothing_its_name() {
    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[allow(dead_code)]
    enum Desk {
        Sale(Sale),
        Refund { amount: u32 },
        Return(u32, u32),
        Closed,
    }
    assert_eq!(
        refused::<Option<Till>>(json!({"amount": 5})),
        format!("{EITHER}, or null, got {{\"amount\": 5}}")
    );
    let forms = "expected an object with one key, \"Sale\", \"Refund\" or \"Return\", or the text \
                 \"Closed\", got";
    assert_eq!(refused::<Desk>(json!(5)), format!("{forms} 5"));
    assert_eq!(refused::<Desk>(json!("Shut")), format!("{forms} \"Shut\""));
}

/// serde's own words stay where the enum is inside the token, and for an enum of
/// names alone or of another form.
#[test]
fn elsewhere_the_words_are_serde_s() {
    #[derive(Debug, Clone, Serialize, Deserialize)]
    enum Colour {
        Red,
        Green,
    }
    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(untagged)]
    enum Loose {
        Sale(Sale),
        Name(String),
    }
    #[derive(Debug, Clone, Serialize, Deserialize)]
    enum Known {
        #[serde(alias = "Purchase")]
        Sale(Sale),
    }
    /// Which takes any name, so no name is wrong.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    enum Open {
        Sale(Sale),
        #[serde(other)]
        Else,
    }
    assert_eq!(
        refused::<Open>(json!({"Return": 5})),
        "invalid type: map, expected the variant's name alone, a string"
    );
    assert_eq!(
        refused::<Colour>(json!("Blue")),
        "unknown variant `Blue`, expected `Red` or `Green`"
    );
    assert_eq!(
        refused::<Vec<Till>>(json!([{"amount": 5}])),
        "unknown variant `amount`, expected `Sale` or `Refund`"
    );
    assert_eq!(
        refused::<Loose>(json!({"cost": 5})),
        "data did not match any variant of untagged enum Loose"
    );
    assert_eq!(
        refused::<Known>(json!({"Purchase": {}})),
        "missing field `amount`"
    );
}
