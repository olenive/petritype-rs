//! A whole saved form is loaded into a net that lives (`Net::load_saved`,
//! `rules/from-outside.md` 10, 12, 13 and 14, `rules/time.md` 22): the
//! marking, every parameter, switch, stepping rule and count, at every
//! depth, before anyone is told, or nothing, with every reason.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::{
    CommandError, Counts, EncapsulatedRefusal, Event, Lent, Net, NetBuilder, NetError, Params,
    PathStep, PlaceRef, Stepping, TakeArc, Templates, TieBreak, Timing,
};
use serde_json::{Value, json};

/// `Bells` rung by `A` and `B` in turn; `C` waits for its launch.
fn belfry(loud: u32) -> Net {
    let mut b = NetBuilder::new();
    let bells = b.place::<u32>("Bells");
    let hush = b.place::<u32>("Hush");
    b.serializable(bells);
    b.serializable(hush);
    b.capacity(hush, 2);
    b.minimum(hush, 1);
    b.seed(hush, [0]);
    b.seed(bells, [1]);
    b.param("loud", loud);
    b.port(hush);
    b.tie_break(TieBreak::RoundRobin);
    for name in ["A", "B"] {
        b.transition(
            name,
            (TakeArc::new(bells).named("bell"),),
            (bells.named("out").passing_on("bell"),),
            |bell: Lent<u32>| (bell.pass_on(),),
        )
        .inline();
    }
    b.transition(
        "C",
        (TakeArc::new(bells).named("bell"),),
        (),
        |_: Lent<u32>| {},
    )
    .waits_for_launch()
    .priority(petritype::Priority::number(-1.0));
    b.build().expect("it builds")
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Belfry", |params: &Params| {
        let loud = params.get("loud").and_then(Value::as_u64).unwrap_or(1);
        Ok::<_, CommandError>(belfry(loud as u32))
    });
    templates.register("Crypt", |_: &Params| Ok::<_, CommandError>(belfry(1)));
    templates
}

/// `Tower`, a belfry a template built, below `Clock`, an amount, and
/// `Visitors`; no template built the church itself.
fn church() -> Net {
    let mut b = NetBuilder::new();
    let visitors = b.place::<String>("Visitors");
    b.serializable(visitors);
    b.seed(visitors, ["Ann".to_owned()]);
    let oil = b.quantitative_place::<f64>("Oil");
    b.seed_amount(oil, 2.5);
    let tower = templates().build("Belfry", &Params::new());
    b.subnet_place("Tower", tower.expect("it builds"));
    b.param("open", true);
    b.transition(
        "Welcome",
        (TakeArc::new(visitors).named("visitor"),),
        (visitors.named("same").passing_on("visitor"),),
        |visitor: Lent<String>| (visitor.pass_on(),),
    )
    .inline();
    b.build().expect("it builds")
}

fn saved(net: &Net) -> Value {
    net.to_json().expect("it is saved")
}

/// What `Belfry` or a church's `Tower` fires next, by name.
fn rings(net: &mut Net) -> String {
    let fired = net.fire(None).expect("it may").expect("enabled");
    let mut inner = &*net;
    if let Some(tower) = net.place_named("Tower") {
        inner = net.subnet(tower).expect("a subnet");
    }
    let mut transitions = inner.transitions();
    let (_, info) = transitions
        .find(|(id, _)| *id == fired.transition())
        .expect("declared");
    info.name.to_owned()
}

/// Reserves a firing of a belfry's `C`, with nothing left to outrank it.
fn reserve(belfry: &mut Net) {
    for name in ["A", "B"] {
        belfry.switch_off(named(belfry, name)).expect("declared");
    }
    belfry.fire(named(belfry, "C")).expect("enabled");
}

fn named(net: &Net, name: &str) -> petritype::TransitionId {
    net.transition_named(name).expect("declared")
}

