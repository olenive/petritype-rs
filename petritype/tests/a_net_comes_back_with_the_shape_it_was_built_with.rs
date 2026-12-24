//! A net built from a template keeps the value each of its parameters had as
//! it was built, and a saved form gives them, `built_with`, where they differ
//! from the present ones. Whatever builds a net from a saved form builds it
//! with them and then sets the present ones, so that it has the shape it had
//! and the values it had.
//!
//! The case throughout: `Rack` declares `pumps`, 2, and builds one transition
//! for each, and `pumps` is set to 3 on a rack that lives.
#![cfg(feature = "serde")]

use petritype::{
    BuildError, CommandError, Lent, Marking, Net, NetBuilder, NetError, Params, Stepping, TakeArc,
    Templates,
};
use serde_json::{Value, json};

fn pumps_of(params: &Params) -> u64 {
    params.get("pumps").and_then(Value::as_u64).unwrap_or(2)
}

fn rack(params: &Params) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let pumps = pumps_of(params);
    let water = b.place::<i64>("Water");
    b.serializable(water);
    b.port(water);
    b.param("pumps", pumps);
    for number in 1..=pumps {
        let input = (TakeArc::new(water).named("n"),);
        b.transition(format!("Pump {number}"), input, (), |_: Lent<i64>| {});
    }
    b.build()
}

/// `Yard` holds a rack in a subnet place and racks in tokens; `Row` has
/// `pumps` of its own, which it builds its rack with.
fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Rack", rack);
    let racks = templates.clone();
    templates.register("Yard", move |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        b.exposed();
        b.templates(&racks);
        b.subnet_place("Rack", built(&racks, 2));
        let bays = b.place_nested::<Net>("Bays");
        b.serializable(bays);
        b.stepping(bays, Stepping::Passive);
        b.build()
    });
    let racks = templates.clone();
    templates.register("Row", move |params: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let pumps = pumps_of(params);
        b.param("pumps", pumps);
        b.subnet_place("Rack", built(&racks, pumps));
        b.build()
    });
    templates
}

/// A rack built with `pumps`.
fn built(templates: &Templates, pumps: u64) -> Net {
    let mut params = Params::new();
    params.insert("pumps".into(), json!(pumps));
    templates.build("Rack", &params).expect("a rack")
}

fn build(name: &str) -> Net {
    let built = templates().build(name, &Params::new());
    built.expect("it builds")
}

/// A rack of two pumps whose `pumps` was set to 3.
fn changed() -> Net {
    let mut rack = build("Rack");
    rack.set_param("pumps", 3_u64).expect("a parameter");
    rack
}

/// How many pumps a rack has, what its `pumps` says and what it was built
/// with.
fn shape(rack: &Net) -> (usize, u64, u64) {
    (
        rack.transitions().count(),
        *rack.param("pumps").expect("declared"),
        *rack.param_built_with("pumps").expect("built by a template"),
    )
}

/// The shape of the rack in the subnet place, and of the one a token carries.
fn shapes_in(yard: &Net) -> [(usize, u64, u64); 2] {
    let place = |name: &str| yard.place_named(name).expect("declared");
    let bays = place("Bays");
    let (token, _) = yard.tokens(bays).next().expect("a token");
    let carried = yard.token::<Net>(bays, token).expect("a rack");
    [
        shape(yard.subnet(place("Rack")).expect("a subnet")),
        shape(carried),
    ]
}

fn change_subnet(net: &mut Net) {
    let place = net.place_named("Rack").expect("declared");
    net.subnet_scope(place, |rack| rack.set_param("pumps", 3_u64))
        .expect("free")
        .expect("a parameter");
}

/// A yard whose two racks were built with 2 and say 3.
fn changed_yard() -> Net {
    let mut yard = build("Yard");
    change_subnet(&mut yard);
    let bays = yard.place_ref::<Net>("Bays").expect("racks");
    yard.put(bays, changed());
    yard
}

fn form(pumps: u64, switches: u64, built_with: Option<Value>) -> Value {
    let switched_on: serde_json::Map<String, Value> = (1..=switches)
        .map(|number| (format!("Pump {number}"), json!(true)))
        .collect();
    let mut form = json!({
        "template": "Rack", "marking": {"Water": []}, "params": {"pumps": pumps},
        "switched_on": switched_on, "counts": {},
    });
    if let Some(built_with) = built_with {
        form["built_with"] = built_with;
    }
    form
}

fn restored(form: &Value) -> Net {
    templates().restore(form.clone()).expect("it loads")
}

fn refused(form: &Value) -> String {
    let refused = templates().restore(form.clone()).expect_err("refused");
    refused.to_string()
}

