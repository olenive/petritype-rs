//! A refused load tells every reason that holds, the first leading and the
//! others as `also`, in the order of a refused write
//! (`rules/from-outside.md` 2, 13): what the form names that is not there,
//! told alone; what is given; the net's definition; the capacities; the
//! firings under way. The same for a marking loaded into a net that lives
//! and for a restore, at every depth, a subnet's reasons naming its subnet
//! place. A refused load changes nothing, and asks a designer's function
//! nothing an accepted one would not, and nothing twice.
#![cfg(feature = "serde")]

use std::cell::RefCell;

use petritype::{
    BuildError, CommandError, EncapsulatedRefusal, Launch, Lent, Marking, Net, NetBuilder,
    NetError, Params, PathStep, ReadArc, Stepping, TakeArc, Templates,
};
use serde_json::{Map, Value, json};

thread_local! {
    static ASKED: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
    static BUILT: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

/// What was asked of `weight` and which bins were built, since the last look.
fn asked() -> (Vec<i64>, Vec<&'static str>) {
    (ASKED.take(), BUILT.take())
}

fn weight(number: &i64) -> i64 {
    ASKED.with_borrow_mut(|asked| asked.push(*number));
    assert!(*number >= 0, "no weight");
    *number
}

/// A token that carries a net.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Crate {
    name: String,
    bin: Net,
}

impl petritype::Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("bin", &self.bin)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("bin", &mut self.bin)]
    }
    fn duplicate(&self) -> Result<Self, NetError> {
        Ok(Crate {
            name: self.name.clone(),
            bin: self.bin.duplicate()?,
        })
    }
}

/// `Work` waits for its launch; `Slots` has room for `capacity`, if given.
fn lamp(template: &'static str, capacity: Option<u32>) -> Result<Net, BuildError> {
    BUILT.with_borrow_mut(|built| built.push(template));
    let mut b = NetBuilder::new();
    let inbox = b.place::<i64>("In");
    let slots = b.place::<i64>("Slots");
    b.serializable(inbox);
    b.serializable(slots);
    b.port(inbox);
    b.port(slots);
    b.seed(inbox, [1, 2]);
    if let Some(capacity) = capacity {
        b.capacity(slots, capacity);
    }
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("n"),),
        (),
        |_: Lent<i64>| {},
    )
    .waits_for_launch()
    .auto_concurrency(9);
    b.build()
}

fn bay() -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let rack = b.place::<i64>("Rack");
    let gate = b.place::<i64>("Gate");
    b.serializable(rack);
    b.serializable(gate);
    b.capacity(rack, 2);
    b.key(rack, "weight", weight);
    b.port(gate);
    b.seed(rack, [1]);
    b.seed(gate, [1, 2]);
    b.param("heat", 1_i64);
    b.param("share", Share(0.5));
    b.transition(
        "Lift",
        (TakeArc::new(gate).named("n"),),
        (),
        |_: Lent<i64>| {},
    )
    .waits_for_launch()
    .auto_concurrency(9);
    b.build()
}

/// One over the number written: of a 0, infinite, which no save keeps.
#[derive(Debug, Clone)]
struct Share(f64);

impl serde::Serialize for Share {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_f64(if self.0.is_finite() {
            1.0 / self.0
        } else {
            self.0
        })
    }
}

impl<'de> serde::Deserialize<'de> for Share {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Share, D::Error> {
        f64::deserialize(from).map(|parts| Share(1.0 / parts))
    }
}

/// `Shelf` keeps one and has room for two; `Open` reaches the bins a crate
/// carries with no most; `Call` holds `South` at its port.
fn yard(templates: &Templates) -> Result<Net, BuildError> {
    let new = |name: &str| templates.build(name, &Params::new()).expect("it builds");
    let mut b = NetBuilder::new();
    b.exposed();
    b.templates(templates);
    let shelf = b.place::<i64>("Shelf");
    b.serializable(shelf);
    b.capacity(shelf, 2);
    b.minimum(shelf, 1);
    b.key(shelf, "weight", weight);
    b.seed(shelf, [1, 2]);
    b.subnet_place("North", new("Bay"));
    let crates = b.place_nested::<Crate>("Crates");
    b.serializable(crates);
    b.stepping(crates, Stepping::Passive);
    let south = b.subnet_place("South", new("Bay"));
    let gate = b.port_of::<i64>(south, "Gate");
    b.param("speed", 3_i64);
    b.transition(
        "Pick",
        (TakeArc::new(shelf).named("n"),),
        (),
        |_: Lent<i64>| {},
    )
    .waits_for_launch()
    .auto_concurrency(9);
    b.transition(
        "Open",
        (TakeArc::new(crates).reaching(["Slots"]).named("crate"),),
        (),
        |_: Lent<Crate>| {},
    );
    b.transition("Call", (ReadArc::new(gate).named("n"),), (), |_: &i64| {})
        .waits_for_launch()
        .auto_concurrency(9);
    b.build()
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Bin", |_: &Params| lamp("Bin", None));
    templates.register("Tight Bin", |_: &Params| lamp("Tight Bin", Some(3)));
    templates.register("Bay", |_: &Params| bay());
    let inner = templates.clone();
    templates.register("Yard", move |_: &Params| yard(&inner));
    let inner = templates.clone();
    templates.register("Town", move |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        b.templates(&inner);
        b.exposed();
        b.subnet_place("Home", inner.build("Yard", &Params::new()).expect("a yard"));
        b.build()
    });
    templates
}

