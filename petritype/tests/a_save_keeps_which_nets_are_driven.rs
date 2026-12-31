//! A save writes, for each subnet place and each place that holds nets,
//! whether its nets are autonomous or driven, and a load sets it
//! (`rules/from-outside.md` 10 and 13, `rules/nets-inside-nets.md` 1): in the
//! net itself, in a subnet at every depth and in a net a token carries. A form
//! that leaves one out, that says it of a place that holds none, or that gives
//! what is neither true nor false is refused with every reason, and nothing
//! changes. A marking alone says nothing of it. A duplicate keeps it.
#![cfg(feature = "serde")]

use petritype::{
    BuildError, CommandError, Event, Launch, Lent, Marking, Nested, Net, NetBuilder, NetError,
    Params, TakeArc, Templates,
};
use serde_json::{Value, json};

/// A token that carries a net, a `Theatre`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Cart {
    show: Net,
}

impl Nested for Cart {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("show", &self.show)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("show", &mut self.show)]
    }
    fn duplicate(&self) -> Result<Self, NetError> {
        Ok(Cart {
            show: self.show.duplicate()?,
        })
    }
}

fn stage() -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let actors = b.place::<i64>("Actors");
    let bowed = b.place::<i64>("Bowed");
    b.serializable(actors);
    b.serializable(bowed);
    b.port(actors);
    b.seed(actors, [1]);
    b.transition(
        "Bow",
        (TakeArc::new(actors).named("n"),),
        (bowed.named("bowed").passing_on("n"),),
        |n: Lent<i64>| (n.pass_on(),),
    );
    b.build()
}

/// A subnet place, a place that holds nets and a place that holds none.
fn theatre(templates: &Templates) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    b.templates(templates);
    b.subnet_place("Stage", built(templates, "Stage"));
    let queue = b.place::<i64>("Queue");
    b.serializable(queue);
    b.port(queue);
    let props = b.place_nested::<Net>("Props");
    b.serializable(props);
    b.seed(props, [built(templates, "Stage")]);
    b.autonomous(props, false);
    b.build()
}

/// A `Theatre` in a token and one in a subnet place, the token's place
/// declared last though its name comes first.
fn town(templates: &Templates) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    b.templates(templates);
    b.subnet_place("Theatre", built(templates, "Theatre"));
    let square = b.place::<i64>("Square");
    b.serializable(square);
    b.seed(square, [1]);
    let carts = b.place_nested::<Cart>("Carts");
    b.serializable(carts);
    b.port(carts);
    let show = built(templates, "Theatre");
    b.seed(carts, [Cart { show }]);
    b.autonomous(carts, false);
    let taken = (TakeArc::new(square).named("n"),);
    b.transition("Ring", taken, (), |_: Lent<i64>| {});
    b.build()
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Stage", |_: &Params| stage());
    let inner = templates.clone();
    templates.register("Theatre", move |_: &Params| theatre(&inner));
    let inner = templates.clone();
    templates.register("Town", move |_: &Params| town(&inner));
    templates
}

fn built(templates: &Templates, name: &str) -> Net {
    templates.build(name, &Params::new()).expect("it builds")
}

fn a_town() -> Net {
    built(&templates(), "Town")
}

fn restored(form: &Value) -> Net {
    templates().restore(form.clone()).expect("it loads")
}

fn saved(net: &Net) -> Value {
    net.to_json().expect("a save")
}

/// A net of a town, by where its saved form is in the town's.
const TOWN: &str = "";
const THEATRE: &str = "/marking/Theatre/0";
const SHOW: &str = "/marking/Carts/0/show";

/// Each place of a town that holds nets: its net, its name and whether its
/// nets are autonomous by its definition.
const PLACES: [(&str, &str, bool); 6] = [
    (TOWN, "Theatre", true),
    (TOWN, "Carts", false),
    (THEATRE, "Stage", true),
    (THEATRE, "Props", false),
    (SHOW, "Stage", true),
    (SHOW, "Props", false),
];

