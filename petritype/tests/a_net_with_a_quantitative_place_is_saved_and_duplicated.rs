//! A net with quantitative places is saved, duplicated and taken a snapshot
//! of with their numbers, each as it stands: a real one to the last bit,
//! below its minimum or not. A duplicate is equal to the original and goes
//! its own way. Loading one is refused for now
//! (`what_is_not_built_for_a_quantitative_place_says_so.rs`); how a load is
//! judged is in the library's own tests (`src/load.rs`).

use petritype::serde_json::{Value, json, to_string, to_value};
use petritype::{Marking, Net, NetBuilder, Params, PlaceId, QuantityRef, Snapshot, Templates};

type BoxedError = Box<dyn std::error::Error + Send + Sync>;

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("a cellar with a keg", |_: &Params| {
        let mut b = NetBuilder::new();
        let keg = b.quantitative_place::<f64>("Keg");
        b.seed_amount(keg, 1.5);
        b.capacity(keg, 2.0);
        b.minimum(keg, 0.5);
        b.tolerance(keg, 1e-9);
        b.port(keg);
        let orders = b.place::<String>("Orders");
        b.serializable(orders);
        b.seed(orders, ["ale".to_owned()]);
        let till = b.quantitative_place::<i64>("Till");
        b.seed_amount(till, 3);
        b.capacity(till, 30);
        b.minimum(till, 5);
        b.exposed();
        b.build()
    });
    let cellars = templates.clone();
    templates.register("a tavern over a cellar", move |params: &Params| {
        let mut b = NetBuilder::new();
        b.subnet_place("Cellar", cellars.build("a cellar with a keg", params)?);
        b.quantitative_place::<i64>("Takings");
        b.exposed();
        Ok::<_, BoxedError>(b.build()?)
    });
    templates
}

fn of(template: &str) -> Net {
    let built = templates().build(template, &Params::new());
    built.expect("a net")
}

const CELLAR: PlaceId = PlaceId::new(0);

/// The writes of the program that holds no handle of a net a template built.
fn set(net: &mut Net, name: &str, amount: petritype::AnyAmount) {
    let place = net.place_named(name).expect("a place");
    let command = petritype::Command::SetAmount {
        place,
        amount,
        net: None,
    };
    net.apply(command).expect("done");
}

/// A tavern whose every number has moved since it was built, one of them
/// below its minimum.
fn changed() -> Net {
    let mut net = of("a tavern over a cellar");
    net.subnet_scope(CELLAR, |cellar| {
        set(cellar, "Keg", petritype::AnyAmount::Real(0.1 + 0.2 + 0.5));
        set(cellar, "Till", petritype::AnyAmount::Whole(4));
    })
    .expect("nothing holds it");
    set(
        &mut net,
        "Takings",
        petritype::AnyAmount::Whole((1 << 60) + 1),
    );
    net
}

/// Every level of a tavern: its own and its cellar's.
fn levels(net: &Net) -> Vec<Option<petritype::AnyLevel>> {
    let inner = net.subnet(CELLAR).expect("the cellar");
    [inner, net]
        .into_iter()
        .flat_map(|net| net.places().map(|(place, _)| net.any_level(place)))
        .collect()
}

#[test]
fn a_save_gives_each_number_by_its_place() {
    let net = changed();
    let form = net.to_json().expect("a form");
    let expected = json!({
        "template": "a tavern over a cellar",
        "marking": {
            "Cellar": [{
                "template": "a cellar with a keg",
                "marking": {"Keg": 0.8, "Orders": ["ale"], "Till": 4},
                "params": {}, "switched_on": {}, "stepping": {}, "counts": {},
            }],
            "Takings": (1_i64 << 60) + 1,
        },
        "params": {}, "switched_on": {}, "stepping": {"Cellar": "inner_first"}, "counts": {},
    });
    assert_eq!(form, expected);
    let inner = net.subnet(CELLAR).expect("the cellar");
    assert_eq!(
        to_string(&inner.export_marking().expect("a marking")).expect("JSON"),
        r#"{"Keg":0.8,"Orders":["ale"],"Till":4}"#
    );
    assert_eq!(
        to_value(inner).expect("a form"),
        form["marking"]["Cellar"][0]
    );
}

