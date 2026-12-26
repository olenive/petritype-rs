//! Loading a net with a quantitative place is not built yet, and says so,
//! naming the place, rather than read a number a last digit off: also where
//! the place is in a subnet, or in a net a token carries. Saving and copying
//! one are (`a_net_with_a_quantitative_place_is_saved_and_duplicated.rs`).

#![cfg(feature = "serde")]

use petritype::serde_json::{self, Value, json};
use petritype::{Marking, Net, NetBuilder, Params, PlaceId, Templates};

fn words(act: &str, places: &str) -> String {
    format!(
        "{act} is not built yet for a net with a quantitative place, whose number might be read a \
         last digit off: this one has {places}"
    )
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("a cellar with a keg", |_: &Params| {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        b.serializable(orders);
        b.seed(orders, ["ale".to_owned()]);
        let keg = b.quantitative_place("Keg");
        b.seed_amount(keg, 1.5);
        let till = b.quantitative_place("Till");
        b.seed_amount(till, 20);
        b.build()
    });
    let cellars = templates.clone();
    templates.register("a tavern", move |params: &Params| {
        let mut b = NetBuilder::new();
        b.subnet_place("Cellar", cellars.build("a cellar with a keg", params)?);
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(b.build()?)
    });
    templates
}

const NETS: [(&str, &str); 2] = [
    ("a cellar with a keg", "\"Keg\", \"Till\""),
    (
        "a tavern",
        "\"Keg\" of subnet place \"Cellar\", \"Till\" of subnet place \"Cellar\"",
    ),
];

#[test]
fn a_marking_is_refused_and_changes_nothing() {
    for (template, places) in NETS {
        let built = templates().build(template, &Params::new());
        let mut net = built.expect("a net");
        net.record_events(true);
        let before = net.export_marking().expect("a marking");
        for marking in [&before, &Marking::new()] {
            let refused = net.import_marking(marking).expect_err("not built");
            assert_eq!(refused.to_string(), words("loading a marking", places));
        }
        assert_eq!(net.export_marking().expect("a marking"), before);
        assert_eq!(net.drain_events().count(), 0);
    }
}

#[test]
fn a_restore_is_refused() {
    for (template, places) in NETS {
        let net = templates().build(template, &Params::new()).expect("a net");
        let form = net.to_json().expect("a form");
        let refused = templates().restore(form).expect_err("not built");
        let said = words("loading a saved form", places);
        assert!(refused.to_string().ends_with(&said), "{refused}");
    }
}

/// So is a duplicate of the net around such a token, which is made from the
/// token's saved form.
#[test]
fn a_net_a_token_carries_is_saved_and_not_loaded() {
    let mut templates = templates();
    let cellars = templates.clone();
    templates.register("a street", move |_: &Params| {
        let mut b = NetBuilder::new();
        let place = b.place_nested::<Net>("Cellars");
        b.serializable(place);
        b.templates(&cellars);
        b.seed(
            place,
            [cellars.build("a cellar with a keg", &Params::new())?],
        );
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(b.build()?)
    });
    let mut street = templates
        .build("a street", &Params::new())
        .expect("a street");
    let marking = street.export_marking().expect("a marking");
    let written: Value = serde_json::to_value(&marking).expect("JSON");
    assert_eq!(
        written["Cellars"][0]["marking"],
        json!({"Keg": 1.5, "Orders": ["ale"], "Till": 20})
    );
    let said = words("loading a saved form", NETS[0].1);
    let refused = street.import_marking(&marking).expect_err("not built");
    assert!(refused.to_string().contains(&said), "{refused}");
    let refused = street.duplicate().expect_err("not built");
    assert!(refused.to_string().contains(&said), "{refused}");
    // A snapshot duplicates the token's net itself, from its numbers.
    let taken = street.snapshot().expect("a snapshot");
    let (token, _) = taken.tokens(PlaceId::new(0)).next().expect("the cellar");
    let nets = taken.nested(PlaceId::new(0), token).expect("its nets");
    let keg = nets[0].1.place_named("Keg").expect("the keg");
    assert!(nets[0].1.any_level(keg).is_some());
}