#[test]
fn a_parameter_set_never_changes_what_the_net_was_built_with() {
    let mut rack = changed();
    assert_eq!(shape(&rack), (2, 3, 2));
    rack.set_param("pumps", 4_u64).expect("a parameter");
    assert_eq!(shape(&rack), (2, 4, 2));
    // It is read as a parameter is: by its name and its type.
    assert_eq!(rack.param_built_with::<i64>("pumps"), None);
    assert_eq!(rack.param_built_with::<u64>("hoses"), None);
    assert_eq!(shape(&built(&templates(), 3)), (3, 3, 3));
}

#[test]
fn a_net_no_template_built_says_nothing_of_what_it_was_built_with() {
    let net = rack(&Params::new()).expect("a rack");
    assert_eq!(net.param::<u64>("pumps"), Some(&2));
    assert_eq!(net.param_built_with::<u64>("pumps"), None);
}

/// A template may set a parameter of the net it has built: the net was built
/// with the value before.
#[test]
fn what_a_template_sets_after_its_build_is_no_part_of_what_the_net_was_built_with() {
    let mut templates = Templates::new();
    templates.register("Rack", |params: &Params| {
        let mut net = rack(params)?;
        net.set_param("pumps", pumps_of(params) + 1)?;
        Ok::<Net, Box<dyn std::error::Error + Send + Sync>>(net)
    });
    let net = templates.build("Rack", &Params::new()).expect("a rack");
    assert_eq!(shape(&net), (2, 3, 2));
    let saved = net.to_json().expect("a save");
    assert_eq!(saved, form(3, 2, Some(json!({"pumps": 2}))));
    let restored = templates.restore(saved).expect("it loads");
    assert_eq!(shape(&restored), (2, 3, 2));
}

#[test]
fn a_save_says_what_the_net_was_built_with_where_a_parameter_was_changed() {
    let saved = changed().to_json().expect("a save");
    assert_eq!(saved, form(3, 2, Some(json!({"pumps": 2}))));
    let back = restored(&saved);
    assert_eq!(shape(&back), (2, 3, 2));
    assert_eq!(back.to_json().expect("a save"), saved);
    // Set to what it was, by another value of the same: nothing differs.
    let mut rack = changed();
    rack.set_param("pumps", 2_u64).expect("a parameter");
    assert_eq!(rack.to_json().expect("a save"), form(2, 2, None));
}

#[test]
fn it_is_written_whole_where_one_parameter_differs() {
    let mut templates = Templates::new();
    templates.register("Press", |params: &Params| {
        let mut b = NetBuilder::new();
        let order = params.get("order").map(|order| order.to_string());
        b.param("built from", order.unwrap_or_default());
        b.param("order", vec!["Cut".to_owned(), "Fold".to_owned()]);
        b.param("speed", 1.5_f64);
        b.build()
    });
    let mut press = templates.build("Press", &Params::new()).expect("a net");
    assert_eq!(press.to_json().expect("a save").get("built_with"), None);
    // The same names in another order are another value.
    let order = vec!["Fold".to_owned(), "Cut".to_owned()];
    press.set_param("order", order).expect("a parameter");
    let saved = press.to_json().expect("a save");
    let whole = json!({"built from": "", "order": ["Cut", "Fold"], "speed": 1.5});
    assert_eq!(saved["built_with"], whole);
    let press = templates.restore(saved).expect("it loads");
    assert_eq!(
        press.param_built_with::<String>("built from").unwrap(),
        "[\"Cut\",\"Fold\"]",
        "the template was handed what it was built with"
    );
}

#[test]
fn a_net_built_with_other_values_from_the_start_says_nothing_and_comes_back() {
    let rack = built(&templates(), 3);
    let saved = rack.to_json().expect("a save");
    assert_eq!(saved, form(3, 3, None));
    assert_eq!(shape(&restored(&saved)), (3, 3, 3));
    assert_eq!(shape(&rack.duplicate().expect("a copy")), (3, 3, 3));
}

#[test]
fn a_duplicate_has_the_shape_and_the_values_of_its_original() {
    let copy = changed().duplicate().expect("a copy");
    assert_eq!(shape(&copy), (2, 3, 2));
    // The copy of a copy, and of a restored one.
    assert_eq!(shape(&copy.duplicate().expect("a copy")), (2, 3, 2));
    let saved = copy.to_json().expect("a save");
    assert_eq!(saved, changed().to_json().expect("a save"));
    let again = restored(&saved).duplicate().expect("a copy");
    assert_eq!(shape(&again), (2, 3, 2));
}

