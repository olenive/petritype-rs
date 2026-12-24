//! A net whose shape follows its parameters comes back as it was
//! (`rules/from-outside.md` 13, 15), whatever they were set to since.
//!
//! A `Works` has a transition for each of its `doors`, in their order, as
//! many `pumps`, and a place `Lid` where `open` says something; it holds a
//! `Rack` of the same making in a subnet place, built with its own
//! parameters, and others in tokens. Each is built with values drawn, and
//! then given others, some the same. The save, the net restored from it and
//! the duplicate are held to a plain reckoning: what each net is built with
//! is known, since the program built it, and so is what it was set to last.

use std::collections::BTreeSet;

use proptest::prelude::*;
use serde_json::{Value, json};

use petritype::{BuildError, Lent, Marking, Net, NetBuilder, Params, Stepping, TakeArc, Templates};

use crate::common::seeded;

/// The value of every parameter of one net.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Values {
    pumps: u8,
    doors: Vec<String>,
    open: Option<bool>,
    rate: f64,
}

/// What a net is built with, and what it is set to, in order.
#[derive(Debug, Clone)]
struct Life {
    built: Values,
    set: Vec<Values>,
}

impl Life {
    fn present(&self) -> &Values {
        self.set.last().unwrap_or(&self.built)
    }
}

fn params(values: &Values) -> Params {
    match json!(values) {
        Value::Object(params) => params,
        other => unreachable!("a struct is an object: {other}"),
    }
}

/// The parameters, places and transitions `values` make; the values in
/// `given` stand over a template's own.
fn declare(b: &mut NetBuilder, given: &Params) -> Values {
    let own = json!({"pumps": 2, "doors": ["North"], "open": null, "rate": 0.5});
    let Value::Object(mut all) = own else {
        unreachable!("an object");
    };
    all.extend(given.clone());
    let values: Values = serde_json::from_value(Value::Object(all)).expect("each of its kind");
    let water = b.place::<i64>("Water");
    b.serializable(water);
    if values.open.is_some() {
        let lid = b.place::<i64>("Lid");
        b.serializable(lid);
    }
    let pumps = (1..=values.pumps).map(|number| format!("Pump {number}"));
    for name in values.doors.iter().cloned().chain(pumps) {
        b.transition(
            name,
            (TakeArc::new(water).named("n"),),
            (),
            |_: Lent<i64>| {},
        );
    }
    b.param("pumps", values.pumps);
    b.param("doors", values.doors.clone());
    b.param("open", values.open);
    b.param("rate", values.rate);
    values
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Rack", |given: &Params| {
        let mut b = NetBuilder::new();
        declare(&mut b, given);
        b.build()
    });
    let racks = templates.clone();
    templates.register("Works", move |given: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        b.exposed();
        b.templates(&racks);
        let values = declare(&mut b, given);
        let rack = racks.build("Rack", &params(&values)).expect("a rack");
        b.subnet_place("Rack", rack);
        let bays = b.place_nested::<Net>("Bays");
        b.serializable(bays);
        b.stepping(bays, Stepping::Passive);
        b.build()
    });
    templates
}

fn set(net: &mut Net, life: &Life) {
    for values in &life.set {
        net.set_param("pumps", values.pumps).expect("declared");
        net.set_param("doors", values.doors.clone())
            .expect("declared");
        net.set_param("open", values.open).expect("declared");
        net.set_param("rate", values.rate).expect("declared");
    }
}

/// The names of the places and transitions `built` makes, in their order.
fn shape(built: &Values, around: bool) -> (Vec<String>, Vec<String>) {
    let mut places = vec!["Water".to_owned()];
    places.extend(built.open.map(|_| "Lid".to_owned()));
    if around {
        places.extend(["Rack".to_owned(), "Bays".to_owned()]);
    }
    let mut transitions = built.doors.clone();
    transitions.extend((1..=built.pumps).map(|number| format!("Pump {number}")));
    (places, transitions)
}

