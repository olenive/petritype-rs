//! A saved net with a quantitative place is loaded with its number as the
//! save gives it, to the last bit where its text is read exactly
//! (`json_from_text`): by `Templates::restore`, by `Net::import_marking`, in a
//! subnet and in a net a token carries. A load that is refused changes
//! nothing. How each entry is judged is in the library's own tests
//! (`src/load.rs`).

use petritype::serde_json::{Value, json, to_string, to_value};
use petritype::{
    AnyAmount, AnyLevel, Command, Event, Marking, Net, NetBuilder, NetError, Parameter, Params,
    PlaceId, Reach, TakeArc, Templates, json_from_text,
};

type BoxedError = Box<dyn std::error::Error + Send + Sync>;

/// `Keg`, a port, of 0 to 2 litres, its orders and its till, of 5 to 30.
fn cellar(_: &Params) -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place::<f64>("Keg");
    b.seed_amount(keg, 1.5);
    b.capacity(keg, 2.0);
    b.absolute_tolerance(keg, 1e-9);
    b.port(keg);
    let orders = b.place::<String>("Orders");
    b.serializable(orders);
    b.seed(orders, ["ale".to_owned()]);
    let till = b.quantitative_place::<i64>("Till");
    b.seed_amount(till, 20);
    b.capacity(till, 30);
    b.minimum(till, 5);
    b.exposed();
    b.build()
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("a cellar", cellar);
    let cellars = templates.clone();
    templates.register("a tavern", move |params: &Params| {
        let mut b = NetBuilder::new();
        b.subnet_place("Cellar", cellars.build("a cellar", params)?);
        b.exposed();
        Ok::<_, BoxedError>(b.build()?)
    });
    let cellars = templates.clone();
    templates.register("a street", move |params: &Params| {
        let mut b = NetBuilder::new();
        let place = b.place_nested::<Net>("Cellars");
        b.serializable(place);
        b.templates(&cellars);
        b.seed(place, [cellars.build("a cellar", params)?]);
        Ok::<_, BoxedError>(b.build()?)
    });
    templates
}

fn of(template: &str) -> Net {
    let built = templates().build(template, &Params::new());
    built.expect("a net")
}

const FIRST: PlaceId = PlaceId::new(0);

/// The numbers of a cellar, the real one as its bits.
fn numbers(cellar: &Net) -> (u64, i64) {
    let level = |name| cellar.any_level(cellar.place_named(name).expect("a place"));
    match (level("Keg"), level("Till")) {
        (Some(AnyLevel::Real(keg)), Some(AnyLevel::Whole(till))) => {
            (keg.amount.to_bits(), till.amount)
        }
        other => panic!("{other:?}"),
    }
}

fn set(cellar: &mut Net, name: &str, amount: AnyAmount) {
    let place = cellar.place_named(name).expect("a place");
    let net = None;
    cellar
        .apply(Command::SetAmount { place, amount, net })
        .expect("done");
}

/// A number that `serde_json` reads a last digit off.
const HARD: f64 = 1.754_621_790_330_662_7;

/// `net` saved as text, read and restored.
fn through_text(net: &Net) -> Net {
    let text = to_string(&net.to_json().expect("a form")).expect("JSON");
    let form = json_from_text(&text).expect("a form");
    templates().restore(form).expect("restored")
}

#[test]
fn a_net_is_restored_from_its_text_with_each_number_to_the_last_bit() {
    let mut form = of("a cellar").to_json().expect("a form");
    for keg in [HARD, 0.1 + 0.2, f64::from_bits(1), 2.0, 0.0] {
        // Below its minimum too: it is loaded as it stands.
        for till in [30, 0] {
            form["marking"]["Keg"] = json!(keg);
            form["marking"]["Till"] = json!(till);
            let net = templates().restore(form.clone()).expect("restored");
            for net in [through_text(&net), net] {
                assert_eq!(numbers(&net), (keg.to_bits(), till));
                assert_eq!(net.to_json().expect("a form"), form);
                assert_eq!(net.state_counter(), 0);
            }
        }
    }
}