#[test]
fn a_yard_comes_back_with_the_racks_in_its_token_and_its_subnet_place() {
    let yard = changed_yard();
    let both = [(2, 3, 2); 2];
    assert_eq!(shapes_in(&yard), both);
    assert_eq!(shapes_in(&yard.duplicate().expect("a copy")), both);
    let saved = yard.to_json().expect("a save");
    let entry = form(3, 2, Some(json!({"pumps": 2})));
    assert_eq!(saved["marking"], json!({"Rack": [entry], "Bays": [entry]}));
    let back = restored(&saved);
    assert_eq!(shapes_in(&back), both);
    assert_eq!(back.to_json().expect("a save"), saved);
    // Its marking alone, into another yard that lives.
    let mut other = build("Yard");
    let marking = yard.export_marking().expect("a marking");
    other.import_marking(&marking).expect("it loads");
    assert_eq!(shapes_in(&other), both);
    assert!(yard.snapshot().is_ok());
}

/// The net around says 3 and its subnet was built with its 2.
#[test]
fn a_net_whose_parameter_shapes_its_subnet_comes_back() {
    let mut row = build("Row");
    row.set_param("pumps", 3_u64).expect("a parameter");
    let of = |row: &Net| {
        let place = row.place_named("Rack").expect("declared");
        let own: (u64, u64) = (
            *row.param("pumps").expect("declared"),
            *row.param_built_with("pumps").expect("built by a template"),
        );
        (own, shape(row.subnet(place).expect("a subnet")))
    };
    assert_eq!(of(&row), ((3, 2), (2, 2, 2)));
    assert_eq!(of(&row.duplicate().expect("a copy")), of(&row));
    let saved = row.to_json().expect("a save");
    assert_eq!(saved["built_with"], json!({"pumps": 2}));
    assert_eq!(of(&restored(&saved)), of(&row));
}

/// A template is handed what is no parameter of its net too: a duplicate
/// hands it that again, and a save has no word of it.
#[test]
fn a_duplicate_hands_its_template_what_is_no_parameter_too() {
    let mut templates = Templates::new();
    templates.register("Shelf", |params: &Params| {
        let mut b = NetBuilder::new();
        for number in 0..params.get("rows").and_then(Value::as_u64).unwrap_or(1) {
            let row = b.place::<i64>(format!("Row {number}"));
            b.serializable(row);
        }
        b.param("colour", "red".to_owned());
        b.build()
    });
    let mut params = Params::new();
    params.insert("rows".into(), json!(3));
    let mut shelf = templates.build("Shelf", &params).expect("a shelf");
    shelf.set_param("colour", "blue".to_owned()).expect("set");
    let copy = shelf.duplicate().expect("a copy");
    assert_eq!(copy.places().count(), 3);
    assert_eq!(copy.param::<String>("colour").unwrap(), "blue");
    assert_eq!(copy.param_built_with::<String>("colour").unwrap(), "red");
}

#[test]
fn a_form_whose_built_with_does_not_fit_is_refused_with_every_reason() {
    let head = "template \"Rack\": ";
    let left_out = "the saved net gives no value it was built with for parameter \"pumps\"";
    assert_eq!(
        refused(&form(3, 2, Some(json!({})))),
        format!("{head}{left_out}")
    );
    let hoses = "no parameter named \"hoses\"";
    let more = json!({"pumps": 2, "hoses": 1});
    assert_eq!(
        refused(&form(3, 2, Some(more))),
        format!("{head}{hoses}"),
        "a name the net lacks"
    );
    let mut both = form(3, 2, Some(json!({"hoses": 1})));
    both["params"] = json!({"hoses": 1});
    both["switched_on"] = json!({"Pump 1": true});
    assert_eq!(
        refused(&both),
        format!(
            "{head}{hoses}; also, the saved net gives no parameter \"pumps\"; also, {left_out}; \
             also, the saved net gives no switch for transition \"Pump 2\""
        ),
        "a name both parts give is told once"
    );
    let mut fast = form(3, 2, Some(json!({"pumps": "two"})));
    fast["params"] = json!({"pumps": "three"});
    let of_u64 = "parameter \"pumps\": value does not parse as u64: ";
    assert_eq!(
        refused(&fast),
        format!(
            "{head}{of_u64}invalid type: string \"three\", expected u64; also, {of_u64}in \
             \"built_with\": invalid type: string \"two\", expected u64"
        )
    );
    for given in [Value::Null, json!([2])] {
        assert_eq!(
            refused(&form(2, 2, Some(given))),
            format!("{head}built_with must be an object")
        );
    }
}

/// `form` of a rack as the entry of a yard's subnet place.
fn into_yard(yard: &mut Net, form: &Value) -> Result<(), CommandError> {
    let marking: Marking = serde_json::from_value(json!({"Rack": [form]})).expect("a marking");
    yard.import_marking(&marking)
}