fn build(name: &str) -> Net {
    templates().build(name, &Params::new()).expect("it builds")
}

/// Fires `transition`, which waits for its launch.
fn reserve(net: &mut Net, transition: &str) {
    let transition = net.transition_named(transition).expect("declared");
    let firing = net.fire_with(transition, Launch::default());
    assert!(firing.expect("it may").expect("one").is_reserved());
}

/// `form` with every key, parameter, switch, stepping rule and subnet's
/// entry that its template asks for and it does not give, at every depth,
/// so that each test here writes what it is about: what a form leaves out
/// is refused, which `a_saved_form_gives_every_parameter_and_switch.rs`
/// holds.
fn complete(form: &mut Value) {
    let (params, switches, subnets): (_, &[&str], &[&str]) = match form["template"].as_str() {
        Some("Bay") => (json!({"heat": 1, "share": 2.0}), &["Lift"], &[]),
        Some("Yard") => {
            let switches = &["Pick", "Open", "Call"];
            (json!({"speed": 3}), switches, &["North", "South"])
        }
        Some("Bin" | "Tight Bin") => (json!({}), &["Work"], &[]),
        _ => return,
    };
    let switches = switches.iter().map(|&name| (name, json!(true))).collect();
    let entry = json!([{"template": "Bay", "marking": {}}]);
    let entries = subnets.iter().map(|&name| (name, entry.clone())).collect();
    let mut rules: Map<String, Value> = subnets
        .iter()
        .map(|&name| (name.to_owned(), json!("inner_first")))
        .collect();
    if form["template"] == "Yard" {
        rules.insert("Crates".to_owned(), json!("passive"));
    }
    for (key, whole) in [
        ("params", params),
        ("switched_on", switches),
        ("stepping", Value::Object(rules)),
        ("marking", entries),
    ] {
        let form = form.as_object_mut().expect("a form");
        let Value::Object(given) = form.entry(key).or_insert(json!({})) else {
            continue;
        };
        for (name, value) in whole.as_object().expect("an object") {
            given.entry(name).or_insert(value.clone());
        }
    }
    complete_within(&mut form["marking"]);
}

/// Every form in `marking`, [`complete`].
fn complete_within(marking: &mut Value) {
    for tokens in marking
        .as_object_mut()
        .into_iter()
        .flat_map(Map::values_mut)
    {
        for token in tokens.as_array_mut().into_iter().flatten() {
            match token.get("bin").is_some() {
                true => complete(&mut token["bin"]),
                false if token.is_object() => complete(token),
                false => {}
            }
        }
    }
}

fn marking(mut places: Value) -> Marking {
    complete_within(&mut places);
    serde_json::from_value(places).expect("a marking")
}