/// A whole number written `-0` is 0, in a net's saved form and in that of one
/// a token carries; at a real place it is 0 too, with no sign.
#[test]
fn a_form_that_writes_minus_0_gives_0() {
    let form = of("a cellar").to_json().expect("a form").to_string();
    let form = form.replace("\"Till\":20", "\"Till\":-0");
    let form = form.replace("\"Keg\":1.5", "\"Keg\":-0");
    assert_eq!(form.matches(":-0").count(), 2, "{form}");
    let read = json_from_text(&form).expect("a form");
    let net = templates().restore(read).expect("restored");
    assert_eq!(numbers(&net), (0.0_f64.to_bits(), 0));

    let marking = format!(r#"{{"Cellars": [{form}]}}"#);
    let read = json_from_text(&marking).expect("JSON");
    let marking: Marking = petritype::serde_json::from_value(read).expect("a marking");
    let mut street = of("a street");
    street.import_marking(&marking).expect("loaded");
    assert_eq!(numbers(carried(&street)), (0.0_f64.to_bits(), 0));

    // With a fraction it is no whole number, as before.
    let real = form.replace("\"Till\":-0", "\"Till\":-0.0");
    let read = json_from_text(&real).expect("a form");
    assert!(templates().restore(read).is_err());
}

#[test]
fn a_subnet_s_numbers_are_restored_with_the_net_around_it() {
    let mut net = of("a tavern");
    net.subnet_scope(FIRST, |cellar| {
        set(cellar, "Keg", AnyAmount::Real(HARD));
        set(cellar, "Till", AnyAmount::Whole(7));
    })
    .expect("nothing holds it");
    let restored = through_text(&net);
    let inside = restored.subnet(FIRST).expect("the cellar");
    assert_eq!(numbers(inside), (HARD.to_bits(), 7));
}

/// The one cellar that is a token of a street.
fn carried(street: &Net) -> &Net {
    let (token, _) = street.tokens(FIRST).next().expect("the cellar");
    street.nested(FIRST, token).expect("its nets")[0].1
}

#[test]
fn a_net_a_token_carries_is_loaded_with_its_numbers() {
    let mut street = of("a street");
    let mut form: Value = to_value(street.export_marking().expect("a marking")).expect("JSON");
    assert_eq!(form["Cellars"][0]["marking"]["Keg"], json!(1.5));
    form["Cellars"][0]["marking"]["Keg"] = json!(HARD);
    form["Cellars"][0]["marking"]["Till"] = json!(6);
    let text = to_string(&form).expect("JSON");
    let read = json_from_text(&text).expect("JSON");
    let marking: Marking = petritype::serde_json::from_value(read).expect("a marking");
    street.import_marking(&marking).expect("loaded");
    assert_eq!(numbers(carried(&street)), (HARD.to_bits(), 6));

    // A duplicate is made from the token's saved form.
    let copy = street.duplicate().expect("a duplicate");
    assert_eq!(numbers(carried(&copy)), (HARD.to_bits(), 6));
    let restored = through_text(&street);
    assert_eq!(numbers(carried(&restored)), (HARD.to_bits(), 6));
}

#[test]
fn a_marking_alone_sets_every_number_and_tells_it_once() {
    let mut net = of("a tavern");
    net.record_events(true);
    let form = json!({"Cellar": [{
        "template": "a cellar", "params": {}, "switched_on": {}, "stepping": {}, "counts": {},
        "marking": {"Keg": HARD, "Till": 8},
    }]});
    let marking: Marking = petritype::serde_json::from_value(form).expect("a marking");
    net.import_marking(&marking).expect("loaded");
    let inside = net.subnet(FIRST).expect("the cellar");
    assert_eq!(numbers(inside), (HARD.to_bits(), 8));
    assert_eq!(inside.count(PlaceId::new(1)), 0, "left out, so empty");
    let told: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(told[..], [Event::Subnet { .. }, Event::Resynced]),
        "{told:?}"
    );
}

#[test]
fn a_load_that_is_refused_changes_nothing_and_tells_every_number() {
    let mut net = of("a cellar");
    let before = net.to_json().expect("a form");
    let mut form = before.clone();
    form["marking"] = json!({"Keg": 2.0_f64.next_up(), "Till": 31});
    let words = "place \"Keg\" has a capacity of 2.0, and 2.0000000000000004 is above it; also, \
                 place \"Till\" has a capacity of 30, and 31 is above it";
    let refused = templates().restore(form.clone()).expect_err("over each");
    let said = refused.to_string();
    assert!(said.contains(words), "{said}");
    let marking = petritype::serde_json::from_value::<Marking>(form["marking"].clone());
    let refused = net
        .import_marking(&marking.expect("a marking"))
        .expect_err("over each");
    assert_eq!(refused.message_naming(None, None), words);
    assert_eq!(net.to_json().expect("a form"), before);
}

/// What a firing reserved took is saved as there, and what it puts as not yet
/// come; no marking is loaded while it is under way.
#[test]
fn a_firing_under_way_is_saved_as_not_begun_and_holds_a_load_back() {
    let mut templates = Templates::new();
    templates.register("a still", |_: &Params| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, 1.5);
        let flask = b.quantitative_place::<f64>("Flask");
        b.transition("Distil", (), (), || ())
            .amount_arc(vat.take(0.5).named("mash"))
            .amount_arc(flask.put(0.25).named("spirit"))
            .waits_for_launch();
        b.exposed();
        b.build()
    });
    let mut net = templates.build("a still", &Params::new()).expect("a still");
    let distil = net.transition_named("Distil").expect("Distil");
    net.fire(distil).expect("enabled").expect("reserved");
    let marking = net.export_marking().expect("a marking");
    let written = to_value(&marking).expect("JSON");
    assert_eq!(written, json!({"Vat": 1.5, "Flask": 0.0}));
    let restored = templates.restore(net.to_json().expect("a form"));
    let restored = restored.expect("restored").export_marking();
    assert_eq!(
        to_value(restored.expect("a marking")).expect("JSON"),
        written
    );
    let refused = net.import_marking(&marking).expect_err("it is reserved");
    assert_eq!(
        refused.message_naming(None, None),
        "transition \"Distil\" is reserved"
    );
}