/// `f` of the net at `at` in `town`.
fn within<R>(town: &mut Net, at: &str, f: impl FnOnce(&mut Net) -> R) -> R {
    let place = |name: &str| town.place_named(name).expect("declared");
    let (theatre, carts) = (place("Theatre"), place("Carts"));
    match at {
        TOWN => f(town),
        THEATRE => town.subnet_scope(theatre, f).expect("free"),
        _ => {
            let (token, _) = town.tokens(carts).next().expect("a cart");
            town.nested_scope(carts, token, |nets| f(nets[0].1))
                .expect("free")
        }
    }
}

fn set(town: &mut Net, (at, name): (&str, &str), autonomous: bool) {
    within(town, at, |net| {
        let place = net.place_named(name).expect("declared");
        net.set_autonomous(place, autonomous)
            .expect("it holds nets");
    });
}

/// Whether the nets of every place of [`PLACES`] in `town` are autonomous.
fn autonomous(town: &mut Net) -> [bool; 6] {
    PLACES.map(|(at, name, _)| {
        within(town, at, |net| {
            let place = net.place_named(name).expect("declared");
            net.autonomous(place).expect("it holds nets")
        })
    })
}

/// A town whose `which` of [`PLACES`] is `given`, and what it then says of
/// each.
fn changed_town(which: usize, given: bool) -> (Net, [bool; 6]) {
    let (at, name, _) = PLACES[which];
    let mut town = a_town();
    set(&mut town, (at, name), given);
    let mut expected = PLACES.map(|(_, _, declared)| declared);
    expected[which] = given;
    assert_eq!(autonomous(&mut town), expected);
    (town, expected)
}

/// The form of a town in which every place says the other of what its
/// definition says.
fn other_form() -> Value {
    let mut town = a_town();
    for (at, name, declared) in PLACES {
        set(&mut town, (at, name), !declared);
    }
    saved(&town)
}

fn form_at<'a>(form: &'a mut Value, at: &str) -> &'a mut Value {
    form.pointer_mut(at).expect("a form")
}

fn marking(form: &Value) -> Marking {
    serde_json::from_value(form["marking"].clone()).expect("a marking")
}

#[test]
fn a_save_keeps_which_nets_are_driven() {
    for (which, (at, name, _)) in PLACES.into_iter().enumerate() {
        for given in [true, false] {
            let (town, expected) = changed_town(which, given);
            let mut form = saved(&town);
            let mut back = restored(&form);
            assert_eq!(autonomous(&mut back), expected, "{at} {name} {given}");
            assert_eq!(saved(&back), form);
            assert_eq!(form_at(&mut form, at)["autonomous"][name], given);

            let mut living = a_town();
            living.load_saved(&form).expect("it loads");
            assert_eq!(autonomous(&mut living), expected, "{at} {name} {given}");
        }
    }
}

/// The nets of a town's own places come with its marking, into one that
/// lives.
#[test]
fn a_marking_says_nothing_of_its_own_net_and_its_subnets_forms_say_theirs() {
    let mut living = a_town();
    let mut given = marking(&other_form());
    living.import_marking(&given).expect("it loads");
    let [theatre, carts, inside @ ..] = autonomous(&mut living);
    assert_eq!(
        [theatre, carts],
        [true, false],
        "as a switch: the net's own stay"
    );
    assert_eq!(inside, [false, true, false, true]);

    // A subnet place left out keeps what it says.
    let mut places = serde_json::to_value(&given).expect("a marking");
    places.as_object_mut().expect("places").remove("Theatre");
    given = serde_json::from_value(places).expect("a marking");
    set(&mut living, (THEATRE, "Stage"), true);
    living.import_marking(&given).expect("it loads");
    assert!(autonomous(&mut living)[2]);
}