/// A reason's kind, with what it names, after the subnet places it is told
/// within.
fn kind(reason: &(dyn std::error::Error + 'static)) -> String {
    if let Some(reason) = reason.downcast_ref::<CommandError>() {
        return match reason {
            CommandError::Net(reason) => kind(reason),
            CommandError::InvalidParam { param, .. } => format!("InvalidParam {param}"),
            CommandError::NoSuchParamName { name } => format!("NoSuchParamName {name}"),
            CommandError::NoSuchTransitionName { name } => format!("NoSuchTransitionName {name}"),
            CommandError::NotSerializable { name, .. } => format!("NotSerializable {name}"),
            other => panic!("no reason of a load: {other:?}"),
        };
    }
    let Some(reason) = reason.downcast_ref::<NetError>() else {
        return reason.to_string();
    };
    match reason {
        NetError::CannotLoadSubnet { name, source, .. } => format!("{name} > {}", kind(&**source)),
        NetError::InvalidToken { name, .. } => format!("InvalidToken {name}"),
        NetError::SavedFromAnotherTemplate { .. } => reason.to_string(),
        NetError::MalformedSave { what, .. } => format!("MalformedSave {what}"),
        NetError::UnknownPlace { name, .. } => format!("UnknownPlace {name}"),
        NetError::SubnetNotSaved { name, .. } => format!("SubnetNotSaved {name}"),
        NetError::KeyRefused { refused, .. } => format!("KeyRefused {}", refused.name),
        NetError::ReachWithoutMost { reached, .. } => format!("ReachWithoutMost {reached}"),
        NetError::ParamNotSerializable { name, .. } => format!("ParamNotSerializable {name}"),
        NetError::PlaceFull { name, .. } => format!("PlaceFull {name}"),
        NetError::EncapsulatedNet {
            place: None,
            why: EncapsulatedRefusal::Around { net },
            ..
        } => format!("EncapsulatedNet {net}"),
        NetError::InFlight {
            name, firing, path, ..
        } => {
            format!("InFlight {name} {firing} at {}", path.len())
        }
        other => panic!("no reason of a load: {other:?}"),
    }
}

/// The kinds of the reasons a refused load tells, in order.
fn kinds(refusal: &CommandError) -> Vec<String> {
    match refusal {
        CommandError::Net(first) => first.reasons().map(|each| kind(each)).collect(),
        other => vec![kind(other)],
    }
}

fn refused(net: &mut Net, places: Value) -> CommandError {
    net.import_marking(&marking(places)).expect_err("refused")
}

/// What a restore is refused for, in words.
fn restore_refused(mut saved: Value) -> String {
    complete(&mut saved);
    templates().restore(saved).expect_err("refused").to_string()
}

// ----- every step at once, in order, at every depth -------------------------

/// Something wrong at each step and depth.
fn every_fault() -> Value {
    json!({
        "South": [{"template": "Bay", "marking": {"Gate": ["x"]}, "params": {"share": 0.0}}],
        "North": [{
            "template": "Bay",
            "marking": {"Rack": [1, -2, 3]},
            "params": {"heat": "hot"},
            "counts": {"Lift": {"landed": -1, "failed": 0}},
        }],
        "Shelf": ["y", -1, 5, true],
        "Crates": [{"name": "a", "bin": {"template": "Tight Bin", "marking": {}}}],
    })
}

/// Everything a program can see of the yard's marking and knobs.
fn seen(net: &Net) -> (Marking, u64, Vec<String>) {
    let ids = net
        .places()
        .map(|(place, _)| {
            format!(
                "{:?}",
                net.tokens(place).map(|(id, _)| id).collect::<Vec<_>>()
            )
        })
        .collect();
    (
        net.export_marking().expect("a marking"),
        net.state_counter(),
        ids,
    )
}

#[test]
fn a_load_tells_every_reason_at_every_depth_in_the_order_of_a_write() {
    let mut town = build("Town");
    let home = town.place_named("Home").expect("declared");
    let mut b = NetBuilder::new();
    // A net around that is encapsulated.
    b.subnet_place("Town", std::mem::replace(&mut town, build("Bin")));
    let mut around = b.build().expect("a net");
    let place = around.place_named("Town").expect("declared");
    around
        .subnet_scope(place, |town| {
            town.subnet_scope(home, |net| {
                reserve(net, "Pick");
                let south = net.place_named("South").expect("declared");
                net.subnet_scope(south, |south| reserve(south, "Lift"))
                    .expect("free");
                reserve(net, "Call");
                net.record_events(true);
                let before = seen(net);
                let refusal = refused(net, every_fault());
                assert_eq!(
                    kinds(&refusal),
                    [
                        "InvalidToken Shelf",
                        "InvalidToken Shelf",
                        "South > InvalidToken Gate",
                        "KeyRefused Shelf",
                        "North > KeyRefused Rack",
                        "ReachWithoutMost Slots",
                        "North > InvalidParam heat",
                        "South > ParamNotSerializable share",
                        "North > MalformedSave counts",
                        &format!("EncapsulatedNet {}", around_name(&refusal)),
                        "PlaceFull Shelf",
                        "North > PlaceFull Rack",
                        "InFlight Pick 1 at 0",
                        "InFlight Call 2 at 0",
                        "InFlight Lift 1 at 1",
                    ]
                );
                let words = refusal.message_naming(None, None);
                let said: Vec<&str> = words.split("; also, ").collect();
                assert_eq!(said.len(), 15, "{words}");
                assert!(said[0].starts_with("place \"Shelf\": token does not parse as i64: "));
                assert!(
                    said[2].starts_with("in subnet place \"South\": place \"Gate\": token does")
                );
                assert_eq!(
                    said[8],
                    "in subnet place \"North\": counts must be an object of transition name to \
                     {\"landed\": n, \"failed\": n}, not {\"failed\":0,\"landed\":-1} for \"Lift\""
                );
                assert!(said[9].contains(", which is encapsulated, and an import replaces"));
                assert_eq!(
                    said[11],
                    "in subnet place \"North\": place \"Rack\" has a capacity of 2 and holds 1, so \
                     it has room for 1 and not for 2"
                );
                assert_eq!(
                    said[12..],
                    [
                        "firing 1 of transition \"Pick\" is reserved",
                        "firing 2 of transition \"Call\" is reserved",
                        "firing 1 of transition \"Lift\" is reserved in net \"Bay\", the subnet of \
                         place \"South\"",
                    ]
                );
                assert_eq!(seen(net), before, "nothing changed");
                assert_eq!(net.param::<i64>("speed"), Some(&3));
                assert_eq!(net.drain_events().count(), 0, "nor was told");
            })
            .expect("free");
        })
        .expect("free");
}

/// The encapsulated net a refusal names around the net loaded.
fn around_name(refusal: &CommandError) -> String {
    let CommandError::Net(refusal) = refusal else {
        panic!("{refusal:?}");
    };
    refusal
        .reasons()
        .find_map(|each| match each {
            NetError::EncapsulatedNet {
                why: EncapsulatedRefusal::Around { net },
                ..
            } => Some(net.clone()),
            _ => None,
        })
        .expect("a net around")
}

#[test]
fn a_restore_tells_every_reason_in_its_words() {
    let marking = json!({
        "Shelf": [1, 2, 3, "x"],
        "North": [{"template": "Bay", "marking": {"Rack": ["y"]}}],
    });
    let expected = [
        "InvalidToken Shelf",
        "North > InvalidToken Rack",
        "PlaceFull Shelf",
    ];
    assert_eq!(
        kinds(&refused(&mut build("Yard"), marking.clone())),
        expected
    );

    let words = restore_refused(json!({
        "template": "Yard", "marking": marking,
        "params": {"speed": "fast"}, "switched_on": {"Pick": "yes"}, "counts": 3,
    }));
    let said: Vec<&str> = words.split("; also, ").collect();
    assert_eq!(
        said,
        [
            "template \"Yard\": place \"Shelf\": token does not parse as i64: invalid type: string \
             \"x\", expected i64",
            "in subnet place \"North\": place \"Rack\": token does not parse as i64: invalid type: \
             string \"y\", expected i64",
            "parameter \"speed\": value does not parse as i64: invalid type: string \"fast\", \
             expected i64",
            "switched_on must be an object of transition name to boolean, not \"yes\" for \"Pick\"",
            "counts must be an object of transition name to {\"landed\": n, \"failed\": n}",
            "place \"Shelf\" has a capacity of 2 and holds 2, so it has room for 0 and not for 2",
        ]
    );
}

#[test]
fn one_reason_many_times_is_each_in_the_fields_and_three_in_the_words() {
    let refusal = refused(
        &mut build("Yard"),
        json!({"Shelf": ["w"], "North": [{"template": "Bay", "marking": {"Gate": ["a", "b", "c", "d"]}}]}),
    );
    assert_eq!(kinds(&refusal).len(), 5);
    let words = refusal.to_string();
    assert_eq!(words.matches("; also, ").count(), 2, "{words}");
    assert!(
        words.ends_with("string \"b\", expected i64, and 2 more"),
        "{words}"
    );
}

#[test]
fn a_reason_two_subnets_down_names_both_subnet_places() {
    let mut town = build("Town");
    let home = town.place_named("Home").expect("declared");
    town.subnet_scope(home, |yard| {
        let north = yard.place_named("North").expect("declared");
        yard.subnet_scope(north, |bay| reserve(bay, "Lift"))
            .expect("free");
    })
    .expect("free");
    let tight = json!({"name": "a", "bin": {"template": "Tight Bin", "marking": {}}});
    let refusal = refused(
        &mut town,
        json!({"Home": [{"template": "Yard", "marking": {
            "North": [{"template": "Bay", "marking": {"Gate": ["x"]}}],
            "Crates": [tight, tight],
        }}]}),
    );
    assert_eq!(
        kinds(&refusal),
        [
            "Home > North > InvalidToken Gate",
            "Home > ReachWithoutMost Slots",
            "Home > ReachWithoutMost Slots",
            "InFlight Lift 1 at 2",
        ]
    );
    // A subnet's reason leads as a reason of the net's own does.
    assert!(matches!(
        &refusal,
        CommandError::Net(NetError::CannotLoadSubnet { place, name, also, .. })
            if *place == home && name == "Home" && also.len() == 3
    ));
    assert!(refusal.to_string().starts_with(
        "in subnet place \"Home\" (PlaceId(0)): in subnet place \"North\" (PlaceId(1)): place \
         \"Gate\" (PlaceId(1)): token does not parse as i64: "
    ));
    assert!(refusal.message_naming(None, None).starts_with(
        "in subnet place \"Home\": in subnet place \"North\": place \"Gate\": token does not"
    ));
}

// ----- told alone -----------------------------------------------------------

#[test]
fn every_name_that_is_not_there_is_told_alone_at_every_depth() {
    let mut net = build("Yard");
    reserve(&mut net, "Pick");
    let mut fault = every_fault();
    for name in ["Cellar", "Attic", "Loft", "Den"] {
        fault[name] = json!([]);
    }
    fault["North"][0]["marking"]["Roof"] = json!([]);
    fault["South"][0]["params"]["age"] = json!(1);
    fault["South"][0]["switched_on"] = json!({"Fly": true, "Swim": 7});
    fault["South"][0]["counts"] = json!({"Fly": {}});
    asked();
    let refusal = refused(&mut net, fault.clone());
    let names = [
        "UnknownPlace Attic",
        "UnknownPlace Cellar",
        "UnknownPlace Den",
        "UnknownPlace Loft",
        "North > UnknownPlace Roof",
        "South > NoSuchParamName age",
        "South > NoSuchTransitionName Fly",
        "South > NoSuchTransitionName Swim",
    ];
    assert_eq!(kinds(&refusal), names);
    assert_eq!(asked(), (vec![], vec![]), "nothing was asked or built");
    // Each is said, however many there are: a restore has the words alone.
    let words = restore_refused(json!({
        "template": "Yard", "marking": fault, "params": {"colour": 1}, "switched_on": {"Fly": 1},
    }));
    assert_eq!(
        words,
        "template \"Yard\": the net declares no parameter \"colour\"; also, no transition named \"Fly\"; \
         also, no place named \"Attic\"; also, no place named \"Cellar\"; also, no place named \
         \"Den\"; also, no place named \"Loft\"; also, in subnet place \"North\": no place named \
         \"Roof\"; also, in subnet place \"South\": the net declares no parameter \"age\"; also, in subnet \
         place \"South\": no transition named \"Fly\"; also, in subnet place \"South\": no \
         transition named \"Swim\""
    );
}

/// A key that no saved form has, a misspelt one, is a name that is not
/// there: told with them, each, a form's keys before its other names.
#[test]
fn a_key_no_saved_form_has_is_told_with_the_names_that_are_not_there() {
    // Alone: a load of a marking, whose subnet's entry has the key.
    let mut net = build("Yard");
    reserve(&mut net, "Pick");
    let before = seen(&net);
    let north = json!([{"template": "Bay", "marking": {"Rack": ["x"]}, "swiched_on": {}}]);
    let refusal = refused(&mut net, json!({"North": north, "Shelf": ["y"]}));
    assert_eq!(kinds(&refusal), ["North > MalformedSave swiched_on"]);
    assert_eq!(
        refusal.message_naming(None, None),
        "in subnet place \"North\": a saved net has no key \"swiched_on\""
    );
    assert_eq!(seen(&net), before, "nothing changed");

    // Among the other names, at every depth, however many there are; of a
    // form saved from another template the keys are still told, and none of
    // its other names.
    let mut fault = every_fault();
    fault["Attic"] = json!([]);
    fault["North"][0]["marking"]["Roof"] = json!([]);
    for key in ["swiched_on", "Rack", "places", "count"] {
        fault["North"][0][key] = json!({});
    }
    fault["South"][0]["template"] = json!("Bin");
    fault["South"][0]["marking"] = json!({"Loft": []});
    fault["South"][0]["param"] = json!({"age": 1});
    asked();
    assert_eq!(
        kinds(&refused(&mut net, fault.clone())),
        [
            "South > the saved net is a \"Bin\", this net a \"Bay\"",
            "UnknownPlace Attic",
            "North > MalformedSave Rack",
            "North > MalformedSave count",
            "North > MalformedSave places",
            "North > MalformedSave swiched_on",
            "North > UnknownPlace Roof",
            "South > MalformedSave param",
        ]
    );
    assert_eq!(asked(), (vec![], vec![]), "nothing was asked or built");

    // A restore: the form's own keys too, each said.
    let words = restore_refused(json!({
        "template": "Yard", "marking": fault, "params": {"colour": 1}, "a": 1, "b": 1, "c": 1,
        "d": null,
    }));
    assert_eq!(
        words,
        "template \"Yard\": in subnet place \"South\": the saved net is a \"Bin\", this net a \
         \"Bay\"; also, a saved net has no key \"a\"; also, a saved net has no key \"b\"; \
         also, a saved net has no key \"c\"; also, a saved net has no key \"d\"; also, the net declares no parameter \"colour\"; also, no place named \"Attic\"; also, in subnet place \
         \"North\": a saved net has no key \"Rack\"; also, in subnet place \"North\": a saved net \
         has no key \"count\"; also, in subnet place \"North\": a saved net has no key \"places\"; \
         also, in subnet place \"North\": a saved net has no key \"swiched_on\"; also, in subnet \
         place \"North\": no place named \"Roof\"; also, in subnet place \"South\": a saved net has \
         no key \"param\""
    );

    // The net a token carries, which is restored.
    let bin = json!({"template": "Bin", "marking": {"In": ["x"]}, "swiched_on": {}});
    let refusal = refused(&mut net, json!({"Crates": [{"name": "a", "bin": bin}]}));
    assert_eq!(
        kinds(&refusal),
        ["InvalidToken Crates", "InFlight Pick 1 at 0"]
    );
    let words = refusal.message_naming(None, None);
    assert!(
        words.starts_with(
            "place \"Crates\": token does not parse as a_refused_load_tells_every_reason::Crate: \
             template \"Bin\": a saved net has no key \"swiched_on\"; also, firing 1"
        ),
        "{words}"
    );
}

#[test]
fn a_form_saved_from_another_template_is_told_alone_and_none_of_its_names() {
    let mut net = build("Yard");
    let mut fault = every_fault();
    fault["North"][0]["template"] = json!("Bin");
    fault["North"][0]["marking"] = json!({"Roof": []});
    let another = "North > the saved net is a \"Bin\", this net a \"Bay\"";
    let refusal = refused(&mut net, fault.clone());
    assert_eq!(kinds(&refusal), [another]);
    assert_eq!(
        refusal.message_naming(None, None),
        "in subnet place \"North\": the saved net is a \"Bin\", this net a \"Bay\""
    );
    fault["Attic"] = json!([]);
    assert_eq!(
        kinds(&refused(&mut net, fault)),
        [another, "UnknownPlace Attic"]
    );
    assert!(
        restore_refused(json!({"template": "Zeppelin", "marking": 7})).contains("\"Zeppelin\"")
    );
}

// ----- what is given --------------------------------------------------------

#[test]
fn a_malformed_part_is_told_beside_what_else_is_wrong() {
    let entry =
        "the entry of subnet place \"North\" is a list of one, its subnet in its saved form";
    let north = |bay: Value| json!({"North": [bay]});
    for (given, what, words) in [
        (json!({"North": []}), "MalformedSave North", entry),
        (json!({"North": [{}, {}]}), "MalformedSave North", entry),
        (json!({"North": [7]}), "MalformedSave North", entry),
        (
            north(
                json!({"template": 7, "marking": {}, "params": {"heat": 1, "share": 2.0},
                         "switched_on": {"Lift": true}, "stepping": {}}),
            ),
            "North > MalformedSave template",
            "a saved net names the template that rebuilds it",
        ),
        (
            north(json!({"template": "Bay", "marking": null})),
            "North > MalformedSave marking",
            "a marking is an object of place name to list of tokens, not null",
        ),
        (
            north(json!({"template": "Bay", "marking": []})),
            "North > MalformedSave marking",
            "a marking is an object of place name to list of tokens, not an array",
        ),
        (
            north(json!({"template": "Bay", "marking": {"Rack": 5}})),
            "North > MalformedSave Rack",
            "the tokens of \"Rack\" must be a list, not a number",
        ),
        (
            north(json!({"template": "Bay", "marking": {}, "params": []})),
            "North > MalformedSave params",
            "params must be an object",
        ),
        (
            north(json!({"template": "Bay", "marking": {}, "switched_on": null})),
            "North > MalformedSave switched_on",
            "switched_on must be an object of transition name to boolean",
        ),
        (
            north(json!({"template": "Bay", "marking": {}, "counts": {"Lift": {"landed": 1}}})),
            "North > MalformedSave counts",
            "counts must be an object of transition name to {\"landed\": n, \"failed\": n}, not \
             {\"landed\":1} for \"Lift\"",
        ),
        (
            north(json!({"template": "Bay", "marking": {},
                         "counts": {"Lift": {"landed": 1, "failed": 0, "lost": 2}}})),
            "North > MalformedSave counts",
            "counts must be an object of transition name to {\"landed\": n, \"failed\": n}, not \
             {\"failed\":0,\"landed\":1,\"lost\":2} for \"Lift\"",
        ),
    ] {
        let mut net = build("Yard");
        reserve(&mut net, "Pick");
        let refusal = refused(&mut net, given);
        assert_eq!(kinds(&refusal), [what, "InFlight Pick 1 at 0"]);
        let said = refusal.message_naming(None, None);
        let said = said.trim_start_matches("in subnet place \"North\": ");
        assert_eq!(
            said,
            format!("{words}; also, firing 1 of transition \"Pick\" is reserved")
        );
    }
}

#[test]
fn malformed_switches_and_counts_are_two_reasons_in_the_words() {
    let mut templates = Templates::new();
    let names = ["A", "B", "C", "D"];
    templates.register("Four", move |_: &Params| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<i64>("In");
        b.serializable(inbox);
        for name in names {
            b.transition(
                name,
                (TakeArc::new(inbox).named("n"),),
                (),
                |_: Lent<i64>| {},
            );
        }
        b.build()
    });
    let each = |value: Value| -> Value {
        names
            .map(|name| (name, value.clone()))
            .into_iter()
            .collect()
    };
    let saved = json!({
        "template": "Four", "marking": {}, "params": {}, "switched_on": each(json!("no")), "stepping": {}, "counts": each(json!(1)),
    });
    let words = templates.restore(saved).unwrap_err().to_string();
    let said: Vec<&str> = words.split("; also, ").collect();
    assert_eq!(said.len(), 6, "{words}");
    assert!(
        said[2].ends_with("not \"no\" for \"C\", and 1 more"),
        "{words}"
    );
    assert!(said[5].ends_with("not 1 for \"C\", and 1 more"), "{words}");
}