/// A net that needs no template to give its marking.
fn vat(minimum: f64) -> (Net, QuantityRef<f64>) {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place("Vat");
    b.minimum(vat, minimum);
    b.exposed();
    (b.build().expect("a vat"), vat)
}

/// The text is the fewest digits that read back as the same `f64`, read by
/// Rust's own reader. Python writes an exponent of one digit with a zero
/// before it and one above 0 with its sign.
#[test]
fn a_real_number_is_written_to_the_last_bit() {
    for (number, written) in [
        (0.1 + 0.2, "0.30000000000000004"),
        (1.0 / 3.0, "0.3333333333333333"),
        (2.0_f64.next_down(), "1.9999999999999998"),
        (1.110_223_024_625_156_5e-16, "1.1102230246251565e-16"),
        (f64::from_bits(1), "5e-324"),
        (-0.0, "0.0"),
        (3.0, "3.0"),
        (1e-7, "1e-7"),
        (123_456_789.123_456_79, "123456789.12345679"),
        (f64::MIN, "-1.7976931348623157e+308"),
        (1e22, "1e+22"),
    ] {
        let (mut net, vat) = vat(f64::MIN);
        net.set_amount(vat, number).expect("within the range");
        let text = to_string(&net.export_marking().expect("a marking")).expect("JSON");
        let written_as = text
            .strip_prefix(r#"{"Vat":"#)
            .and_then(|rest| rest.strip_suffix('}'))
            .expect("one number");
        assert_eq!(written_as, written);
        let back: f64 = written_as.parse().expect("a number");
        assert_eq!(back.to_bits(), (number + 0.0).to_bits());
    }
}

#[test]
fn a_duplicate_is_equal_to_the_original_and_goes_its_own_way() {
    let mut net = changed();
    let before = levels(&net);
    let mut copy = net.duplicate().expect("a duplicate");
    assert_eq!(levels(&copy), before);
    assert_eq!(
        copy.to_json().expect("a form"),
        net.to_json().expect("a form")
    );
    assert_eq!((copy.state_counter(), copy.drain_events().count()), (0, 0));

    set(&mut copy, "Takings", petritype::AnyAmount::Whole(5));
    assert_eq!(levels(&net), before);
    copy.subnet_scope(CELLAR, |cellar| {
        set(cellar, "Keg", petritype::AnyAmount::Real(1.0));
    })
    .expect("nothing holds it");
    assert_eq!(levels(&net), before);
    let of_the_copy = levels(&copy);
    set(&mut net, "Takings", petritype::AnyAmount::Whole(6));
    assert_eq!(levels(&copy), of_the_copy);
}

#[test]
fn a_real_number_is_duplicated_to_the_last_bit() {
    let mut templates = Templates::new();
    templates.register("a vat", |_: &Params| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        b.minimum(vat, f64::MIN);
        b.exposed();
        b.build()
    });
    let mut net = templates.build("a vat", &Params::new()).expect("a vat");
    // An xorshift, so that a number is any `f64`.
    let mut bits = 0x9E37_79B9_7F4A_7C15_u64;
    for _ in 0..500 {
        bits ^= bits << 13;
        bits ^= bits >> 7;
        bits ^= bits << 17;
        let number = f64::from_bits(bits);
        if !number.is_finite() {
            continue;
        }
        set(&mut net, "Vat", petritype::AnyAmount::Real(number));
        let copy = net.duplicate().expect("a duplicate");
        let Some(petritype::AnyLevel::Real(level)) = copy.any_level(PlaceId::new(0)) else {
            panic!("a real place")
        };
        assert_eq!(level.amount.to_bits(), number.to_bits());
    }
}