#[test]
fn a_duplicate_keeps_which_nets_are_driven_and_its_own() {
    for (which, (at, name, declared)) in PLACES.into_iter().enumerate() {
        let (mut town, expected) = changed_town(which, !declared);
        let mut copy = town.duplicate().expect("a duplicate");
        assert_eq!(autonomous(&mut copy), expected, "{at} {name}");
        assert_eq!(saved(&copy), saved(&town));
        set(&mut copy, (at, name), declared);
        assert_eq!(
            autonomous(&mut town),
            expected,
            "a change of the copy's alone"
        );
    }
}

#[test]
fn a_duplicate_of_a_token_keeps_which_nets_are_driven_in_the_net_it_carries() {
    let mut show = built(&templates(), "Theatre");
    let stage = show.place_named("Stage").expect("declared");
    show.set_autonomous(stage, false).expect("a subnet");
    let copy = Cart { show }.duplicate().expect("a duplicate");
    assert_eq!(copy.show.autonomous(stage), Some(false));
}

/// Written as text by the net itself, in the order the places are declared.
#[test]
fn a_save_says_it_of_each_place_that_holds_nets_after_the_switches() {
    let town = a_town();
    let text = serde_json::to_string(&town).expect("a save");
    let after_the_marking = text.rsplit_once("\"params\"").expect("the town's own").1;
    assert_eq!(
        after_the_marking,
        r#":{},"switched_on":{"Ring":true},"autonomous":{"Theatre":true,"Carts":false},"counts":{},"highest_firing":0}"#
    );
    let mut form = saved(&town);
    for at in [THEATRE, SHOW] {
        let inside = form_at(&mut form, at);
        assert_eq!(inside["autonomous"], json!({"Stage": true, "Props": false}));
        for place in ["Stage", "Props"] {
            let bare = &inside["marking"][place][0];
            assert_eq!(bare["autonomous"], json!({}), "a net with no such place");
        }
    }
}

/// A net at rest while a net inside it was driven is looked at again once a load
/// makes that net autonomous, though an observer asked as the load told it.
#[test]
fn what_a_load_says_is_what_the_next_fire_goes_by() {
    let mut templates = Templates::new();
    templates.register("Stage", |_: &Params| stage());
    let inner = templates.clone();
    templates.register("Hall", move |_: &Params| {
        let mut b = NetBuilder::new();
        let stage = b.subnet_place("Stage", built(&inner, "Stage"));
        b.autonomous(stage, false);
        b.build()
    });
    let mut b = NetBuilder::new();
    b.subnet_place("Hall", built(&templates, "Hall"));
    let mut net = b.build().expect("it builds");
    net.observe(|_, _, inside| {
        inside.is_quiescent_deep();
    });
    let still = serde_json::to_value(net.export_marking().expect("a save")).expect("JSON");
    let mut waking = still.clone();
    waking["Hall"][0]["autonomous"]["Stage"] = json!(true);
    let mut load = |places: &Value| {
        let marking = serde_json::from_value(places.clone()).expect("a marking");
        net.import_marking(&marking).expect("it loads");
        let fired = net.fire_with(None, Launch::WAIT).expect("no failure");
        (fired.is_some(), net.is_quiescent_deep())
    };
    assert_eq!(load(&still), (false, true));
    assert_eq!(load(&waking), (true, true), "its actor bows");
    assert_eq!(load(&still), (false, true));
}

/// That the program makes nets driven tells no event, and a load tells
/// `Resynced` of each net, whatever it changes.
#[test]
fn a_load_that_makes_nets_driven_tells_what_any_load_tells() {
    let told = |act: &dyn Fn(&mut Net)| {
        let mut town = a_town();
        town.record_events(true);
        act(&mut town);
        let events: Vec<Event> = town.drain_events().collect();
        let depths: Vec<usize> = events
            .into_iter()
            .map(|mut event| {
                let mut depth = 0;
                while let Event::Subnet { event: inner, .. } = event {
                    event = *inner;
                    depth += 1;
                }
                assert_eq!(event, Event::Resynced);
                depth
            })
            .collect();
        (depths, town.state_counter())
    };
    let set_one = |town: &mut Net| set(town, (TOWN, "Theatre"), false);
    assert_eq!(told(&set_one), (vec![], 0));
    let load = |form: Value| move |town: &mut Net| town.import_marking(&marking(&form)).unwrap();
    let changed = told(&load(other_form()));
    assert_eq!(changed, told(&load(saved(&a_town()))));
    assert_eq!(changed.0, [2, 1, 0]);
}