/// A net inside a token is told with all its own reasons, as the one token
/// that does not decode.
#[test]
fn a_net_a_token_carries_is_told_with_all_its_reasons() {
    let refusal = refused(
        &mut build("Yard"),
        json!({"Crates": [{"name": "a", "bin": {
            "template": "Tight Bin", "marking": {"In": ["x"], "Slots": [1, 2, 3, 4]},
        }}]}),
    );
    assert_eq!(
        kinds(&refusal),
        ["InvalidToken Crates"],
        "nor asked for what it carries"
    );
    let words = refusal.to_string();
    assert!(
        words.contains("template \"Tight Bin\": place \"In\": token does not parse as i64")
            && words.contains("; also, place \"Slots\" has a capacity of 3 and holds 0"),
        "{words}"
    );
}

// ----- the definition, the capacities and the firings -----------------------

#[test]
fn a_subnet_with_no_saved_form_and_each_encapsulated_net_around_are_told_together() {
    let mut shed = NetBuilder::new();
    shed.place::<i64>("Tools");
    let mut inner = NetBuilder::new();
    let inbox = inner.place::<i64>("In");
    inner.serializable(inbox);
    inner.subnet_place("Shed", shed.build().unwrap());
    let mut middle = NetBuilder::new();
    let yard = middle.subnet_place("Yard", inner.build().unwrap());
    let mut outer = NetBuilder::new();
    let middle = outer.subnet_place("Middle", middle.build().unwrap());
    let mut outer = outer.build().unwrap();
    outer
        .subnet_scope(middle.id(), |middle| {
            middle
                .subnet_scope(yard.id(), |net| {
                    let refusal = refused(net, json!({"In": ["x"], "Shed": [{"marking": {"Attic": []}}]}));
                    let told = kinds(&refusal);
                    assert_eq!(told.len(), 4, "{told:?}");
                    assert_eq!(told[..2], ["InvalidToken In", "SubnetNotSaved Shed"]);
                    assert!(told[2..].iter().all(|each| each.starts_with("EncapsulatedNet")));
                    assert_ne!(told[2], told[3], "the nearest, then the next");
                    let words = refusal.message_naming(None, None);
                    assert!(
                        words.contains(
                            "; also, subnet place \"Shed\" holds a net built without a template, so \
                             it has no saved form to load; also, net "
                        ),
                        "{words}"
                    );
                })
                .unwrap();
        })
        .unwrap();
}

