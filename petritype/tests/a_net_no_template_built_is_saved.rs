//! A net that the program built itself, by `NetBuilder` and no template, is
//! saved: its form names no template and is otherwise the form a net of a
//! template has (`rules/from-outside.md` 10). A net inside a token or in a
//! subnet place still needs one, since no restore could build it.

use petritype::{
    CommandError, Lent, Net, NetBuilder, NetError, Params, Stepping, TakeArc, Templates,
};
use serde_json::{Value, json};

/// A token that carries a net.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Bus {
    name: String,
    cabin: Net,
}

impl petritype::Nested for Bus {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cabin", &self.cabin)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cabin", &mut self.cabin)]
    }
}

/// A token that owns a net its place does not know of.
#[derive(serde::Serialize, serde::Deserialize)]
struct Crate {
    inside: Net,
}

impl std::fmt::Debug for Crate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Crate")
    }
}

const UNBUILT: &str = "the net was not built from a template, so it cannot be rebuilt";

fn cabin() -> Net {
    let mut b = NetBuilder::new();
    let seats = b.place::<String>("Seats");
    b.serializable(seats);
    b.seed(seats, ["Ada".to_owned()]);
    b.build().expect("it builds")
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Cabin", |_: &Params| Ok::<_, CommandError>(cabin()));
    templates
}

/// `Bake` moves a loaf from `Dough` to `Shelf`, `Clean` waits for its
/// launch; `Flour` is an amount, `Buses` holds nets and `Hall` is a subnet
/// that a template built.
fn bakery() -> Net {
    let templates = templates();
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let dough = b.place::<u32>("Dough");
    let shelf = b.place::<u32>("Shelf");
    let buses = b.place_nested::<Bus>("Buses");
    b.serializable(dough);
    b.serializable(shelf);
    b.serializable(buses);
    let flour = b.quantitative_place::<f64>("Flour");
    b.seed_amount(flour, 1.5);
    b.seed(dough, [1, 2, 3]);
    b.stepping(buses, Stepping::Passive);
    let hall = templates.build("Cabin", &Params::new());
    b.subnet_place("Hall", hall.expect("it builds"));
    b.param("heat", 200_u32);
    b.transition(
        "Bake",
        (TakeArc::new(dough).named("dough"),),
        (shelf.named("loaf"),),
        |dough: Lent<u32>| (*dough * 10,),
    )
    .inline();
    b.transition(
        "Clean",
        (TakeArc::new(dough).named("dough"),),
        (),
        |_: Lent<u32>| {},
    )
    .waits_for_launch();
    b.build().expect("it builds")
}

#[test]
fn a_net_no_template_built_saves_the_form_a_net_of_a_template_has_without_the_name() {
    let mut net = bakery();
    let named = |net: &Net, name| net.transition_named(name).expect("declared");
    let (bake, clean) = (named(&net, "Bake"), named(&net, "Clean"));
    net.fire(bake).expect("enabled");
    net.fire(clean).expect("enabled");
    assert_eq!(net.firings_reserved().len(), 1, "never made in a save");
    net.set_param("heat", 230_u32).expect("declared");
    net.switch_off(bake).expect("declared");

    let saved = net.to_json().expect("it is saved");
    assert_eq!(
        saved,
        json!({
            "marking": {
                "Dough": [2, 3], "Shelf": [10], "Buses": [], "Flour": 1.5,
                "Hall": [{
                    "template": "Cabin", "marking": {"Seats": ["Ada"]}, "params": {},
                    "switched_on": {}, "stepping": {}, "counts": {}, "highest_firing": 0,
                }],
            },
            // No `built_with`, though it was built with another heat: that
            // tells a template what to build with.
            "params": {"heat": 230},
            "switched_on": {"Bake": false, "Clean": true},
            "stepping": {"Buses": "passive", "Hall": "inner_first"},
            "counts": {"Bake": {"landed": 1, "failed": 0}},
            // The reservation's.
            "highest_firing": 2,
        }),
    );
    let text = serde_json::to_string(&net).expect("and as text");
    assert_eq!(serde_json::from_str::<Value>(&text).expect("JSON"), saved);
}

/// `net`'s own reasons and words where it is not saved.
fn refused(net: &Net) -> (Vec<String>, String) {
    let error = net.export_marking().expect_err("refused");
    let by_value = net.to_json().expect_err("refused").to_string();
    assert_eq!(by_value, error.to_string(), "a save says the same");
    let words = error.reasons().map(|reason| match reason {
        NetError::CannotSerialize { source, token, .. } => format!("token {token}: {source}"),
        NetError::CannotSaveSubnet { name, source, .. } => format!("subnet {name}: {source}"),
        other => panic!("{other:?}"),
    });
    (words.collect(), error.to_string())
}

