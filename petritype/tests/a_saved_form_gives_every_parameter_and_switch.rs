//! A saved form never takes a value from the template
//! (`rules/from-outside.md` 13), which may have changed since the save: it
//! gives its marking, every parameter its net declares, the switch of every
//! transition, every place that holds nets and an entry for every subnet place,
//! which gives its template too. One that leaves any out is refused with
//! everything it leaves out, at every depth, told alone with the other
//! names that do not fit, and nothing changes. The same for a restore, a
//! subnet place's entry in a marking and a net a token carries. Any other
//! place left out loads empty, and a transition left out of the counts has
//! none.
#![cfg(feature = "serde")]

use petritype::{
    BuildError, CommandError, Lent, Marking, Net, NetBuilder, NetError, Params, PlaceRef, TakeArc,
    Templates,
};
use serde_json::{Value, json};

fn pump(b: &mut NetBuilder, name: &str, inbox: PlaceRef<i64>) {
    let input = (TakeArc::new(inbox).named("n"),);
    b.transition(name, input, (), |_: Lent<i64>| {});
}

fn numbers(b: &mut NetBuilder) -> PlaceRef<i64> {
    let inbox = b.place::<i64>("In");
    b.serializable(inbox);
    inbox
}

fn kiln() -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let inbox = numbers(&mut b);
    b.port(inbox);
    pump(&mut b, "Fire", inbox);
    pump(&mut b, "Cool", inbox);
    b.param("heat", 900_i64);
    b.param("hours", 8_i64);
    b.build()
}

fn pottery(templates: &Templates) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    b.exposed();
    b.templates(templates);
    let inbox = numbers(&mut b);
    b.seed(inbox, [1]);
    b.subnet_place("Kiln", built(templates, "Kiln"));
    let crates = b.place_nested::<Net>("Crates");
    b.serializable(crates);
    b.autonomous(crates, false);
    pump(&mut b, "Throw", inbox);
    pump(&mut b, "Glaze", inbox);
    b.param("clay", "red".to_owned());
    b.build()
}

/// Two subnets, one with a subnet of its own.
fn yard(templates: &Templates) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    b.exposed();
    b.subnet_place("Pottery", built(templates, "Pottery"));
    b.subnet_place("Shed", built(templates, "Kiln"));
    b.build()
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Kiln", |_: &Params| kiln());
    let inner = templates.clone();
    templates.register("Pottery", move |_: &Params| pottery(&inner));
    let inner = templates.clone();
    templates.register("Yard", move |_: &Params| yard(&inner));
    templates
}

fn built(templates: &Templates, name: &str) -> Net {
    templates.build(name, &Params::new()).expect("it builds")
}

fn build(name: &str) -> Net {
    built(&templates(), name)
}

/// The saved form of the net `name`, whole.
fn whole(name: &str) -> Value {
    build(name).to_json().expect("a save")
}

/// `form` without what `pointer` leads to.
fn without(mut form: Value, pointer: &str) -> Value {
    let (at, last) = pointer.rsplit_once('/').expect("a pointer");
    let at = form.pointer_mut(at).and_then(Value::as_object_mut);
    at.expect("an object").remove(last).expect("it was there");
    form
}

/// Why `form` is not restored, a text for each reason.
fn restore_refused(form: &Value) -> Vec<String> {
    let words = templates().restore(form.clone()).expect_err("refused");
    let words = words.to_string();
    let (_, reasons) = words.split_once("\": ").expect("the template first");
    reasons.split("; also, ").map(str::to_owned).collect()
}

fn marking(form: &Value) -> Marking {
    serde_json::from_value(form["marking"].clone()).expect("a marking")
}

/// Every part left out that `refusal` tells, by the subnet places its form
/// is inside.
fn missing(refusal: &CommandError) -> Vec<(String, &'static str, Vec<String>)> {
    fn one(reason: &NetError, within: &str) -> (String, &'static str, Vec<String>) {
        match reason {
            NetError::CannotLoadSubnet { name, source, .. } => {
                let Some(CommandError::Net(inner)) = source.downcast_ref() else {
                    panic!("nothing left out: {reason:?}");
                };
                one(inner, &format!("{within}/{name}"))
            }
            NetError::IncompleteSave { part, missing, .. } => {
                (within.to_owned(), *part, missing.clone())
            }
            other => panic!("nothing left out: {other:?}"),
        }
    }
    let CommandError::Net(first) = refusal else {
        panic!("a name that is not there: {refusal:?}");
    };
    first.reasons().map(|each| one(each, "")).collect()
}

const IN_KILN: &str = "in subnet place \"Kiln\": ";