#[test]
fn a_save_comes_back_into_the_same_net_and_into_one_built_again_by_the_same_code() {
    let mut net = church();
    let welcome = named(&net, "Welcome");
    net.fire(welcome).expect("enabled");
    net.set_param("open", false).expect("declared");
    net.switch_off(welcome).expect("declared");
    let tower = net.place_named("Tower").expect("declared");
    net.set_stepping(tower, Stepping::Passive)
        .expect("holds nets");
    let within = |tower: &mut Net| {
        tower.fire(named(tower, "B")).expect("enabled");
        tower.set_param("loud", 9_u32).expect("declared");
        tower.switch_off(named(tower, "A")).expect("declared");
    };
    net.subnet_scope(tower, within).expect("free");
    let form = saved(&net);

    // Into the same net, moved on since.
    let visitors: PlaceRef<String> = net.place_ref("Visitors").expect("declared");
    let before: Vec<_> = net.tokens(visitors.id()).map(|(id, _)| id).collect();
    net.set_param("open", true).expect("declared");
    net.switch_on(welcome).expect("declared");
    net.set_stepping(tower, Stepping::OuterFirst)
        .expect("holds");
    net.fire(welcome).expect("enabled");
    net.load_saved(&form).expect("it loads");
    let mut since = form.clone();
    assert_eq!(since["highest_firing"], json!(1));
    since["highest_firing"] = json!(2);
    assert_eq!(saved(&net), since, "it goes on from its own last number");
    let after: Vec<_> = net.tokens(visitors.id()).map(|(id, _)| id).collect();
    assert_ne!(before, after, "each token with a new id");

    let mut again = church();
    again.load_saved(&form).expect("it loads");
    assert_eq!(saved(&again), form);
    assert_eq!(again.param::<bool>("open"), Some(&false));
    assert_eq!(again.template(), None);
    let counts = Counts {
        reserved: 1,
        launched: 1,
        landed: 1,
        failed: 0,
    };
    let welcomed = again.transition_counts(named(&again, "Welcome"));
    assert_eq!(welcomed, counts, "the landed and failed count as launched");
    let inside = again.subnet(tower).expect("a subnet");
    assert_eq!(inside.param::<u32>("loud"), Some(&9));
    assert_eq!(inside.param_built_with::<u32>("loud"), Some(&1));
}

/// The form of Python's `test_a_load_is_whole_before_anyone_is_told.py`, a
/// net of no template with a place its form leaves out.
#[test]
fn a_form_that_python_writes_loads_and_is_saved_as_python_saves_it_again() {
    let mut b = NetBuilder::new();
    for name in ["Tray", "Slips"] {
        let place = b.place::<i64>(name);
        b.serializable(place);
        b.seed(place, [1]);
    }
    b.param("p", 1_i64);
    let mut net = b.build().expect("it builds");
    let form = json!({
        "marking": {"Tray": [5]}, "params": {"p": 5}, "switched_on": {}, "stepping": {},
        "counts": {},
    });
    net.load_saved(&form).expect("it loads");
    let mut whole = form;
    whole["marking"] = json!({"Slips": [], "Tray": [5]});
    whole["highest_firing"] = json!(0);
    assert_eq!(saved(&net), whole);
}

#[test]
fn the_round_robin_and_the_turns_start_afresh_at_every_depth() {
    let mut net = belfry(1);
    let form = saved(&net);
    assert_eq!([rings(&mut net), rings(&mut net)], ["A", "B"]);
    assert_eq!(rings(&mut net), "A");
    net.load_saved(&form).expect("it loads");
    assert_eq!(rings(&mut net), "A", "the first of a round");

    let mut net = church();
    let welcome = named(&net, "Welcome");
    net.switch_off(welcome).expect("declared");
    let form = saved(&net);
    assert_eq!(rings(&mut net), "A");
    net.load_saved(&form).expect("it loads");
    assert_eq!(rings(&mut net), "A", "in a subnet too");

    // A ring of the net and its subnet, each with a turn: the net's own
    // turn is the first again.
    let mut net = church();
    let tower = net.place_named("Tower").expect("declared");
    net.set_stepping(tower, Stepping::TakeTurns).expect("holds");
    let form = saved(&net);
    let first = net.fire(None).expect("it may").expect("enabled");
    net.load_saved(&form).expect("it loads");
    let again = net.fire(None).expect("it may").expect("enabled");
    assert_eq!(
        first.path(),
        again.path(),
        "the same net has the first turn"
    );
}