/// It is loaded as it stands, not moved to the limit it is close to.
#[test]
fn a_number_within_the_tolerance_of_a_limit_is_duplicated_as_it_is() {
    let mut templates = Templates::new();
    templates.register("a vat", |_: &Params| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, 0.95);
        b.capacity(vat, 1.0);
        b.tolerance(vat, 0.1);
        b.build()
    });
    let net = templates.build("a vat", &Params::new()).expect("a vat");
    let copy = net.duplicate().expect("a duplicate");
    assert_eq!(
        to_value(copy.export_marking().expect("a marking")).expect("JSON"),
        json!({"Vat": 0.95})
    );
}

#[test]
fn a_snapshot_reads_each_level_and_stays_as_it_was() {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place("Keg");
    b.seed_amount(keg, 1.5);
    b.capacity(keg, 2.0);
    b.port(keg);
    let inner = b.build().expect("a cellar");
    let mut b = NetBuilder::new();
    let cellar = b.subnet_place("Cellar", inner);
    let till = b.quantitative_place("Till");
    b.seed_amount(till, 20);
    b.exposed();
    let mut net = b.build().expect("a tavern");

    let taken = net.snapshot().expect("a snapshot");
    let clone = taken.clone();
    net.set_amount(till, 7).expect("done");
    net.subnet_scope(cellar.id(), |cellar| cellar.set_amount(keg, 1.0))
        .expect("nothing holds it")
        .expect("done");
    let check = |taken: &Snapshot| {
        assert_eq!(taken.level(till).amount, 20);
        let inside = taken.subnet(cellar.id()).expect("the cellar");
        assert_eq!(
            (inside.level(keg).amount, inside.level(keg).room),
            (1.5, Some(0.5))
        );
        let port = PlaceId::new(cellar.id().index() + 1);
        assert_eq!(taken.any_level(port), inside.any_level(keg.id()));
        assert_eq!(taken.any_level(cellar.id()), None);
        assert_eq!(taken.tokens(till.id()).count(), 0);
    };
    check(&taken);
    check(&clone);
}

/// `get` and `iter` give tokens; a number is in the form itself.
#[test]
fn a_marking_holds_a_number_beside_its_lists() {
    let form = json!({"Keg": 0.8, "Orders": ["ale"], "Till": 4});
    let mut marking: Marking = petritype::serde_json::from_value(form.clone()).expect("a marking");
    assert_eq!(marking.len(), 3);
    assert_eq!(marking.get("Orders"), Some(&[json!("ale")][..]));
    assert_eq!((marking.get("Keg"), marking.get("Vat")), (None, None));
    let named: Vec<&str> = marking.iter().map(|(name, _)| name).collect();
    assert_eq!(named, ["Orders"]);
    assert_eq!(to_value(&marking).expect("JSON"), form);
    assert_eq!(
        marking.insert("Orders", Vec::new()),
        Some(vec![json!("ale")])
    );
    assert_eq!(marking.insert("Keg", vec![json!(1)]), None);
    for (entry, what) in [
        (json!("ale"), "string \"ale\""),
        (json!(null), "null"),
        (json!(true), "boolean `true`"),
        (json!({}), "map"),
    ] {
        let refused = petritype::serde_json::from_value::<Marking>(json!({"Orders": entry}));
        assert_eq!(
            refused.expect_err("no entry").to_string(),
            format!(
                "invalid type: {what}, expected a list of tokens or a number for place \"Orders\""
            )
        );
    }
}

/// A number given for a place of tokens is refused by the net, as a saved
/// form that gives one is.
#[test]
fn a_number_for_a_place_of_tokens_is_malformed() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    b.serializable(orders);
    b.seed(orders, ["ale".to_owned()]);
    let mut net = b.build().expect("a net");
    let marking = petritype::serde_json::from_value::<Marking>(json!({"Orders": 5}));
    let refused = net.import_marking(&marking.expect("a marking"));
    assert_eq!(
        refused.expect_err("no list").to_string(),
        "the tokens of \"Orders\" must be a list, not a number"
    );
    assert_eq!(net.count(orders.id()), 1);
    let _: Value = to_value(net.export_marking().expect("a marking")).expect("JSON");
}