#[test]
fn a_form_that_leaves_something_out_is_refused_and_changes_nothing() {
    let entry = "/marking/Kiln/0";
    let short = [
        (
            "/params",
            vec![
                "the saved net leaves out \"params\"",
                "the saved net gives no parameter \"clay\"",
            ],
        ),
        (
            "/marking",
            vec![
                "the saved net leaves out \"marking\"",
                "the saved net gives no entry for subnet place \"Kiln\"",
            ],
        ),
        (
            "/switched_on",
            vec![
                "the saved net leaves out \"switched_on\"",
                "the saved net gives no switch for transition \"Throw\", \"Glaze\"",
            ],
        ),
        (
            "/params/clay",
            vec!["the saved net gives no parameter \"clay\""],
        ),
        (
            "/switched_on/Glaze",
            vec!["the saved net gives no switch for transition \"Glaze\""],
        ),
        (
            "/marking/Kiln",
            vec!["the saved net gives no entry for subnet place \"Kiln\""],
        ),
    ];
    for (pointer, words) in short {
        assert_eq!(
            restore_refused(&without(whole("Pottery"), pointer)),
            words,
            "{pointer}"
        );
    }

    type Missing<'a> = (&'static str, &'a [&'a str]);
    let short: [(&str, &[&str], &[Missing<'_>]); 5] = [
        (
            "/params",
            &[
                "the saved net leaves out \"params\"",
                "the saved net gives no parameter \"heat\", \"hours\"",
            ],
            &[("keys", &["params"]), ("params", &["heat", "hours"])],
        ),
        (
            "/params/hours",
            &["the saved net gives no parameter \"hours\""],
            &[("params", &["hours"])],
        ),
        (
            "/switched_on/Fire",
            &["the saved net gives no switch for transition \"Fire\""],
            &[("switched_on", &["Fire"])],
        ),
        (
            "/template",
            &["the saved net leaves out \"template\""],
            &[("keys", &["template"])],
        ),
        (
            "/marking",
            &["the saved net leaves out \"marking\""],
            &[("keys", &["marking"])],
        ),
    ];
    for (pointer, words, fields) in short {
        let form = without(whole("Pottery"), &format!("{entry}{pointer}"));
        let words: Vec<String> = words
            .iter()
            .map(|each| format!("{IN_KILN}{each}"))
            .collect();
        assert_eq!(restore_refused(&form), words, "{pointer}");
        // A marking holds its subnets' forms.
        let mut net = build("Pottery");
        net.record_events(true);
        let refusal = net.import_marking(&marking(&form)).expect_err("refused");
        assert_eq!(refusal.message_naming(None, None), words.join("; also, "));
        let fields: Vec<_> = fields
            .iter()
            .map(|&(part, names)| {
                let names = names.iter().map(|&name| name.to_owned()).collect();
                ("/Kiln".to_owned(), part, names)
            })
            .collect();
        assert_eq!(missing(&refusal), fields, "{pointer}");
        assert_eq!(net.to_json().unwrap(), whole("Pottery"), "{pointer}");
        assert_eq!((net.state_counter(), net.drain_events().count()), (0, 0));
    }
}

/// With them, a token that does not decode is not told: it is of a later
/// step.
#[test]
fn everything_left_out_at_every_depth_is_told_after_the_names_that_are_not_there() {
    let form = json!({
        "template": "Pottery",
        "marking": {
            "Kiln": [{"params": {"heat": 900, "size": 2}}],
            "Attic": ["never read"], "Crates": ["never read"],
        },
        "switched_on": {"Throw": true, "Dry": true},
        "extra": 1,
    });
    let kiln = |words: &str| format!("{IN_KILN}{words}");
    assert_eq!(
        restore_refused(&form),
        [
            "a saved net has no key \"extra\"".to_owned(),
            "no transition named \"Dry\"".to_owned(),
            "no place named \"Attic\"".to_owned(),
            kiln("the net declares no parameter \"size\""),
            "the saved net leaves out \"params\", \"autonomous\"".to_owned(),
            "the saved net gives no parameter \"clay\"".to_owned(),
            "the saved net gives no switch for transition \"Glaze\"".to_owned(),
            "the saved net does not say whether nets are autonomous in place \"Kiln\", \"Crates\""
                .to_owned(),
            kiln(
                "the saved net leaves out \"template\", \"marking\", \"switched_on\", \"autonomous\"",
            ),
            kiln("the saved net gives no parameter \"hours\""),
            kiln("the saved net gives no switch for transition \"Fire\", \"Cool\""),
        ]
    );
    // Of a marking, the name that is not there leads and tells the others.
    let refusal = build("Pottery").import_marking(&marking(&form));
    let Err(CommandError::Net(NetError::UnknownPlace { name, also })) = refusal else {
        panic!("{refusal:?}");
    };
    assert_eq!((name.as_str(), also.len()), ("Attic", 4));
}

#[test]
fn a_form_of_another_template_is_told_with_what_is_left_out_elsewhere_and_its_own_keys() {
    let mut form = without(whole("Pottery"), "/params/clay");
    form["marking"]["Kiln"] = json!([{"template": "Oven", "marking": {}, "params": {}}]);
    assert_eq!(
        restore_refused(&form),
        [
            &format!("{IN_KILN}the saved net is a \"Oven\", this net a \"Kiln\""),
            "the saved net gives no parameter \"clay\"",
            &format!("{IN_KILN}the saved net leaves out \"switched_on\", \"autonomous\""),
        ]
    );
}

#[test]
fn many_left_out_are_three_in_the_words_and_all_in_the_fields() {
    let pumps: Vec<String> = (0..5).map(|number| format!("Pump {number}")).collect();
    let mut templates = Templates::new();
    let names = pumps.clone();
    templates.register("Works", move |_: &Params| {
        let mut b = NetBuilder::new();
        let inbox = numbers(&mut b);
        for name in &names {
            pump(&mut b, name, inbox);
        }
        for name in ["d", "c", "b", "a"] {
            b.param(name, 1_i64);
        }
        b.build()
    });
    let mut b = NetBuilder::new();
    b.subnet_place("Works", built(&templates, "Works"));
    let mut net = b.build().expect("a net");
    let short = json!({"marking": {"Works": [
        {"template": "Works", "marking": {}, "params": {}, "switched_on": {}, "autonomous": {}},
    ]}});
    let refusal = net.import_marking(&marking(&short)).expect_err("refused");
    assert_eq!(
        refusal.message_naming(None, None),
        "in subnet place \"Works\": the saved net gives no parameter \"d\", \"c\", \"b\", and 1 \
         more; also, in subnet place \"Works\": the saved net gives no switch for transition \
         \"Pump 0\", \"Pump 1\", \"Pump 2\", and 2 more"
    );
    let within = "/Works".to_owned();
    let params = ["d", "c", "b", "a"].map(str::to_owned).to_vec();
    assert_eq!(
        missing(&refusal),
        [
            (within.clone(), "params", params),
            (within, "switched_on", pumps)
        ]
    );
}

#[test]
fn a_net_that_declares_nothing_still_gives_every_key() {
    let mut templates = Templates::new();
    templates.register("Bare", |_: &Params| {
        let mut b = NetBuilder::new();
        numbers(&mut b);
        b.build()
    });
    let refused = |form: Value| templates.restore(form).expect_err("refused").to_string();
    assert_eq!(
        refused(json!({"template": "Bare"})),
        "template \"Bare\": the saved net leaves out \"marking\", \"params\", \"switched_on\", \
         \"autonomous\""
    );
    assert_eq!(
        refused(json!({"template": "Bare", "marking": {}})),
        "template \"Bare\": the saved net leaves out \"params\", \"switched_on\", \"autonomous\""
    );
    let bare = json!({"template": "Bare", "marking": {}, "params": {}, "switched_on": {}, "autonomous": {}});
    assert!(templates.restore(bare).is_ok());
}

#[test]
fn a_part_that_is_malformed_is_told_as_malformed_and_not_as_left_out() {
    for (part, words) in [
        ("marking", "a marking is an object of place name to list"),
        ("params", "params must be an object"),
        ("switched_on", "switched_on must be an object"),
    ] {
        let mut form = whole("Pottery");
        form[part] = Value::Null;
        let refused = restore_refused(&form);
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].starts_with(words), "{refused:?}");
    }
    // A subnet's entry too, which is there, and is no form.
    let mut form = whole("Pottery");
    form["marking"]["Kiln"] = json!([]);
    let refused = restore_refused(&form);
    assert!(
        refused[0].starts_with("the entry of subnet place \"Kiln\""),
        "{refused:?}"
    );
}