fn held(net: &Net, built: &Values, present: &Values, around: bool) -> Result<(), TestCaseError> {
    let places = net.places().map(|(_, place)| place.name.to_owned());
    let transitions = net.transitions().map(|(_, each)| each.name.to_owned());
    let named = (places.collect(), transitions.collect());
    prop_assert_eq!(named, shape(built, around));
    let now = Values {
        pumps: *net.param("pumps").expect("declared"),
        doors: net.param::<Vec<String>>("doors").expect("declared").clone(),
        open: *net.param("open").expect("declared"),
        rate: *net.param("rate").expect("declared"),
    };
    prop_assert_eq!(&now, present);
    let doors = net.param_built_with::<Vec<String>>("doors");
    let then = Values {
        pumps: *net.param_built_with("pumps").expect("declared"),
        doors: doors.expect("declared").clone(),
        open: *net.param_built_with("open").expect("declared"),
        rate: *net.param_built_with("rate").expect("declared"),
    };
    prop_assert_eq!(&then, built);
    Ok(())
}

fn held_whole(works: &Net, own: &Life, rack: &Life, carried: &[Life]) -> Result<(), TestCaseError> {
    held(works, &own.built, own.present(), true)?;
    let place = |name: &str| works.place_named(name).expect("declared");
    let subnet = works.subnet(place("Rack")).expect("a subnet");
    held(subnet, &rack.built, rack.present(), false)?;
    let bays = place("Bays");
    let tokens: Vec<_> = works.tokens(bays).map(|(token, _)| token).collect();
    prop_assert_eq!(tokens.len(), carried.len());
    for (token, life) in tokens.into_iter().zip(carried) {
        let net = works.token::<Net>(bays, token).expect("a rack");
        held(net, &life.built, life.present(), false)?;
    }
    Ok(())
}

/// A saved form says what its net was built with where that is not what it
/// gives, and then whole.
fn says(form: &Value, life: &Life) -> Result<(), TestCaseError> {
    prop_assert_eq!(&form["params"], &json!(life.present()));
    let built_with = (&life.built != life.present()).then(|| json!(life.built));
    prop_assert_eq!(form.get("built_with"), built_with.as_ref());
    Ok(())
}

/// The end of the refusal of a form of a net built with `said`, for one built
/// with `built`; none where these are the same. Doors in another order count
/// as the same: serde tells a list as it tells a set.
fn otherwise(said: &Values, built: &Values) -> Option<String> {
    let doors = |values: &Values| values.doors.iter().cloned().collect::<BTreeSet<_>>();
    let differs = [
        ("pumps", said.pumps != built.pumps),
        ("doors", doors(said) != doors(built)),
        ("open", said.open != built.open),
        ("rate", said.rate != built.rate),
    ];
    let names = differs.iter().filter(|(_, differs)| *differs);
    let names: Vec<String> = names.map(|(name, _)| format!("{name:?}")).collect();
    let (three, rest) = names.split_at(names.len().min(3));
    let more = match rest.len() {
        0 => String::new(),
        more => format!(", and {more} more"),
    };
    (!names.is_empty()).then(|| {
        format!(
            "the saved net was built with another value of parameter {}{more} than this net",
            three.join(", ")
        )
    })
}

fn values() -> impl Strategy<Value = Values> {
    let doors = Just(vec!["North", "South", "East"]).prop_shuffle();
    let rate = prop::sample::select(vec![0.0, -0.5, 1.25]);
    (0u8..4, doors, 0usize..4, any::<Option<bool>>(), rate).prop_map(
        |(pumps, doors, many, open, rate)| Values {
            pumps,
            doors: doors[..many].iter().map(|&door| door.to_owned()).collect(),
            open,
            rate,
        },
    )
}