#[test]
fn a_form_of_a_net_built_otherwise_is_refused_by_one_that_lives() {
    let racks = templates();
    let mut b = NetBuilder::new();
    b.subnet_place("Rack", built(&racks, 3));
    let mut yard = b.build().expect("a yard");
    let before = yard.export_marking().expect("a marking");
    let mut other = changed().to_json().expect("a save");
    let words = "in subnet place \"Rack\": the saved net was built with another value of parameter \
                 \"pumps\" than this net";
    let told = |yard: &mut Net, form: &Value| {
        let refusal = into_yard(yard, form).expect_err("refused");
        assert!(
            matches!(
                &refusal,
                CommandError::Net(NetError::CannotLoadSubnet { .. })
            ),
            "{refusal:?}"
        );
        refusal.message_naming(None, None)
    };
    assert_eq!(told(&mut yard, &other), words);
    // Told alone, as the form of another template is: of the rest, its keys
    // are looked at.
    other["marking"] = json!({"Attic": ["never read"]});
    other["extra"] = json!(1);
    other.as_object_mut().unwrap().remove("switched_on");
    assert_eq!(
        told(&mut yard, &other),
        format!(
            "in subnet place \"Rack\": a saved net has no key \"extra\"; also, {words}; also, in \
             subnet place \"Rack\": the saved net leaves out \"switched_on\""
        )
    );
    assert_eq!(yard.export_marking().expect("a marking"), before);

    // Built as this one was, it loads, and what this one was built with stays.
    let same = form(5, 3, Some(json!({"pumps": 3})));
    into_yard(&mut yard, &same).expect("it loads");
    let rack = yard.place_named("Rack").expect("declared");
    assert_eq!(shape(yard.subnet(rack).unwrap()), (3, 5, 3));
    // One that says nothing of it sets the parameters it gives.
    into_yard(&mut yard, &form(4, 3, None)).expect("it loads");
    assert_eq!(shape(yard.subnet(rack).unwrap()), (3, 4, 3));
}

/// In a living net's subnet, what `built_with` lacks is told as for a
/// restore, and a value that does not parse is of the second step.
#[test]
fn an_entry_whose_built_with_does_not_fit_is_refused_with_its_subnet_place() {
    let mut yard = build("Yard");
    let within = "in subnet place \"Rack\": ";
    for (built_with, words) in [
        (
            json!({"hoses": 1}),
            format!(
                "{within}no parameter named \"hoses\"; also, {within}the saved net gives no value \
                 it was built with for parameter \"pumps\""
            ),
        ),
        (
            json!({"pumps": true}),
            format!(
                "{within}parameter \"pumps\": value does not parse as u64: in \"built_with\": \
                 invalid type: boolean `true`, expected u64"
            ),
        ),
    ] {
        let refusal = into_yard(&mut yard, &form(3, 2, Some(built_with))).expect_err("refused");
        assert_eq!(refusal.message_naming(None, None), words);
    }
}

/// A set has no order, so two forms of one are the same value.
#[test]
fn a_set_built_with_in_another_order_is_the_same() {
    use std::collections::HashSet;
    let mut templates = Templates::new();
    templates.register("Rack", |_: &Params| {
        let mut b = NetBuilder::new();
        let doors: HashSet<u32> = (0..20).collect();
        b.param("doors", doors);
        b.param("open", 1_i64);
        b.build()
    });
    let mut b = NetBuilder::new();
    let rack = templates.build("Rack", &Params::new()).expect("a rack");
    let place = b.subnet_place("Rack", rack);
    let mut yard = b.build().expect("a yard");
    yard.subnet_scope(place.id(), |rack| rack.set_param("open", 2_i64))
        .expect("free")
        .expect("a parameter");
    let marking = yard.export_marking().expect("a marking");
    let mut entry = serde_json::to_value(&marking).unwrap()["Rack"][0].clone();
    entry["built_with"]["doors"]
        .as_array_mut()
        .expect("a list")
        .reverse();
    into_yard(&mut yard, &entry).expect("the same doors");
}

/// A set never changed is not said to differ because it was read back in
/// another order, wherever its net rests.
#[test]
fn a_set_never_changed_is_not_said_to_differ_once_its_net_is_built_again() {
    use std::collections::HashSet;
    let mut templates = Templates::new();
    templates.register("Hall", |_: &Params| {
        let mut b = NetBuilder::new();
        b.param("doors", (0..20).collect::<HashSet<u32>>());
        b.build()
    });
    let halls = templates.clone();
    templates.register("House", move |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        let hall = halls.build("Hall", &Params::new()).expect("a hall");
        b.subnet_place("Hall", hall);
        b.param("doors", (0..20).collect::<HashSet<u32>>());
        b.build()
    });
    let house = templates.build("House", &Params::new()).expect("a house");
    let restored = templates.restore(house.to_json().expect("a save"));
    let restored = restored.expect("it loads");
    let copy = restored.duplicate().expect("a copy");
    for net in [&house, &restored, &copy] {
        let saved = net.to_json().expect("a save");
        assert_eq!(saved.get("built_with"), None);
        assert_eq!(saved["marking"]["Hall"][0].get("built_with"), None);
    }
}