#[test]
fn an_entry_whose_template_is_null_leaves_it_out() {
    let mut form = whole("Pottery");
    form["marking"]["Kiln"][0]["template"] = Value::Null;
    assert_eq!(
        restore_refused(&form),
        [format!("{IN_KILN}the saved net leaves out \"template\"")]
    );
}

#[test]
fn a_subnet_place_left_out_at_any_depth_is_told_with_the_rest() {
    let mut form = whole("Yard");
    for pointer in [
        "/marking/Shed",
        "/marking/Pottery/0/marking/Kiln",
        "/params",
    ] {
        form = without(form, pointer);
    }
    let inside =
        "in subnet place \"Pottery\": the saved net gives no entry for subnet place \"Kiln\"";
    assert_eq!(
        restore_refused(&form),
        [
            "the saved net leaves out \"params\"",
            "the saved net gives no entry for subnet place \"Shed\"",
            inside,
        ]
    );
    // A marking alone may leave `Shed` out; the form it holds may not.
    let refusal = build("Yard").import_marking(&marking(&form));
    let refusal = refusal.expect_err("refused");
    assert_eq!(refusal.message_naming(None, None), inside);
    assert_eq!(
        missing(&refusal),
        [("/Pottery".to_owned(), "marking", vec!["Kiln".to_owned()])]
    );
}