#[test]
fn a_marking_below_a_minimum_loads_and_a_capacity_counts_what_is_given_alone() {
    let mut net = build("Yard");
    let shelf = net.place_named("Shelf").unwrap();
    net.import_marking(&marking(json!({"Shelf": []})))
        .expect("below its minimum");
    assert_eq!(net.count(shelf), 0);
    net.import_marking(&marking(json!({"Shelf": [1, 2]})))
        .expect("to its capacity");
    reserve(&mut net, "Pick");
    assert_eq!(
        kinds(&refused(&mut net, json!({"Shelf": [1, 2]}))),
        ["InFlight Pick 1 at 0"],
        "what the firing took counts for nothing there"
    );
    let refusal = refused(&mut net, json!({"Shelf": [1, 2, 3]}));
    assert_eq!(kinds(&refusal), ["PlaceFull Shelf", "InFlight Pick 1 at 0"]);
    assert!(matches!(
        &refusal,
        CommandError::Net(NetError::PlaceFull {
            capacity: 2,
            held: 1,
            present: 1,
            adding: 2,
            ..
        })
    ));
}

/// Each firing under way is told: the net's own, then its subnets' level by
/// level, each with those of the nets its tokens carry, also of a token a
/// firing took.
#[test]
fn each_firing_under_way_inside_is_a_reason_of_its_own() {
    let mut net = build("Yard");
    let crates = net.place_ref::<Crate>("Crates").unwrap();
    for name in ["a", "b"] {
        net.put(
            crates,
            Crate {
                name: name.into(),
                bin: build("Bin"),
            },
        );
    }
    let tokens: Vec<_> = net.tokens(crates.id()).map(|(id, _)| id).collect();
    for token in &tokens {
        net.nested_scope(crates.id(), *token, |nets| {
            reserve(nets[0].1, "Work");
            reserve(nets[0].1, "Work");
        })
        .expect("free");
    }
    let south = net.place_named("South").unwrap();
    net.subnet_scope(south, |south| reserve(south, "Lift"))
        .expect("free");
    reserve(&mut net, "Pick");
    let refusal = refused(&mut net, json!({}));
    assert_eq!(
        kinds(&refusal),
        [
            "InFlight Pick 1 at 0",
            "InFlight Work 1 at 1",
            "InFlight Work 2 at 1",
            "InFlight Work 1 at 1",
            "InFlight Work 2 at 1",
            "InFlight Lift 1 at 1",
        ]
    );
    let CommandError::Net(first) = &refusal else {
        unreachable!()
    };
    let at: Vec<_> = first
        .reasons()
        .filter_map(|each| match each {
            NetError::InFlight { path, .. } => match path.first() {
                Some(PathStep::Token { token, .. }) => Some(*token),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(at, [tokens[0], tokens[0], tokens[1], tokens[1]]);
    let words = refusal.message_naming(None, None);
    assert_eq!(
        words,
        format!(
            "transition \"Pick\" is reserved; also, firing 1 of transition \"Work\" is reserved in \
             net \"Bin\", which token {0} at place \"Crates\" carries; also, firing 2 of transition \
             \"Work\" is reserved in net \"Bin\", which token {0} at place \"Crates\" carries, and 3 \
             more",
            tokens[0]
        )
    );
}

/// The places go as they are declared, a subnet's in its place's turn: of a
/// subnet place declared before a place of numbers, the subnet's reason
/// leads.
#[test]
fn a_subnet_declared_first_leads() {
    let mut inner = Templates::new();
    inner.register("Bay", |_: &Params| bay());
    let mut b = NetBuilder::new();
    b.exposed();
    let north = b.subnet_place("North", inner.build("Bay", &Params::new()).unwrap());
    let shelf = b.place::<i64>("Shelf");
    b.serializable(shelf);
    let mut net = b.build().unwrap();
    let refusal = refused(
        &mut net,
        json!({"Shelf": ["x"], "North": [{"template": "Bay", "marking": {"Gate": ["y"]}}]}),
    );
    let CommandError::Net(NetError::CannotLoadSubnet {
        place,
        source,
        also,
        ..
    }) = &refusal
    else {
        panic!("{refusal:?}");
    };
    assert_eq!(*place, north.id());
    assert!(matches!(
        source.downcast_ref::<CommandError>(),
        Some(CommandError::Net(NetError::InvalidToken { name, also, .. }))
            if name == "Gate" && also.is_empty()
    ));
    assert!(matches!(
        &also[..],
        [NetError::InvalidToken { place, also, .. }] if *place == shelf.id() && also.is_empty()
    ));
    assert_eq!(
        refusal.message_naming(None, None),
        "in subnet place \"North\": place \"Gate\": token does not parse as i64: invalid type: \
         string \"y\", expected i64; also, place \"Shelf\": token does not parse as i64: invalid \
         type: string \"x\", expected i64"
    );
}

/// The subnets' firings go level by level, and the nets of a token whole, a
/// net before those inside it.
#[test]
fn the_firings_under_way_are_told_level_by_level() {
    let mut templates = templates();
    let inner = templates.clone();
    templates.register("Street", move |_: &Params| -> Result<Net, BuildError> {
        let new = |name: &str| inner.build(name, &Params::new()).expect("it builds");
        let mut b = NetBuilder::new();
        b.exposed();
        b.templates(&inner);
        b.subnet_place("West", new("Yard"));
        let garage = b.place_nested::<Net>("Garage");
        b.serializable(garage);
        b.stepping(garage, Stepping::Passive);
        b.seed(garage, [new("Town")]);
        b.subnet_place("East", new("Yard"));
        b.build()
    });
    let mut street = templates.build("Street", &Params::new()).unwrap();
    /// `Pick` in a yard, and `Lift` in its `North`.
    fn busy(yard: &mut Net) {
        let north = yard.place_named("North").unwrap();
        yard.subnet_scope(north, |north| reserve(north, "Lift"))
            .unwrap();
        reserve(yard, "Pick");
    }
    for name in ["East", "West"] {
        let place = street.place_named(name).unwrap();
        street.subnet_scope(place, busy).unwrap();
    }
    let garage = street.place_named("Garage").unwrap();
    let (token, _) = street.tokens(garage).next().unwrap();
    street
        .nested_scope(garage, token, |nets| {
            let home = nets[0].1.place_named("Home").unwrap();
            nets[0].1.subnet_scope(home, busy).unwrap();
        })
        .unwrap();
    let refusal = refused(&mut street, json!({}));
    let CommandError::Net(first) = &refusal else {
        panic!("{refusal:?}");
    };
    let told: Vec<(String, Vec<String>)> = first
        .reasons()
        .map(|each| match each {
            NetError::InFlight { name, path, .. } => {
                let mut net = &street;
                let mut way = Vec::new();
                for step in path {
                    let place = step.place();
                    let named = net.places().find(|(id, _)| *id == place);
                    way.push(named.expect("a place").1.name.to_string());
                    net = match step {
                        PathStep::Subnet { place } => net.subnet(*place).expect("a subnet"),
                        PathStep::Token { place, token, .. } => {
                            net.nested(*place, *token).expect("nets")[0].1
                        }
                        other => panic!("no step known: {other:?}"),
                    };
                }
                (name.clone(), way)
            }
            other => panic!("only firings: {other:?}"),
        })
        .collect();
    let at = |name: &str, way: &[&str]| {
        (
            name.to_owned(),
            way.iter()
                .map(|each| (*each).to_owned())
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        told,
        [
            at("Pick", &["West"]),
            at("Pick", &["Garage", "Home"]),
            at("Lift", &["Garage", "Home", "North"]),
            at("Pick", &["East"]),
            at("Lift", &["West", "North"]),
            at("Lift", &["East", "North"]),
        ]
    );
}

// ----- what is asked --------------------------------------------------------

#[test]
fn a_refused_load_asks_what_an_accepted_one_asks_and_nothing_twice() {
    let good = json!({
        "Shelf": [4, 5],
        "North": [{"template": "Bay", "marking": {"Rack": [6]}}],
        "Crates": [{"name": "a", "bin": {"template": "Bin", "marking": {}}}],
    });
    let mut net = build("Yard");
    asked();
    net.import_marking(&marking(good.clone()))
        .expect("it loads");
    let accepted = asked();
    assert_eq!(accepted, (vec![4, 5, 6], vec!["Bin"]));
    let mut bad = good;
    bad["South"] =
        json!([{"template": "Bay", "marking": {"Gate": ["x"]}, "params": {"heat": "hot"}}]);
    refused(&mut net, bad);
    assert_eq!(asked(), accepted);
}

/// A place that is not serializable is told alone, before what is given is
/// looked at, as no load of its net could ever fill it.
#[test]
fn a_place_no_load_could_fill_is_told_alone() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<i64>("In");
    b.serializable(inbox);
    b.place::<i64>("Plain");
    let mut net = b.build().unwrap();
    assert_eq!(
        kinds(&refused(&mut net, json!({"In": ["x"]}))),
        ["NotSerializable Plain"]
    );
    assert_eq!(
        kinds(&refused(&mut net, json!({"In": ["x"], "Attic": []}))),
        ["UnknownPlace Attic"]
    );
}