/// Values set are often those built with, which no save need say.
fn life() -> impl Strategy<Value = Life> {
    let sets = prop::collection::vec(prop::option::weighted(0.7, values()), 0..3);
    (values(), sets).prop_map(|(built, sets)| {
        let set = sets.into_iter();
        let set = set
            .map(|values| values.unwrap_or_else(|| built.clone()))
            .collect();
        Life { built, set }
    })
}

proptest! {
    #![proptest_config(seeded(128))]

    #[test]
    fn a_net_with_any_parameters_set_restores_and_duplicates_to_its_shape_and_values(
        own in life(),
        inside in life(),
        carried in prop::collection::vec(life(), 0..3),
    ) {
        let templates = templates();
        let mut works = templates.build("Works", &params(&own.built)).expect("it builds");
        works.check_kept_answers(true);
        set(&mut works, &own);
        // The subnet is built with what the net around was.
        let inside = Life { built: own.built.clone(), set: inside.set };
        let place = works.place_named("Rack").expect("declared");
        works.subnet_scope(place, |rack| set(rack, &inside)).expect("free");
        let bays = works.place_ref::<Net>("Bays").expect("racks");
        for life in &carried {
            let mut rack = templates.build("Rack", &params(&life.built)).expect("it builds");
            set(&mut rack, life);
            works.put(bays, rack);
        }
        held_whole(&works, &own, &inside, &carried)?;

        let saved = works.to_json().expect("a save");
        says(&saved, &own)?;
        says(&saved["marking"]["Rack"][0], &inside)?;
        for (at, life) in carried.iter().enumerate() {
            says(&saved["marking"]["Bays"][at], life)?;
        }
        let restored = templates.restore(saved.clone()).expect("it loads");
        let copy = works.duplicate().expect("a copy");
        let copied = restored.duplicate().expect("a copy");
        for net in [&restored, &copy, &copied] {
            held_whole(net, &own, &inside, &carried)?;
            prop_assert_eq!(&net.to_json().expect("a save"), &saved);
        }
        // And back into the net that lives.
        works.import_marking(&copy.export_marking().expect("a marking")).expect("it loads");
        prop_assert_eq!(&works.to_json().expect("a save"), &saved);
    }

    /// A form of a rack, with `built_with` where its parameters were changed
    /// and without it where not, and a net built with `built`, by a template
    /// that builds every rack so or as a subnet that lives: it loads where
    /// these are what the form's was built with.
    #[test]
    fn a_form_loads_only_into_a_net_built_with_what_it_says(
        life in life(),
        drawn in values(),
        alike in any::<bool>(),
    ) {
        let built = if alike { life.built.clone() } else { drawn };
        let mut rack = templates().build("Rack", &params(&life.built)).expect("it builds");
        set(&mut rack, &life);
        let saved = rack.to_json().expect("a save");
        let mut fixed = Templates::new();
        let given = params(&built);
        fixed.register("Rack", move |_: &Params| {
            let mut b = NetBuilder::new();
            declare(&mut b, &given);
            b.build()
        });
        let mut b = NetBuilder::new();
        let place = b.subnet_place("Rack", fixed.build("Rack", &Params::new()).expect("it builds"));
        let mut around = b.build().expect("it builds");
        let marking = json!({"Rack": [saved]});
        let marking: Marking = serde_json::from_value(marking).expect("a marking");
        let loaded = around.import_marking(&marking);
        let restored = fixed.restore(saved);
        match otherwise(&life.built, &built) {
            None => {
                loaded.expect("it loads");
                let subnet = around.subnet(place.id()).expect("a subnet");
                held(subnet, &built, life.present(), false)?;
                held(&restored.expect("it loads"), &built, life.present(), false)?;
            }
            Some(words) => {
                let refused = loaded.expect_err("refused").message_naming(None, None);
                prop_assert_eq!(refused, format!("in subnet place \"Rack\": {words}"));
                let refused = restored.expect_err("refused").to_string();
                prop_assert_eq!(refused, format!("template \"Rack\": {words}"));
            }
        }
    }
}