// ----- what refuses a load ---------------------------------------------------

const IN_THEATRE: &str = "in subnet place \"Theatre\": ";
const SHAPE: &str = "autonomous must be an object of place name to boolean";

/// [`other_form`], changed by `change`.
fn changed(change: impl FnOnce(&mut Value)) -> Value {
    let mut form = other_form();
    change(&mut form);
    form
}

fn leave_out(form: &mut Value, at: &str, name: &str) {
    let part = form_at(form, at).as_object_mut().expect("an object");
    part.remove(name).expect("it was there");
}

/// Why `form` is not restored, a text for each reason.
fn restore_refused(form: &Value) -> Vec<String> {
    let words = templates().restore(form.clone()).expect_err("refused");
    let words = words.to_string();
    let reasons = words.strip_prefix("template \"Town\": ").expect("first");
    reasons.split("; also, ").map(str::to_owned).collect()
}

/// Each reason a town that lives refuses the marking of `form` for, by the
/// subnet places it is met in, and the words of all; nothing is changed.
fn load_refused(form: &Value) -> (Vec<(String, NetError)>, String) {
    fn met(reason: NetError, within: String) -> (String, NetError) {
        match reason {
            NetError::CannotLoadSubnet { name, source, .. } => {
                let reason = source.downcast::<CommandError>().expect("a reason");
                let CommandError::Net(reason) = *reason else {
                    panic!("of another kind: {reason:?}");
                };
                met(reason, format!("{within}/{name}"))
            }
            other => (within, other),
        }
    }
    let mut town = a_town();
    town.record_events(true);
    let refused = town.import_marking(&marking(form)).expect_err("refused");
    let words = refused.message_naming(None, None);
    assert_eq!(saved(&town), saved(&a_town()), "nothing changed");
    assert_eq!((town.state_counter(), town.drain_events().count()), (0, 0));
    let CommandError::Net(mut first) = refused else {
        panic!("of another kind: {refused:?}");
    };
    let also = match &mut first {
        NetError::CannotLoadSubnet { also, .. } | NetError::UnknownPlace { also, .. } => {
            std::mem::take(&mut **also)
        }
        other => panic!("met in the net itself: {other:?}"),
    };
    let reasons = std::iter::once(first).chain(also);
    let reasons = reasons.map(|reason| met(reason, String::new())).collect();
    (reasons, words)
}