#[test]
fn a_net_inside_a_token_or_a_subnet_place_is_saved_only_if_a_template_built_it() {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Bus>("Yard");
    let crates = b.place_no_clone::<Crate>("Crates");
    b.serializable(yard);
    b.serializable(crates);
    let bus = |name: &str, cabin| Bus {
        name: name.to_owned(),
        cabin,
    };
    let built = templates().build("Cabin", &Params::new());
    b.seed(
        yard,
        [
            bus("1", cabin()),
            bus("2", built.expect("it builds")),
            bus("3", cabin()),
        ],
    );
    b.seed(crates, [Crate { inside: cabin() }]);
    b.subnet_place("Shed", cabin());
    let net = b.build().expect("it builds");
    let ids: Vec<_> = net.tokens(yard.id()).map(|(id, _)| id).collect();
    let (crated, _) = net.tokens(crates.id()).next().expect("one");
    let (reasons, _) = refused(&net);
    assert_eq!(
        reasons,
        [
            format!("token {}: {UNBUILT}", ids[0]),
            format!("token {}: {UNBUILT}", ids[2]),
            format!("token {crated}: {UNBUILT}"),
            format!("subnet Shed: {UNBUILT}"),
        ]
    );
}

#[test]
fn so_is_one_deeper_in_a_net_that_a_template_built() {
    let mut templates = Templates::new();
    templates.register("Depot", |_: &Params| {
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Bus>("Yard");
        b.serializable(yard);
        let name = "1".to_owned();
        b.seed(
            yard,
            [Bus {
                name,
                cabin: cabin(),
            }],
        );
        b.build()
    });
    let depot = || templates.build("Depot", &Params::new()).expect("it builds");
    let mut b = NetBuilder::new();
    let ferry = b.place_nested::<Bus>("Ferry");
    b.serializable(ferry);
    let name = "outer".to_owned();
    b.seed(
        ferry,
        [Bus {
            name,
            cabin: depot(),
        }],
    );
    b.subnet_place("Port", depot());
    let (reasons, _) = refused(&b.build().expect("it builds"));
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    assert!(reasons.iter().all(|reason| reason.contains(UNBUILT)));
}

#[test]
fn a_token_read_as_json_outside_a_save_gives_the_net_it_carries_as_its_own_save_does() {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Bus>("Yard");
    b.serializable(yard);
    let name = "1".to_owned();
    b.seed(
        yard,
        [Bus {
            name,
            cabin: cabin(),
        }],
    );
    let net = b.build().expect("it builds");
    let (token, _) = net.tokens(yard.id()).next().expect("one");
    // After a refused save, which leaves nothing behind it.
    assert!(net.to_json().is_err());
    let json = net.json(yard.id(), token).expect("it is there");
    assert_eq!(
        json.expect("it has a form"),
        json!({"name": "1", "cabin": {
            "marking": {"Seats": ["Ada"]}, "params": {}, "switched_on": {}, "stepping": {},
            "counts": {}, "highest_firing": 0,
        }})
    );
}

#[test]
fn no_new_net_is_built_from_a_form_that_names_no_template() {
    let saved = cabin().to_json().expect("it is saved");
    let words = "a saved net names the template that rebuilds it, and this one names none: build \
                 the net and load the saved form into it";
    let restored = templates().restore(saved.clone());
    assert_eq!(restored.expect_err("no template").to_string(), words);
    let mut null = saved.clone();
    null["template"] = Value::Null;
    let restored = templates().restore(null);
    assert_eq!(restored.expect_err("no template").to_string(), words);

    // Nor for a token that arrives carrying it.
    let mut b = NetBuilder::new();
    b.templates(&templates());
    let yard = b.place_nested::<Bus>("Yard");
    b.serializable(yard);
    b.exposed();
    let mut net = b.build().expect("it builds");
    let marking = json!({"Yard": [{"name": "1", "cabin": saved}]});
    let marking = serde_json::from_value(marking).expect("a marking");
    let refused = net.import_marking(&marking).expect_err("no template");
    let CommandError::Net(NetError::InvalidToken { source, .. }) = &refused else {
        panic!("{refused:?}")
    };
    assert_eq!(source.to_string(), words);
    assert_eq!(net.count(yard.id()), 0);
}

#[test]
fn a_save_of_a_net_with_a_reservation_leaves_it_to_go_on() {
    let mut net = bakery();
    let clean = net.transition_named("Clean").expect("declared");
    net.fire(clean).expect("enabled");
    net.to_json().expect("it is saved");
    let launched = net.launch(clean, petritype::control::Value::None);
    launched.expect("still reserved");
}