/// A marking alone starts it afresh where it gives a subnet's saved form.
#[test]
fn a_subnet_s_entry_in_a_marking_starts_its_round_robin_afresh() {
    let mut net = church();
    let welcome = named(&net, "Welcome");
    net.switch_off(welcome).expect("declared");
    let marking = net.export_marking().expect("it is saved");
    assert_eq!(rings(&mut net), "A");
    net.import_marking(&marking).expect("it loads");
    assert_eq!(rings(&mut net), "A");
}

#[test]
fn a_marking_alone_leaves_the_round_robin_where_it_was() {
    let mut net = belfry(1);
    let marking = net.export_marking().expect("it is saved");
    assert_eq!(rings(&mut net), "A");
    net.import_marking(&marking).expect("it loads");
    assert_eq!(rings(&mut net), "B");
}

#[test]
fn the_next_firing_is_numbered_the_larger_of_its_own_and_one_more_than_the_counts() {
    for (fired, landed, next) in [(0, 0, 1), (3, 0, 4), (3, 1, 4), (3, 3, 4), (1, 5, 6)] {
        let mut net = belfry(1);
        for _ in 0..fired {
            rings(&mut net);
        }
        let mut form = saved(&belfry(1));
        form["counts"] = json!({"A": {"landed": landed, "failed": 0}});
        // As a form from an older version, which gives none.
        form.as_object_mut()
            .expect("an object")
            .remove("highest_firing");
        net.load_saved(&form).expect("it loads");
        let firing = net.fire(None).expect("it may").expect("enabled");
        assert_eq!(firing.id().get(), next, "{fired} fired, {landed} loaded");
    }
}

#[test]
fn one_event_of_each_net_tells_it_once_all_is_set() {
    let mut net = church();
    let mut form = saved(&net);
    form["params"]["open"] = json!(false);
    form["marking"]["Visitors"] = json!(["Bo", "Cy"]);
    form["marking"]["Tower"][0]["marking"]["Bells"] = json!([7, 8]);
    form["marking"]["Tower"][0]["params"]["loud"] = json!(4);
    form["marking"]["Tower"][0]["built_with"] = json!({"loud": 1});
    let told = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&told);
    net.observe(move |event: &Event, path: &[PathStep], net: &Net| {
        let form = path.is_empty().then(|| net.to_json().expect("whole"));
        assert!(matches!(event, Event::Resynced), "{event:?}");
        log.lock().expect("no panic").push(form);
    });
    let version = net.state_counter();
    net.load_saved(&form).expect("it loads");
    let told = told.lock().expect("no panic");
    assert_eq!(
        *told,
        [None, Some(form)],
        "the subnet's, then the net's own"
    );
    assert!(net.state_counter() > version);
}

#[test]
fn a_form_of_a_net_no_template_built_loads_into_a_net_of_a_template_and_the_reverse() {
    let of = |name| templates().build(name, &Params::new()).expect("it builds");
    // The name is not looked at by a net that has none.
    let mut plain = belfry(1);
    plain.load_saved(&saved(&of("Belfry"))).expect("it loads");
    plain.load_saved(&saved(&of("Crypt"))).expect("it loads");
    // Nor missed by one that has.
    let mut stamped = of("Belfry");
    stamped.load_saved(&saved(&belfry(1))).expect("it loads");
    let mut null = saved(&belfry(1));
    null["template"] = Value::Null;
    stamped.load_saved(&null).expect("null names none");
    assert_eq!(stamped.template(), Some("Belfry"));

    // A form of another template is refused, alone but for what is not there.
    let mut form = saved(&of("Crypt"));
    form["marking"]["Attic"] = json!([]);
    form["extra"] = json!(1);
    let refused = stamped.load_saved(&form).expect_err("another template");
    let CommandError::Net(NetError::SavedFromAnotherTemplate { saved, built, also }) = &refused
    else {
        panic!("{refused:?}")
    };
    assert_eq!((saved.as_str(), built.as_str()), ("Crypt", "Belfry"));
    assert!(matches!(&also[..], [NetError::MalformedSave { what, .. }] if what == "extra"));
    assert_eq!(
        refused.to_string(),
        "the saved net is a \"Crypt\", this net a \"Belfry\"; also, a saved net has no key \"extra\""
    );
}