#[test]
fn a_form_that_leaves_out_the_key_or_a_place_is_incomplete() {
    let leaves_out = "the saved net leaves out \"autonomous\"";
    let none_for = |names: &str| {
        format!("the saved net does not say whether nets are autonomous in place {names}")
    };
    let form = changed(|form| leave_out(form, TOWN, "autonomous"));
    assert_eq!(
        restore_refused(&form),
        [leaves_out, &none_for("\"Theatre\", \"Carts\"")]
    );
    let form = changed(|form| leave_out(form, "/autonomous", "Carts"));
    assert_eq!(restore_refused(&form), [none_for("\"Carts\"")]);

    let stage = format!("{THEATRE}/marking/Stage/0");
    type Missing<'a> = (&'a str, &'a str, &'a [&'a str]);
    let cases: [(&str, &str, Vec<String>, &[Missing<'_>]); 3] = [
        (
            THEATRE,
            "autonomous",
            vec![leaves_out.to_owned(), none_for("\"Stage\", \"Props\"")],
            &[
                ("/Theatre", "keys", &["autonomous"]),
                ("/Theatre", "autonomous", &["Stage", "Props"]),
            ],
        ),
        (
            "/marking/Theatre/0/autonomous",
            "Props",
            vec![none_for("\"Props\"")],
            &[("/Theatre", "autonomous", &["Props"])],
        ),
        (
            &stage,
            "autonomous",
            vec![format!("in subnet place \"Stage\": {leaves_out}")],
            &[("/Theatre/Stage", "keys", &["autonomous"])],
        ),
    ];
    for (at, name, words, fields) in cases {
        let form = changed(|form| leave_out(form, at, name));
        let words: Vec<String> = words.iter().map(|w| format!("{IN_THEATRE}{w}")).collect();
        assert_eq!(restore_refused(&form), words);
        let (reasons, said) = load_refused(&form);
        assert_eq!(said, words.join("; also, "));
        let told: Vec<_> = reasons
            .iter()
            .map(|(within, reason)| match reason {
                NetError::IncompleteSave { part, missing, .. } => {
                    let missing: Vec<&str> = missing.iter().map(String::as_str).collect();
                    (within.as_str(), *part, missing)
                }
                other => panic!("nothing left out: {other:?}"),
            })
            .collect();
        let fields: Vec<_> = fields.iter().map(|&(w, p, m)| (w, p, m.to_vec())).collect();
        assert_eq!(told, fields);
    }
}

#[test]
fn many_places_left_out_are_three_in_the_words() {
    let mut templates = Templates::new();
    templates.register("Stage", |_: &Params| stage());
    let inner = templates.clone();
    templates.register("Row", move |_: &Params| {
        let mut b = NetBuilder::new();
        for number in (0..5).rev() {
            b.subnet_place(format!("Stage {number}"), built(&inner, "Stage"));
        }
        b.build()
    });
    let mut form = saved(&built(&templates, "Row"));
    form["autonomous"] = json!({});
    assert_eq!(
        templates.restore(form).expect_err("refused").to_string(),
        "template \"Row\": the saved net does not say whether nets are autonomous in place \
         \"Stage 4\", \"Stage 3\", \"Stage 2\", and 2 more"
    );
}

#[test]
fn each_name_of_no_place_that_holds_nets_is_said() {
    let names = ["A", "B", "C", "D", "E"];
    let form = changed(|form| {
        for name in names {
            form["autonomous"][name] = json!(false);
        }
    });
    let said = names.map(|name| format!("the net holds no nets in place {name:?}"));
    assert_eq!(restore_refused(&form), said);
}

/// After the transitions and before the places, though what is given is neither
/// true nor false.
#[test]
fn a_place_that_holds_no_nets_is_told_with_every_other_name_that_is_not_there() {
    let mut form = changed(|form| {
        form["autonomous"]["Square"] = json!(false);
        form["autonomous"]["Attic"] = json!("sideways");
        form["switched_on"]["Sing"] = json!(true);
        form["marking"]["Cellar"] = json!([]);
        form_at(form, THEATRE)["autonomous"]["Queue"] = json!(false);
    });
    leave_out(&mut form, "/autonomous", "Carts");
    let no_queue = format!("{IN_THEATRE}the net holds no nets in place \"Queue\"");
    assert_eq!(
        restore_refused(&form),
        [
            "no transition named \"Sing\"",
            "the net holds no nets in place \"Attic\"",
            "the net holds no nets in place \"Square\"",
            "no place named \"Cellar\"",
            &no_queue,
            "the saved net does not say whether nets are autonomous in place \"Carts\"",
        ]
        .map(str::to_owned)
        .into_iter()
        .collect::<Vec<_>>()
    );
    let (reasons, words) = load_refused(&form);
    assert_eq!(
        words,
        format!("no place named \"Cellar\"; also, {no_queue}")
    );
    assert!(
        matches!(&reasons[1], (within, NetError::HoldsNoNets { name, .. })
            if within == "/Theatre" && name == "Queue"),
        "{reasons:?}"
    );
}

#[test]
fn what_is_neither_true_nor_false_is_malformed() {
    for (given, shown) in [
        (json!("sideways"), "\"sideways\""),
        (json!("passive"), "\"passive\""),
        (json!("true"), "\"true\""),
        (json!(null), "null"),
        (json!(0), "0"),
        (json!(1), "1"),
        (json!([false]), "[false]"),
        (json!({"false": null}), "{\"false\":null}"),
    ] {
        let form = changed(|form| form["autonomous"]["Carts"] = given.clone());
        let words = format!("{SHAPE}, not {shown} for \"Carts\"");
        assert_eq!(restore_refused(&form), [words]);
    }
    // One that is no object leaves nothing out.
    for given in [json!(null), json!([]), json!(false), json!(1)] {
        let form = changed(|form| form["autonomous"] = given.clone());
        assert_eq!(restore_refused(&form), [SHAPE]);
        let form = changed(|form| form_at(form, THEATRE)["autonomous"] = given);
        let (reasons, words) = load_refused(&form);
        assert_eq!(words, format!("{IN_THEATRE}{SHAPE}"));
        assert!(
            matches!(&reasons[..], [(within, NetError::MalformedSave { what, .. })]
                if within == "/Theatre" && what == "autonomous"),
            "{reasons:?}"
        );
    }
}

/// Which nets are driven comes after the switches and before the counts, a kind
/// of its own, of which the words say three.
#[test]
fn every_reason_is_told_at_once_at_every_depth() {
    let form = changed(|form| {
        form["marking"]["Square"] = json!(1);
        form["marking"]["Carts"] = json!(2);
        form["switched_on"]["Ring"] = json!("yes");
        form["autonomous"] = json!({"Carts": "sideways", "Theatre": 3});
        form["counts"] = json!(1);
        form_at(form, THEATRE)["autonomous"] = json!({"Props": "down", "Stage": "up"});
    });
    let in_theatre = format!("{IN_THEATRE}{SHAPE}, not \"down\" for \"Props\", and 1 more");
    assert_eq!(
        restore_refused(&form),
        [
            "the tokens of \"Square\" must be a list, not a number",
            "the tokens of \"Carts\" must be a list, not a number",
            "switched_on must be an object of transition name to boolean, not \"yes\" for \"Ring\"",
            &format!("{SHAPE}, not \"sideways\" for \"Carts\""),
            &format!("{SHAPE}, not 3 for \"Theatre\""),
            "counts must be an object of transition name to {\"landed\": n, \"failed\": n}",
            &in_theatre,
        ]
        .map(str::to_owned)
        .into_iter()
        .collect::<Vec<_>>()
    );
}

#[test]
fn a_net_a_token_carries_is_refused_for_what_it_says_of_its_places() {
    let none =
        "the saved net does not say whether nets are autonomous in place \"Props\"".to_owned();
    let no_queue = "the net holds no nets in place \"Queue\"".to_owned();
    let forms = [
        (
            changed(|form| leave_out(form, "/marking/Carts/0/show/autonomous", "Props")),
            none,
        ),
        (
            changed(|form| form_at(form, SHOW)["autonomous"]["Queue"] = json!(false)),
            no_queue,
        ),
        (
            changed(|form| form_at(form, SHOW)["autonomous"]["Stage"] = json!("up")),
            format!("{SHAPE}, not \"up\" for \"Stage\""),
        ),
    ];
    for (form, words) in forms {
        let mut town = a_town();
        let refused = town.import_marking(&marking(&form)).expect_err("refused");
        assert!(refused.to_string().ends_with(&words), "{refused}");
        let carts = town.place_named("Carts").expect("declared");
        assert!(matches!(
            refused,
            CommandError::Net(NetError::InvalidToken { place, .. }) if place == carts
        ));
        assert_eq!(saved(&town), saved(&a_town()));
    }
}
