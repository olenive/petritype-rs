//! Tokens and parameters come from JSON strictly (PROTOCOL.md §6.4): a list
//! is no struct and `{"Bus": null}` is not the variant `Bus`, though serde's
//! derived reading takes both. So of a token and a parameter given by a
//! command, and of a saved net's; what serde writes is read as ever.
#![cfg(feature = "serde")]

use petritype::serde_json::{Value, json};
use petritype::{CommandError, JsonCommand, Net, NetBuilder, NetError, Params, Templates};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Destination {
    Airport,
    Town { zone: u8 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Parcel {
    id: u32,
    to: Destination,
}

/// `Receiving`, a place of parcels, and the parameter `destination`.
fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Depot", |_: &Params| {
        let mut b = NetBuilder::new();
        let receiving = b.place::<Parcel>("Receiving");
        b.serializable(receiving);
        b.exposed();
        b.param("destination", Destination::Airport);
        b.build()
    });
    templates
}

fn put(net: &mut Net, token: Value) -> Result<(), CommandError> {
    net.apply_json(JsonCommand::Extend {
        place: "Receiving".to_owned(),
        tokens: vec![token],
    })
    .map(drop)
}

fn set(net: &mut Net, value: Value) -> Result<(), CommandError> {
    net.apply_json(JsonCommand::SetParam {
        param: "destination".to_owned(),
        value,
    })
    .map(drop)
}

#[test]
fn a_list_is_no_struct_and_an_object_no_bare_variant() {
    let templates = templates();
    let mut net = templates.build("Depot", &Params::new()).unwrap();
    put(&mut net, json!({"id": 1, "to": "Airport"})).unwrap();
    put(&mut net, json!({"id": 2, "to": {"Town": {"zone": 3}}})).unwrap();
    set(&mut net, json!({"Town": {"zone": 3}})).unwrap();
    let saved = net.to_json().unwrap();
    assert!(templates.restore(saved.clone()).is_ok());

    for token in [
        json!([3, "Airport"]),
        json!({"id": 3, "to": {"Airport": null}}),
        json!({"id": 3, "to": {"Town": [3]}}),
    ] {
        let refused = put(&mut net, token.clone()).expect_err("no parcel");
        assert!(
            matches!(refused, CommandError::Net(NetError::InvalidToken { .. })),
            "{token}: {refused:?}"
        );
        let mut form = saved.clone();
        form["marking"]["Receiving"][0] = token.clone();
        assert!(templates.restore(form).is_err(), "{token}");
    }
    for value in [json!({"Airport": null}), json!({"Town": [3]})] {
        assert!(set(&mut net, value.clone()).is_err(), "{value}");
        let mut form = saved.clone();
        form["params"]["destination"] = value.clone();
        assert!(templates.restore(form).is_err(), "{value}");
    }
    assert_eq!(net.to_json().unwrap(), saved, "nothing changed");
}