#[test]
fn a_template_that_is_no_text_is_a_malformed_part() {
    let built = templates().build("Belfry", &Params::new());
    for mut net in [belfry(1), built.expect("it builds")] {
        let mut form = saved(&net);
        form["template"] = json!(5);
        form["params"]["loud"] = json!("very");
        let (_, reasons) = refused(&mut net, &form);
        assert_eq!(
            reasons[0],
            "a saved net names the template that rebuilds it"
        );
        assert!(reasons[1].starts_with("parameter \"loud\""), "{reasons:?}");
        assert_eq!(reasons.len(), 2);
    }
}

#[test]
fn a_net_no_template_built_is_held_only_to_a_built_with_that_is_given() {
    let mut plain = belfry(1);
    let form = saved(&belfry(2));
    plain
        .load_saved(&form)
        .expect("a form without one says nothing");
    assert_eq!(plain.param::<u32>("loud"), Some(&2));
    let mut says = form.clone();
    says["built_with"] = json!({"loud": 2});
    let refused = plain.load_saved(&says).expect_err("built with 1");
    assert_eq!(
        refused.to_string(),
        "the saved net was built with another value of parameter \"loud\" than this net"
    );
    // A net of a template takes the `params` as what the net was built with.
    let mut stamped = templates().build("Belfry", &Params::new()).expect("it");
    let refused = stamped.load_saved(&form).expect_err("built with 1");
    assert!(matches!(
        refused,
        CommandError::Net(NetError::BuiltOtherwise { .. })
    ));
}

/// Loads `form` into `net`, which refuses it and changes nothing, and gives
/// its words, one reason a line.
#[track_caller]
fn refused(net: &mut Net, form: &Value) -> (CommandError, Vec<String>) {
    let (before, version) = (saved(net), net.state_counter());
    let error = net.load_saved(form).expect_err("refused");
    assert_eq!((saved(net), net.state_counter()), (before, version));
    let words = error.to_string();
    let reasons = words.split("; also, ").map(str::to_owned).collect();
    (error, reasons)
}

#[test]
fn names_that_are_not_there_and_what_is_left_out_are_told_alone_all_at_once() {
    let mut net = church();
    let mut form = saved(&net);
    form["marking"]["Crypt"] = json!([]);
    form["switched_on"]["Bless"] = json!(true);
    form["params"] = json!({"shut": 1});
    form["marking"].as_object_mut().expect("one").remove("Oil");
    form["marking"]["Visitors"] = json!([5]);
    let (_, reasons) = refused(&mut net, &form);
    assert_eq!(
        reasons,
        [
            "the net declares no parameter \"shut\"",
            "no transition named \"Bless\"",
            "no place named \"Crypt\"",
            "the saved net gives no parameter \"open\"",
            "the saved net gives no number for quantitative place \"Oil\"",
        ]
    );
    let (_, reasons) = refused(&mut net, &json!({}));
    assert_eq!(
        reasons,
        [
            "the saved net leaves out \"marking\", \"params\", \"switched_on\", \"stepping\"",
            "the saved net gives no parameter \"open\"",
            "the saved net gives no switch for transition \"Welcome\"",
            "the saved net gives no stepping rule for place \"Tower\"",
            "the saved net gives no entry for subnet place \"Tower\"",
            "the saved net gives no number for quantitative place \"Oil\"",
        ],
        "a net that lives needs no template named"
    );
}