/// Together, as they are loaded: the limits of an amount that two parameters
/// give fit each other, though neither fits the other's old value.
#[test]
fn a_load_judges_the_limits_of_an_amount_by_every_parameter_together() {
    let mut templates = Templates::new();
    templates.register("a tap", |_: &Params| {
        let mut b = NetBuilder::new();
        b.param("least", 1.0_f64);
        b.param("most", 2.0_f64);
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, 50.0);
        let arc = vat.take_named("extent");
        let arc = arc.at_least(Parameter::named("least"));
        b.transition_no_function("Run")
            .amount_arc(arc.at_most(Parameter::named("most")).named("vat"))
            .binding_function(petritype::BindingFunction::as_much_as_fits("extent"));
        b.exposed();
        b.build()
    });
    let net = templates.build("a tap", &Params::new()).expect("a tap");
    let mut form = net.to_json().expect("a form");
    form["built_with"] = form["params"].clone();
    form["params"] = json!({"least": 10.0, "most": 20.0});
    let mut restored = templates.restore(form.clone()).expect("they fit together");
    let run = restored.transition_named("Run").expect("Run");
    restored.fire(run).expect("enabled");
    let left = restored.export_marking().expect("a marking");
    assert_eq!(to_value(left).expect("JSON"), json!({"Vat": 30.0}));
    form["params"] = json!({"least": 20.0, "most": 10.0});
    let refused = templates.restore(form).expect_err("they do not");
    assert!(refused.to_string().contains("\"vat\""), "{refused}");
}

/// A net that no arc may be handed is refused by a load as by any other way in.
#[test]
fn a_net_whose_amount_an_arc_reaches_is_refused_as_it_is_loaded() {
    let mut templates = templates();
    let cellars = templates.clone();
    templates.register("a yard", move |_: &Params| {
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.serializable(yard);
        b.templates(&cellars);
        let out = b.place_nested::<Net>("Out");
        b.serializable(out);
        b.transition(
            "Load",
            (TakeArc::new(yard)
                .reaching([Reach::from("Keg")])
                .named("cellar"),),
            (out.named("out").passing_on("cellar"),),
            |cellar: petritype::Lent<Net>| (cellar.pass_on(),),
        );
        b.build()
    });
    let mut yard = templates.build("a yard", &Params::new()).expect("a yard");
    let cellar = of("a cellar").to_json().expect("a form");
    let marking = petritype::serde_json::from_value::<Marking>(json!({"Yard": [cellar]}));
    let refused = yard
        .import_marking(&marking.expect("a marking"))
        .expect_err("it is reached");
    assert!(
        matches!(
            &refused,
            petritype::CommandError::Net(NetError::ReachesAnAmount { reached, .. }) if reached == "Keg"
        ),
        "{refused}"
    );
    assert_eq!(yard.count(FIRST), 0);
}

/// A form gives the least of a batch its net is built with: a net loaded, and
/// one that arrives in a token, are refused as one built is.
#[test]
fn a_net_whose_batch_would_move_an_amount_past_the_range_is_refused_as_it_is_loaded() {
    let mut templates = Templates::new();
    templates.register("a press", |params: &Params| {
        let mut b = NetBuilder::new();
        let least = params.get("least").and_then(Value::as_u64).unwrap_or(1);
        b.param("least", least);
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 7);
        b.transition_no_function("Bottle")
            .amount_arc(vat.take(1 << 62).named("syrup"))
            .batch_at_least(u32::try_from(least).expect("a small number"));
        b.build()
    });
    let presses = templates.clone();
    templates.register("a yard", move |_: &Params| {
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.serializable(yard);
        b.templates(&presses);
        b.build()
    });
    let press = templates.build("a press", &Params::new()).expect("a press");
    let form = |least: u64| {
        let mut form = press.to_json().expect("a form");
        form["params"]["least"] = json!(least);
        form["built_with"] = json!({"least": least});
        form
    };
    let arrives = |least: u64| {
        let mut yard = templates.build("a yard", &Params::new()).expect("a yard");
        let marking = petritype::serde_json::from_value::<Marking>(json!({"Yard": [form(least)]}));
        yard.import_marking(&marking.expect("a marking"))
            .map(|()| yard.count(FIRST))
    };
    assert_eq!(arrives(1).expect("one time is no more than the range"), 1);
    assert!(templates.restore(form(1)).is_ok());
    let why = "the amount is 4611686018427387904 each time, past 9223372036854775807, the end of \
               the range of a whole number, at its least of 2 times: no firing could take it";
    let loaded = templates.restore(form(2)).expect_err("refused").to_string();
    let arrived = arrives(2).expect_err("refused").to_string();
    for refused in [loaded, arrived] {
        assert!(refused.contains(why), "{refused}");
    }
}