/// A subnet no template built has no saved form to give, so the load is
/// refused for that.
#[test]
fn a_subnet_with_no_saved_form_is_not_one_left_out() {
    let mut templates = Templates::new();
    templates.register("Shop", |_: &Params| {
        let mut b = NetBuilder::new();
        b.subnet_place("Kiln", kiln()?);
        b.build()
    });
    let form = json!({
        "template": "Shop", "marking": {}, "params": {}, "switched_on": {},
        "autonomous": {"Kiln": true},
    });
    let refused = templates.restore(form).expect_err("refused").to_string();
    assert_eq!(
        refused,
        "template \"Shop\": subnet place \"Kiln\" holds a net built without a template, so it has \
         no saved form to load"
    );
}

#[test]
fn a_subnet_place_left_out_of_a_marking_alone_is_emptied_and_keeps_its_parameters_and_switches() {
    let mut net = build("Pottery");
    let place = net.place_named("Kiln").expect("declared");
    net.subnet_scope(place, |kiln| {
        let inbox = kiln.place_ref::<i64>("In").expect("numbers");
        kiln.put(inbox, 7);
        kiln.set_param("heat", 5_i64).expect("a value");
        let cool = kiln.transition_named("Cool").expect("declared");
        kiln.switch_off(cool).expect("declared");
    })
    .expect("free");
    net.import_marking(&Marking::new()).expect("a marking");
    let saved = net.to_json().expect("a save");
    assert_eq!(saved["marking"]["In"], json!([]));
    assert_eq!(saved["params"], json!({"clay": "red"}));
    let kiln = &saved["marking"]["Kiln"][0];
    assert_eq!(kiln["marking"], json!({"In": []}));
    assert_eq!(kiln["params"], json!({"heat": 5, "hours": 8}));
    assert_eq!(kiln["switched_on"], json!({"Fire": true, "Cool": false}));
}

#[test]
fn a_whole_form_loads_and_so_does_one_without_counts_or_a_place() {
    let restore = |form: Value| templates().restore(form).expect("it loads");
    let again = |net: Net| net.to_json().expect("a save");
    assert_eq!(again(restore(whole("Yard"))), whole("Yard"));
    let mut form = whole("Pottery");
    for pointer in [
        "/counts",
        "/marking/In",
        "/marking/Crates",
        "/marking/Kiln/0/counts",
        "/marking/Kiln/0/marking/In",
    ] {
        form = without(form, pointer);
    }
    let mut empty = whole("Pottery");
    empty["marking"]["In"] = json!([]);
    assert_eq!(again(restore(form)), empty);
}

#[test]
fn a_net_a_token_carries_is_refused_and_tells_what_it_leaves_out() {
    for (pointer, words) in [
        (
            "/params",
            "the saved net leaves out \"params\"; also, the saved net gives no parameter \"heat\", \
             \"hours\"",
        ),
        ("/marking", "the saved net leaves out \"marking\""),
        (
            "/switched_on/Cool",
            "the saved net gives no switch for transition \"Cool\"",
        ),
    ] {
        let mut net = build("Pottery");
        let carried = without(whole("Kiln"), pointer);
        let given = json!({"marking": {"Crates": [carried]}});
        let refusal = net.import_marking(&marking(&given)).expect_err("refused");
        assert!(
            matches!(&refusal, CommandError::Net(NetError::InvalidToken { also, .. }) if also.is_empty()),
            "{refusal:?}"
        );
        let said = refusal.message_naming(None, None);
        assert!(
            said.ends_with(&format!(": template \"Kiln\": {words}")),
            "{said}"
        );
        assert_eq!(net.to_json().unwrap(), whole("Pottery"), "nothing changed");
    }
}