#[test]
fn every_reason_is_told_in_the_order_of_a_refused_write() {
    let mut net = church();
    let tower = net.place_named("Tower").expect("declared");
    net.subnet_scope(tower, reserve).expect("free");
    let mut form = saved(&net);
    form["marking"]["Visitors"] = json!(["Bo", 5]);
    form["marking"]["Tower"][0]["marking"]["Hush"] = json!([1, 2, 3]);
    form["params"]["open"] = json!("wide");
    form["switched_on"]["Welcome"] = json!(1);
    form["counts"] = json!({"Welcome": {"landed": -1, "failed": 0}});
    let (error, reasons) = refused(&mut net, &form);
    let starts = [
        "place \"Visitors\"",
        "parameter \"open\"",
        "switched_on must be",
        "counts must be",
        "place \"Tower\"",
        "place \"Tower\"",
    ];
    assert_eq!(reasons.len(), starts.len(), "{reasons:#?}");
    for (reason, start) in reasons.iter().zip(starts) {
        assert!(reason.contains(start), "{reason}, not {start}");
    }
    assert!(reasons[4].contains("capacity") && reasons[5].contains("\"C\""));
    assert!(matches!(
        error,
        CommandError::Net(NetError::InvalidToken { .. })
    ));
}

#[test]
fn what_is_no_object_is_refused_beside_what_holds_the_net() {
    let mut net = belfry(1);
    reserve(&mut net);
    for (given, kind) in [(json!([]), "an array"), (Value::Null, "null")] {
        let (error, reasons) = refused(&mut net, &given);
        assert_eq!(reasons.len(), 2, "{reasons:?}");
        assert_eq!(
            reasons[0],
            format!(
                "a saved net is an object with marking, params, switched_on, stepping and counts, \
                 not {kind}"
            )
        );
        let CommandError::Net(NetError::MalformedSave { what, also, .. }) = error else {
            panic!("a malformed form")
        };
        assert_eq!(what, "a saved form");
        assert!(matches!(
            also[..],
            [NetError::InFlight { reserved: true, .. }]
        ));
    }
}

#[test]
fn a_net_inside_an_encapsulated_net_is_loaded_with_the_net_around_it() {
    let mut net = church();
    let tower = net.place_named("Tower").expect("declared");
    let mut entry = saved(&net)["marking"]["Tower"][0].clone();
    entry["marking"]["Bells"] = json!(["loud"]);
    let error = net
        .subnet_scope(tower, |tower| tower.load_saved(&entry))
        .expect("free")
        .expect_err("the church is encapsulated");
    let CommandError::Net(NetError::InvalidToken { also, .. }) = &error else {
        panic!("{error:?}")
    };
    assert!(matches!(
        &also[..],
        [NetError::EncapsulatedNet {
            act: "load a saved form into",
            place: None,
            why: EncapsulatedRefusal::Around { .. },
            ..
        }]
    ));
}

#[test]
fn a_marking_is_restored_below_a_minimum_and_never_over_a_capacity() {
    let mut net = belfry(1);
    let mut form = saved(&net);
    form["marking"]["Hush"] = json!([]);
    net.load_saved(&form).expect("below the minimum of 1");
    form["marking"]["Hush"] = json!([1, 2, 3]);
    let (error, _) = refused(&mut net, &form);
    assert!(matches!(
        error,
        CommandError::Net(NetError::PlaceFull { .. })
    ));
}

/// A transition enabled before the load and after it keeps its wait
/// (`rules/time.md` 22, 11).
#[test]
fn a_transition_that_stays_enabled_keeps_its_wait() {
    let mut b = NetBuilder::new();
    let oven = b.place::<u32>("Oven");
    b.serializable(oven);
    b.seed(oven, [1]);
    let start = std::time::SystemTime::UNIX_EPOCH;
    b.clock(petritype::Clock::simulated(start).rate(0.0));
    b.transition(
        "Bake",
        (TakeArc::new(oven).named("loaf"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .timing(Timing::after(Duration::from_secs(10)));
    let mut net = b.build().expect("it builds");
    net.advance_by(Duration::from_secs(6))
        .expect("nothing is due");
    let mut form = saved(&net);
    form["marking"]["Oven"] = json!([2]);
    net.load_saved(&form).expect("it loads");
    net.advance_by(Duration::from_secs(4)).expect("due now");
    assert!(
        net.fire(None).expect("it may").is_some(),
        "10 s from the start"
    );
}
