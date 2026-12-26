//! Saving and duplicating nets as tokens (DESIGN §6.6), all behind
//! the `serde` feature.
//!
//! A marking goes out as JSON by place name and comes back wholesale, with
//! one `Resynced`; a template builds a net by name and stamps it, so that the
//! net can be saved (`Serialize`), restored (`Deserialize`, through a
//! registry in scope) and duplicated; and a snapshot copies a nested place's
//! tokens by duplicating them. The transit example (`examples/transit.rs`) saves
//! its city mid-journey on top of this, loads it and carries on.

#![cfg(feature = "serde")]

use petritype::serde_json::{self, json};
use petritype::{
    CommandError, Counts, Event, JsonCommand, Lent, Marking, Nested, Net, NetBuilder, NetError,
    Param, Params, TakeArc, TemplateError, Templates, TieBreak,
};
use serde::{Deserialize, Serialize};

use crate::support;
use support::Waiting;

// ----- a few nets -------------------------------------------------------------

/// How fast a queue works: a parameter that crosses a wire, `"speed"`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Speed(u64);

/// A note on a queue: a parameter its factory does not read from the save,
/// so the value saved is set over the one built.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Note(String);

/// `Queue`: `Todo -> Work -> Done`, numbers, `speed` from its parameters.
/// Work arrives at `Todo`, its port.
fn queue(params: &Params) -> Result<Net, Box<dyn std::error::Error + Send + Sync>> {
    let speed = params
        .get("speed")
        .and_then(|speed| speed.as_u64())
        .unwrap_or(1);
    let mut b = NetBuilder::new();
    let todo = b.place::<u64>("Todo");
    let done = b.place::<u64>("Done");
    b.serializable(todo);
    b.serializable(done);
    b.port(todo);
    b.param("speed", Speed(speed));
    b.param("note", Note(String::from("as built")));
    // Part of the definition, so a duplicate has it from the factory.
    b.tie_break(TieBreak::LastDeclared);
    b.transition(
        "Work",
        (
            TakeArc::new(todo).named("todo"),
            Param::<Speed>::named("speed"),
        ),
        (done.named("done"),),
        |n: Lent<u64>, speed: Speed| (*n * speed.0,),
    );
    Ok(b.build()?)
}

fn queues() -> Templates {
    let mut templates = Templates::new();
    templates.register("Queue", queue);
    templates
}

/// A token owning one net, with a duplicate.
#[derive(Debug, Serialize, Deserialize)]
struct Bus {
    name: String,
    cabin: Net,
}

impl Nested for Bus {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cabin", &self.cabin)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cabin", &mut self.cabin)]
    }
    fn duplicate(&self) -> Result<Self, NetError> {
        Ok(Bus {
            name: self.name.clone(),
            cabin: self.cabin.duplicate()?,
        })
    }
}

/// A token owning one net, without a duplicate, which an implementor of
/// `Nested` need not give.
#[derive(Debug, Serialize, Deserialize)]
struct Crate {
    cargo: Net,
}

impl Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cargo", &self.cargo)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cargo", &mut self.cargo)]
    }
}

/// A depot of buses, its queues rebuilt from `templates`. Buses arrive at
/// `Yard`, its port.
fn depot(templates: &Templates, buses: Vec<Bus>) -> (Net, petritype::PlaceRef<Bus>) {
    let mut b = NetBuilder::new();
    b.templates(templates);
    let yard = b.place_nested::<Bus>("Yard");
    b.serializable(yard);
    b.port(yard);
    b.seed(yard, buses);
    (b.build().expect("builds"), yard)
}

fn bus(templates: &Templates, name: &str, todo: &[u64]) -> Bus {
    let mut cabin = templates.build("Queue", &Params::new()).expect("a queue");
    let place = cabin.place_ref::<u64>("Todo").expect("Todo");
    cabin.extend(place, todo.iter().copied());
    Bus {
        name: name.to_owned(),
        cabin,
    }
}

// ----- R5a: marking export and import ---------------------------------------

#[test]
fn a_plain_net_round_trips_its_marking_through_json_text() {
    fn build() -> (Net, petritype::PlaceRef<String>, petritype::PlaceRef<u32>) {
        let mut b = NetBuilder::new();
        let names = b.place::<String>("Names");
        let ages = b.place::<u32>("Ages");
        let empty = b.place::<u32>("Empty");
        b.serializable(names);
        b.serializable(ages);
        b.serializable(empty);
        b.port(names);
        b.port(ages);
        (b.build().expect("builds"), names, ages)
    }
    let (mut net, names, ages) = build();
    net.extend(names, ["Ada", "Bram", "Cato"].map(String::from));
    net.extend(ages, [36, 41]);

    let text = serde_json::to_string(&net.export_marking().expect("all serializable")).unwrap();
    assert_eq!(
        text, r#"{"Ages":[36,41],"Empty":[],"Names":["Ada","Bram","Cato"]}"#,
        "by place name, in name order, oldest first"
    );

    let (mut fresh, names, _) = build();
    fresh.record_events(true);
    let marking: Marking = serde_json::from_str(&text).unwrap();
    fresh.import_marking(&marking).expect("imports");
    assert_eq!(
        fresh.export_marking().unwrap(),
        net.export_marking().unwrap()
    );
    assert_eq!(
        fresh.drain_events().collect::<Vec<_>>(),
        [Event::Resynced],
        "one event for the whole import"
    );
    assert_eq!(fresh.state_counter(), 1);
    let ids: Vec<u64> = fresh.tokens(names.id()).map(|(id, _)| id.get()).collect();
    assert_eq!(ids, [0, 1, 2], "fresh ids, minted by the net that imports");
}

#[test]
fn a_marking_has_a_small_api_of_its_own() {
    let mut marking = Marking::new();
    assert!(marking.is_empty());
    assert_eq!(marking.insert("Door", vec![json!("Ada")]), None);
    marking.insert("Seats", vec![]);
    assert_eq!(marking.len(), 2);
    assert_eq!(marking.get("Door"), Some(&[json!("Ada")][..]));
    assert_eq!(marking.get("Roof"), None);
    let places: Vec<&str> = marking.iter().map(|(name, _)| name).collect();
    assert_eq!(places, ["Door", "Seats"]);
    assert_eq!(
        serde_json::to_value(&marking).unwrap(),
        json!({"Door": ["Ada"], "Seats": []})
    );
}

#[test]
fn export_wants_every_place_serializable_and_names_each_that_is_not() {
    let mut b = NetBuilder::new();
    let marked = b.place::<u32>("Marked");
    b.serializable(marked);
    b.place::<u32>("Plain");
    b.place::<u32>("Also Plain");
    let net = b.build().unwrap();
    let error = net.export_marking().expect_err("Plain has no encoder");
    assert!(
        matches!(&error, NetError::NotSerializable { name, also, .. }
            if name == "Plain" && also.len() == 1),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "place \"Plain\" (PlaceId(1)) is not marked serializable; also, place \"Also Plain\" \
         (PlaceId(2)) is not marked serializable"
    );
}

/// A duplicate numbers its firings on from its landed ones
/// (`rules/from-outside.md` 15), and so does each net inside it, at any
/// depth, by its own, whatever the templates' factories fired as they built
/// them: a net a token carries, a subnet, and a subnet of the carried net.
/// The original goes on as it was.
#[test]
fn a_duplicate_numbers_its_firings_on_and_so_does_each_net_inside_it() {
    /// Adds `Ring`, which passes the one bell back.
    fn ringing(b: &mut NetBuilder) {
        let bells = b.place::<u32>("Bells");
        b.serializable(bells);
        b.seed(bells, [1]);
        b.transition(
            "Ring",
            (TakeArc::new(bells).named("bell"),),
            (bells.named("out").passing_on("bell"),),
            |bell: Lent<u32>| (bell.pass_on(),),
        )
        .inline();
    }
    /// The next `Ring` of `net`: its firing's id.
    fn rings(net: &mut Net) -> u64 {
        let ring = net.transition_named("Ring").expect("declared");
        let fired = net.fire(ring).expect("it may fire").expect("named");
        fired.id().get()
    }
    /// `net`, once `Ring` has fired twice.
    fn rung(mut net: Net) -> Net {
        for _ in 0..2 {
            rings(&mut net);
        }
        net
    }
    /// The next `Ring` of `net`, of its subnet, of the net its token
    /// carries, and of that one's subnet.
    fn each(net: &mut Net) -> [u64; 4] {
        let level = net.place_named("Level").expect("a subnet place");
        let sheds = net.place_named("Sheds").expect("a nested place");
        let (shed, _) = net.tokens(sheds).next().expect("a shed");
        let in_level = net.subnet_scope(level, rings).expect("a subnet");
        let [in_shed, in_its_level] = net
            .nested_scope(sheds, shed, |nets| {
                let shed = &mut *nets[0].1;
                let level = shed.place_named("Level").expect("a subnet place");
                let own = rings(shed);
                [own, shed.subnet_scope(level, rings).expect("a subnet")]
            })
            .expect("a nested place");
        [rings(net), in_level, in_shed, in_its_level]
    }
    let mut templates = Templates::new();
    templates.register(
        "Level",
        |_: &Params| -> Result<Net, petritype::BuildError> {
            let mut b = NetBuilder::new();
            ringing(&mut b);
            Ok(rung(b.build()?))
        },
    );
    let levels = templates.clone();
    templates.register(
        "Shed",
        move |_: &Params| -> Result<Net, petritype::BuildError> {
            let mut b = NetBuilder::new();
            ringing(&mut b);
            b.subnet_place(
                "Level",
                levels.build("Level", &Params::new()).expect("it builds"),
            );
            Ok(rung(b.build()?))
        },
    );
    let sheds = templates.clone();
    templates.register(
        "Yard",
        move |_: &Params| -> Result<Net, petritype::BuildError> {
            let mut b = NetBuilder::new();
            ringing(&mut b);
            b.templates(&sheds);
            let place = b.place_nested::<Net>("Sheds");
            b.serializable(place);
            b.seed(
                place,
                [sheds.build("Shed", &Params::new()).expect("it builds")],
            );
            b.subnet_place(
                "Level",
                sheds.build("Level", &Params::new()).expect("it builds"),
            );
            Ok(rung(b.build()?))
        },
    );
    let mut net = templates.build("Yard", &Params::new()).expect("it builds");
    assert_eq!(each(&mut net), [3, 3, 3, 3]);
    let mut copy = net.duplicate().expect("it duplicates");
    assert_eq!(copy.next_firing_id().get(), 4);
    assert_eq!(each(&mut copy), [4, 4, 4, 4]);
    assert_eq!(each(&mut net), [4, 4, 4, 4], "the original goes on");
}

/// What serde keeps as text of a saved net that does not load names each
/// place by its name alone, and a net by none: their ids are of a net that
/// was not made.
#[test]
fn the_text_of_a_saved_net_that_does_not_load_spells_no_id() {
    let mut templates = Templates::new();
    templates.register("Shed", |_: &Params| {
        let mut b = NetBuilder::new();
        b.place::<u32>("Loft");
        b.build()
    });
    let saved = json!({"template": "Shed", "marking": {"Loft": [1]}, "params": {}, "switched_on": {}, "stepping": {}});
    let read = templates.scope(|| serde_json::from_value::<Net>(saved));
    assert_eq!(
        read.unwrap_err().to_string(),
        "template \"Shed\": place \"Loft\" is not marked serializable"
    );
    // A template that gives a place a net with a firing reserved, which the
    // refusal names by its id, no template having built it.
    templates.register("Yard", |_: &Params| {
        let mut b = NetBuilder::new();
        b.transition("Rest", (), (), || ()).waits_for_launch();
        let mut outer = NetBuilder::new();
        let level = outer.subnet_place("Level", b.build()?);
        let mut around = outer.build()?;
        around
            .subnet_scope(level.id(), |rests| rests.fire(None).map(drop))
            .expect("a subnet place")
            .expect("reserved");
        let mut b = NetBuilder::new();
        let sheds = b.place_nested::<Net>("Sheds");
        b.clock(petritype::Clock::simulated(
            std::time::SystemTime::UNIX_EPOCH,
        ));
        b.seed(sheds, [around]);
        b.build()
    });
    let saved =
        json!({"template": "Yard", "marking": {}, "params": {}, "switched_on": {}, "stepping": {}});
    let read = templates.scope(|| serde_json::from_value::<Net>(saved));
    let refused = read.unwrap_err().to_string();
    assert!(refused.contains(" in a net, "), "{refused}");
    assert!(!refused.contains("Id("), "{refused}");
}

#[test]
fn a_missing_place_loads_empty_and_a_rejected_import_changes_nothing() {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    b.serializable(a);
    b.serializable(c);
    b.seed(a, [1]);
    b.seed(c, [2, 3]);
    let mut net = b.build().unwrap();
    net.record_events(true);

    let only_a: Marking = serde_json::from_value(json!({"A": [7, 8]})).unwrap();
    net.import_marking(&only_a).unwrap();
    assert_eq!(net.count(a.id()), 2);
    assert_eq!(net.count(c.id()), 0, "not mentioned: loads empty");
    net.drain_events().for_each(drop);
    let before = net.export_marking().unwrap();
    let counter = net.state_counter();

    for (marking, check) in [
        (
            json!({"A": [1], "B": [2]}),
            (|e: &CommandError| matches!(e, CommandError::Net(NetError::NoSuchPlaceName { name, .. }) if name == "B"))
                as fn(&CommandError) -> bool,
        ),
        (
            json!({"A": [1], "C": ["three"]}),
            |e| matches!(e, CommandError::Net(NetError::InvalidToken { name, .. }) if name == "C"),
        ),
    ] {
        let marking: Marking = serde_json::from_value(marking).unwrap();
        let error = net.import_marking(&marking).expect_err("rejected");
        assert!(check(&error), "{error:?}");
        assert_eq!(net.export_marking().unwrap(), before, "untouched");
        assert_eq!(net.state_counter(), counter);
        assert_eq!(net.drain_events().count(), 0, "silent");
    }

    // A place that is not serializable cannot be filled, mentioned or not.
    let mut b = NetBuilder::new();
    let marked = b.place::<u32>("Marked");
    b.serializable(marked);
    b.place::<u32>("Plain");
    let mut net = b.build().unwrap();
    let error = net
        .import_marking(&Marking::new())
        .expect_err("Plain cannot be filled");
    assert!(
        matches!(&error, CommandError::NotSerializable { name, .. } if name == "Plain"),
        "{error:?}"
    );
}

#[test]
fn resynced_has_a_wire_form_and_no_fields() {
    assert_eq!(
        serde_json::to_value(Event::Resynced).unwrap(),
        json!({"event": "resynced"})
    );
}

// ----- R5b: templates ---------------------------------------------------------

#[test]
fn a_template_builds_and_stamps_a_net() {
    let mut templates = queues();
    templates.register("Broken", |_: &Params| -> Result<Net, String> {
        Err("no parts".into())
    });
    assert_eq!(templates.names().collect::<Vec<_>>(), ["Broken", "Queue"]);
    assert_eq!(
        format!("{templates:?}"),
        r#"Templates { names: ["Broken", "Queue"] }"#
    );

    let net = templates.build("Queue", &Params::new()).expect("builds");
    assert_eq!(net.template(), Some("Queue"));
    assert_eq!(net.param::<Speed>("speed"), Some(&Speed(1)));
    let mut params = Params::new();
    params.insert("speed".into(), json!(3));
    let fast = templates.build("Queue", &params).expect("builds");
    assert_eq!(fast.param::<Speed>("speed"), Some(&Speed(3)));

    assert!(matches!(
        templates.build("Tram", &Params::new()),
        Err(TemplateError::NoSuchTemplate { ref name }) if name == "Tram"
    ));
    let error = templates
        .build("Broken", &Params::new())
        .expect_err("the factory fails");
    assert_eq!(
        error.to_string(),
        "template \"Broken\" failed to build its net: no parts"
    );

    let plain = NetBuilder::new().build().unwrap();
    assert_eq!(plain.template(), None, "a builder does not stamp");
}

#[test]
fn the_builder_takes_templates_one_by_one_or_a_registry_at_a_time() {
    let mut b = NetBuilder::new();
    b.templates(&queues())
        .template("Empty", |_: &Params| NetBuilder::new().build());
    let net = b.build().unwrap();
    assert_eq!(
        net.templates().names().collect::<Vec<_>>(),
        ["Empty", "Queue"]
    );
    assert_eq!(
        NetBuilder::new()
            .build()
            .unwrap()
            .templates()
            .names()
            .count(),
        0
    );
}

// ----- R5: a net as JSON --------------------------------------------------------

#[test]
fn a_stamped_net_saves_as_template_marking_params_built_with_and_switches() {
    let mut net = queues().build("Queue", &Params::new()).unwrap();
    let todo = net.place_ref::<u64>("Todo").unwrap();
    net.extend(todo, [4, 5]);
    net.set_param("speed", Speed(2)).unwrap();
    net.set_param("note", Note("changed".into())).unwrap();
    let work = net.transition_named("Work").unwrap();
    net.switch_off(work).unwrap();

    assert_eq!(
        net.to_json().expect("a stamped net saves"),
        json!({
            "template": "Queue",
            "marking": {"Done": [], "Todo": [4, 5]},
            "params": {"note": "changed", "speed": 2},
            "built_with": {"note": "as built", "speed": 1},
            "switched_on": {"Work": false},
            "stepping": {},
            "counts": {},
        }),
        "every key, counts written when there are none, and every parameter",
    );
}

#[test]
fn a_net_that_could_not_be_restored_does_not_pretend_to_save() {
    let unstamped = NetBuilder::new().build().unwrap();
    let error = serde_json::to_value(&unstamped).expect_err("no template");
    assert_eq!(
        error.to_string(),
        "the net was not built from a template, so it cannot be rebuilt"
    );

    let mut templates = Templates::new();
    templates.register("Unmarked", |_: &Params| {
        let mut b = NetBuilder::new();
        b.place::<u32>("Plain");
        b.build()
    });
    let unmarked = templates.build("Unmarked", &Params::new()).unwrap();
    assert!(
        unmarked
            .to_json()
            .expect_err("Plain")
            .to_string()
            .contains("not marked serializable")
    );
}

#[test]
fn a_saved_net_is_restored_through_the_registry_in_scope() {
    let templates = queues();
    let mut net = templates.build("Queue", &Params::new()).unwrap();
    let todo = net.place_ref::<u64>("Todo").unwrap();
    net.extend(todo, [1, 2]);
    net.set_param("speed", Speed(5)).unwrap();
    net.switch_off(net.transition_named("Work").unwrap())
        .unwrap();
    let saved = net.to_json().unwrap();

    let restored = templates.restore(saved.clone()).expect("restores");
    assert_eq!(restored.template(), Some("Queue"));
    assert_eq!(
        restored.export_marking().unwrap(),
        net.export_marking().unwrap()
    );
    assert_eq!(
        restored.param::<Speed>("speed"),
        Some(&Speed(5)),
        "the factory was given 1, and 5 was set"
    );
    assert!(!restored.is_switched_on(restored.transition_named("Work").unwrap()));
    assert_ne!(restored.id(), net.id());
    assert_eq!(restored.state_counter(), 0, "restoring is setup");
    assert_eq!(restored.counts().landed, 0);
    // Asked as soon as it exists, its record holds what happens from then
    // on, and nothing of the restore.
    let mut restored = restored;
    restored.record_events(true);
    let todo_there = restored.place_ref::<u64>("Todo").unwrap();
    let put = restored.put(todo_there, 3);
    assert_eq!(
        restored.drain_events().collect::<Vec<_>>(),
        [Event::Added {
            place: todo_there.id(),
            token: put,
            firing: None,
        }]
    );

    // `scope` is what `restore` is: the same through `from_value` by hand.
    let by_hand: Net = templates
        .scope(|| serde_json::from_value(saved.clone()))
        .expect("restores");
    assert_eq!(by_hand.to_json().unwrap(), saved);
}

#[test]
fn restoring_says_what_is_wrong() {
    let templates = queues();
    let saved = templates
        .build("Queue", &Params::new())
        .unwrap()
        .to_json()
        .unwrap();

    let outside = serde_json::from_value::<Net>(saved.clone()).expect_err("no scope");
    assert!(
        outside
            .to_string()
            .starts_with("no template registry in scope: deserialise inside Templates::scope"),
        "{outside}"
    );

    let mut bad = saved.clone();
    bad["template"] = json!("Tram");
    let error = templates.restore(bad).expect_err("unknown template");
    assert!(
        error
            .to_string()
            .starts_with(r#"no template named "Tram" in scope (registered: ["Queue"])"#),
        "{error}"
    );

    for (field, value, says) in [
        (
            "params",
            json!({"sped": 3}),
            r#"the net declares no parameter "sped""#,
        ),
        ("params", json!({"speed": "fast"}), r#"parameter "speed""#),
        (
            "switched_on",
            json!({"Wrok": true}),
            r#"no transition named "Wrok""#,
        ),
        ("marking", json!({"Roof": []}), r#"no place named "Roof""#),
        ("marking", json!({"Todo": ["one"]}), r#"place "Todo""#),
        (
            "swiched_on",
            json!({"Work": false}),
            r#"a saved net has no key "swiched_on""#,
        ),
    ] {
        // Beside what the whole form gives there.
        let mut bad = saved.clone();
        for (name, value) in value.as_object().expect("an object") {
            bad[field][name] = value.clone();
        }
        let error = templates.restore(bad).expect_err(says).to_string();
        assert!(
            error.starts_with("template \"Queue\": ") && error.contains(says),
            "{error}"
        );
    }
}

/// `Counter`: `Todo -> Work -> Done`, and `Bad -> Fail -> Done`, whose
/// transition function refuses each token. Work arrives at `Todo` and
/// `Bad`, its ports.
fn counter() -> Templates {
    #[derive(Debug)]
    struct Refused;
    impl std::fmt::Display for Refused {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("refused")
        }
    }
    impl std::error::Error for Refused {}

    let mut templates = Templates::new();
    templates.register("Counter", |_: &Params| {
        let mut b = NetBuilder::new();
        let todo = b.place::<u64>("Todo");
        let bad = b.place::<u64>("Bad");
        let done = b.place::<u64>("Done");
        for place in [todo, bad, done] {
            b.serializable(place);
        }
        b.port(todo);
        b.port(bad);
        b.transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done").passing_on("todo"),),
            |n: Lent<u64>| (n.pass_on(),),
        );
        b.transition(
            "Fail",
            (TakeArc::new(bad).named("bad"),),
            (done.named("done"),),
            |_: Lent<u64>| -> Result<(u64,), Refused> { Err(Refused) },
        );
        b.transition(
            "Idle",
            (TakeArc::new(done).named("done"),),
            (done.named("done").passing_on("done"),),
            |n: Lent<u64>| (n.pass_on(),),
        );
        b.build()
    });
    templates
}

#[test]
fn a_save_keeps_landed_and_failed_and_a_restored_or_duplicated_net_has_launched_their_sum() {
    let templates = counter();
    let mut net = templates.build("Counter", &Params::new()).unwrap();
    let todo = net.place_ref::<u64>("Todo").unwrap();
    let bad = net.place_ref::<u64>("Bad").unwrap();
    let (work, fail, idle) = (
        net.transition_named("Work").unwrap(),
        net.transition_named("Fail").unwrap(),
        net.transition_named("Idle").unwrap(),
    );
    net.switch_off(idle).unwrap();
    net.extend(todo, [1, 2, 3]);
    net.put(bad, 9);
    net.fire_and_wait(work).unwrap();
    net.fire_and_wait(work).unwrap();
    assert!(net.fire_and_wait(fail).is_err(), "the function refuses");
    // In flight when saved: a save holds only landed work. Nothing lands
    // until a call on the net.
    let flying = net.fire(work).unwrap().expect("named");
    assert_eq!(net.transition_counts(work).unended(), 1);

    let saved = net.to_json().expect("saves");
    assert_eq!(
        saved["counts"],
        json!({"Work": {"landed": 2, "failed": 0}, "Fail": {"landed": 0, "failed": 1}}),
        "landed and failed, and only of transitions with either above zero"
    );
    let restored = templates.restore(saved.clone()).expect("restores");
    let duplicate = net.duplicate().expect("duplicates");
    for copy in [&restored, &duplicate] {
        assert_eq!(
            copy.transition_counts(work),
            Counts {
                reserved: 2,
                launched: 2,
                landed: 2,
                failed: 0
            }
        );
        assert_eq!(
            copy.transition_counts(fail),
            Counts {
                reserved: 1,
                launched: 1,
                landed: 0,
                failed: 1
            }
        );
        assert_eq!(copy.transition_counts(idle), Counts::default());
        assert_eq!(copy.counts().unended(), 0, "nothing in flight");
    }
    assert!(net.wait(&[flying]).unwrap()[0].landed());

    // A save without counts loads every count at zero.
    let mut without = saved.clone();
    without.as_object_mut().unwrap().remove("counts");
    let fresh = templates.restore(without).expect("restores");
    assert_eq!(fresh.counts(), Counts::default());

    // A name no transition has, and every malformed entry, are refused.
    let shape = r#"an object of transition name to {"landed": n, "failed": n}"#;
    for (counts, says) in [
        (
            json!({"Wrok": {"landed": 1, "failed": 0}}),
            r#"no transition named "Wrok""#,
        ),
        (json!({"Work": {"landed": 1}}), shape),
        (json!({"Work": {"landed": -1, "failed": 0}}), shape),
        (json!({"Work": {"landed": "1", "failed": 0}}), shape),
        (
            json!({"Work": {"landed": 1, "failed": 0, "launched": 1}}),
            shape,
        ),
        (json!({"Work": 3}), shape),
        (json!([]), shape),
    ] {
        let mut bad = saved.clone();
        bad["counts"] = counts.clone();
        let error = templates.restore(bad).expect_err(says).to_string();
        assert!(error.contains(says), "{counts}: {error}");
    }
}

#[test]
fn a_nested_place_saves_and_loads_its_tokens_inner_nets() {
    let templates = queues();
    let (net, yard) = depot(&templates, vec![bus(&templates, "Bus 1", &[1, 2])]);
    let marking = net.export_marking().expect("the bus saves");
    assert_eq!(
        serde_json::to_value(&marking).unwrap(),
        json!({"Yard": [{
            "name": "Bus 1",
            "cabin": {"template": "Queue", "marking": {"Done": [], "Todo": [1, 2]},
                      "params": {"note": "as built", "speed": 1}, "switched_on": {"Work": true}, "stepping": {},
                      "counts": {}},
        }]}),
    );

    let (mut fresh, _) = depot(&templates, Vec::new());
    fresh.record_events(true);
    fresh
        .import_marking(&marking)
        .expect("the depot rebuilds the cabin");
    let (token, _) = fresh.tokens(yard.id()).next().expect("the bus");
    let cabin = fresh.nested(yard.id(), token).unwrap()[0].1;
    assert_eq!(cabin.template(), Some("Queue"));
    assert_eq!(
        cabin.export_marking().unwrap(),
        net.nested(yard.id(), net.tokens(yard.id()).next().unwrap().0)
            .unwrap()[0]
            .1
            .export_marking()
            .unwrap()
    );

    // What the cabin did while it was being rebuilt is setup: running it now
    // lifts only the firing, and nothing stale.
    fresh.drain_events().for_each(drop);
    fresh
        .fire_choice_and_wait()
        .expect("works")
        .expect("the cabin has work");
    let events: Vec<Event> = fresh.drain_events().collect();
    assert_eq!(events.len(), 2, "{events:?}");
    assert!(
        matches!(&events[0], Event::Nested { event, .. } if matches!(**event, Event::Launched { .. }))
    );
    assert!(
        matches!(&events[1], Event::Nested { event, .. } if matches!(**event, Event::Landed { .. }))
    );
}

#[test]
fn a_json_command_rebuilds_a_nested_token_from_the_nets_templates() {
    let templates = queues();
    let (mut net, yard) = depot(&templates, Vec::new());
    net.record_events(true);
    net.apply_json(JsonCommand::Extend {
        place: "Yard".into(),
        tokens: vec![json!({
            "name": "Bus 2",
            "cabin": {"template": "Queue", "marking": {"Todo": [9]},
                      "params": {"speed": 2, "note": "as built"}, "switched_on": {"Work": true},
                      "stepping": {}},
        })],
    })
    .expect("injects");
    let (token, bus) = net.tokens(yard.id()).next().expect("the bus");
    let bus = bus.downcast_ref::<Bus>().unwrap();
    assert_eq!(bus.cabin.param::<Speed>("speed"), Some(&Speed(2)));
    assert_eq!(net.count(yard.id()), 1);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Added {
            place: yard.id(),
            token,
            firing: None,
        }],
        "the inner net's own setup is not lifted"
    );

    // A net with no templates of its own cannot rebuild one.
    let (mut bare, _) = depot(&Templates::new(), Vec::new());
    let error = bare
        .apply_json(JsonCommand::Extend {
            place: "Yard".into(),
            tokens: vec![json!({"name": "Bus 3",
                "cabin": {"template": "Queue", "marking": {}}})],
        })
        .expect_err("no Queue template here");
    assert!(
        matches!(&error, CommandError::Net(NetError::InvalidToken { .. }))
            && error.to_string().contains("no template named \"Queue\""),
        "{error}"
    );
}

/// Depth two: a cabin whose seats hold passengers carrying luggage, a net
/// each.
mod depth_two {
    use super::*;

    #[derive(Debug, Serialize, Deserialize)]
    pub(super) struct Passenger {
        pub(super) name: String,
        pub(super) luggage: Net,
    }

    impl Nested for Passenger {
        fn nets(&self) -> Vec<(&str, &Net)> {
            vec![("luggage", &self.luggage)]
        }
        fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
            vec![("luggage", &mut self.luggage)]
        }
        fn duplicate(&self) -> Result<Self, NetError> {
            Ok(Passenger {
                name: self.name.clone(),
                luggage: self.luggage.duplicate()?,
            })
        }
    }

    pub(super) fn luggage(_: &Params) -> Result<Net, petritype::BuildError> {
        let mut b = NetBuilder::new();
        let items = b.place::<String>("Items");
        b.serializable(items);
        b.port(items);
        b.build()
    }

    /// A cabin with a nested place of passengers. With `own`, it carries the
    /// `Luggage` template itself; without, it finds it in an outer scope.
    pub(super) fn cabin(own: bool) -> impl Fn(&Params) -> Result<Net, petritype::BuildError> {
        move |_: &Params| {
            let mut b = NetBuilder::new();
            if own {
                b.template("Luggage", luggage);
            }
            let seats = b.place_nested::<Passenger>("Seats");
            b.serializable(seats);
            b.port(seats);
            b.build()
        }
    }

    pub(super) fn registry(own: bool) -> Templates {
        let mut templates = Templates::new();
        templates
            .register("Cabin", cabin(own))
            .register("Luggage", luggage);
        templates
    }
}

#[test]
fn two_levels_down_restores_through_nested_scopes() {
    use depth_two::{Passenger, registry};

    for own in [true, false] {
        let templates = registry(own);
        let mut luggage = templates.build("Luggage", &Params::new()).unwrap();
        let items = luggage.place_ref::<String>("Items").unwrap();
        luggage.put(items, "umbrella".into());
        let mut cabin = templates.build("Cabin", &Params::new()).unwrap();
        let seats = cabin.place_ref::<Passenger>("Seats").unwrap();
        cabin.put(
            seats,
            Passenger {
                name: "Ada".into(),
                luggage,
            },
        );
        let (net, yard) = depot(
            &templates,
            vec![Bus {
                name: "Bus 1".into(),
                cabin,
            }],
        );

        let text = serde_json::to_string(&net.export_marking().unwrap()).unwrap();
        assert!(text.contains("umbrella"), "{text}");
        let (mut fresh, _) = depot(&templates, Vec::new());
        fresh
            .import_marking(&serde_json::from_str(&text).unwrap())
            .unwrap_or_else(|error| panic!("own = {own}: {error}"));
        assert_eq!(
            serde_json::to_string(&fresh.export_marking().unwrap()).unwrap(),
            text,
            "own = {own}"
        );

        // And a snapshot duplicates all the way down.
        let snapshot = net.snapshot().expect("duplicates two levels down");
        let (token, _) = net.tokens(yard.id()).next().unwrap();
        let copy = snapshot.nested(yard.id(), token).unwrap()[0].1;
        let live = net.nested(yard.id(), token).unwrap()[0].1;
        assert_eq!(
            copy.export_marking().unwrap(),
            live.export_marking().unwrap()
        );
    }
}

// ----- R6: duplicate and snapshots ------------------------------------------------------

#[test]
fn a_duplicate_is_a_new_net_with_the_same_state() {
    let mut net = queues().build("Queue", &Params::new()).unwrap();
    let todo = net.place_ref::<u64>("Todo").unwrap();
    net.extend(todo, [1, 2, 3]);
    net.step_one().unwrap();
    net.set_param("speed", Speed(4)).unwrap();
    net.set_param("note", Note("kept".into())).unwrap();
    let work = net.transition_named("Work").unwrap();
    net.switch_off(work).unwrap();

    let mut duplicate = net.duplicate().expect("a stamped net duplicates");
    assert_ne!(duplicate.id(), net.id());
    assert_eq!(duplicate.template(), Some("Queue"));
    assert_eq!(
        duplicate.export_marking().unwrap(),
        net.export_marking().unwrap()
    );
    assert_eq!(duplicate.param::<Speed>("speed"), Some(&Speed(4)));
    assert_eq!(
        duplicate.param::<Note>("note"),
        Some(&Note("kept".into())),
        "every parameter"
    );
    let work_copy = duplicate.transition_named("Work").unwrap();
    assert!(
        matches!(
            duplicate.switch_on(work),
            Err(NetError::UnknownTransition { .. })
        ),
        "the original's handle is of another net, as its place handles are"
    );
    assert!(!duplicate.is_switched_on(work_copy));
    assert_eq!(duplicate.label_limit(), net.label_limit());
    assert_eq!(
        duplicate.tie_break(),
        TieBreak::LastDeclared,
        "the definition's tie-break"
    );
    assert_eq!(duplicate.state_counter(), 0);
    assert_eq!(
        duplicate.counts(),
        Counts {
            reserved: 1,
            launched: 1,
            landed: 1,
            failed: 0
        },
        "a duplicate keeps what landed and failed, its launched their sum"
    );

    // Switched on again, the duplicate fires. Asked as soon as it exists,
    // its record holds that, and nothing of the duplication.
    duplicate.record_events(true);
    duplicate.switch_on(work_copy).unwrap();
    assert!(duplicate.step_one().unwrap().is_some());
    let told: Vec<Event> = duplicate.drain_events().collect();
    assert!(
        matches!(
            told[..],
            [
                Event::Switched {
                    switched_on: true,
                    ..
                },
                Event::Launched { .. },
                Event::Landed { .. }
            ]
        ),
        "{told:?}"
    );
    assert_eq!(net.count(todo.id()), 2, "the original is untouched");
}

/// A duplicate needs a template. A firing in flight is copied as not yet
/// launched: the token it took is written where it was, in the copy and in
/// a save, and the original goes on to land it.
#[test]
fn a_duplicate_needs_a_template_and_copies_a_firing_in_flight_as_not_launched() {
    let plain = NetBuilder::new().build().unwrap();
    assert!(matches!(plain.duplicate(), Err(NetError::NoTemplate)));

    let mut net = queues().build("Queue", &Params::new()).unwrap();
    let todo = net.place_ref::<u64>("Todo").unwrap();
    net.put(todo, 1);
    let before = net.export_marking().unwrap();
    let work = net.transition_named("Work").unwrap();
    let firing = net.fire(work).unwrap().expect("named");
    assert_eq!(net.count(todo.id()), 0, "taken");
    let duplicate = net
        .duplicate()
        .expect("a firing in flight is copied as not launched");
    assert_eq!(duplicate.export_marking().unwrap(), before);
    assert!(duplicate.in_flight().is_empty());
    let saved = net.to_json().expect("and saved the same way");
    assert_eq!(
        saved["marking"],
        petritype::serde_json::to_value(&before).unwrap()
    );
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    assert_eq!(net.count(todo.id()), 0, "the original landed it");
}

#[test]
fn a_snapshot_duplicates_a_nested_place_and_reads_it_back() {
    let templates = queues();
    let (mut net, yard) = depot(
        &templates,
        vec![
            bus(&templates, "Bus 1", &[1]),
            bus(&templates, "Bus 2", &[2, 3]),
        ],
    );
    let snapshot = net.snapshot().expect("Bus duplicates");
    for (token, _) in net.tokens(yard.id()) {
        let live = net.nested(yard.id(), token).unwrap()[0].1;
        let copy = snapshot.nested(yard.id(), token).expect("same token id")[0].1;
        assert_eq!(
            copy.export_marking().unwrap(),
            live.export_marking().unwrap()
        );
        assert_ne!(copy.id(), live.id());
    }
    assert_eq!(
        snapshot
            .token::<Bus>(yard.id(), net.tokens(yard.id()).next().unwrap().0)
            .map(|bus| bus.name.as_str()),
        Some("Bus 1"),
    );
    // The snapshot is a moment: the live cabins move on without it.
    petritype::drivers::run(&mut net, Default::default(), Default::default()).unwrap();
    let (token, _) = net.tokens(yard.id()).next().unwrap();
    let copy = snapshot.nested(yard.id(), token).unwrap()[0].1;
    assert_eq!(copy.count(copy.place_named("Todo").unwrap()), 1);
    assert_eq!(
        snapshot.clone().nested(yard.id(), token).unwrap()[0].1.id(),
        copy.id(),
        "shared by a clone"
    );
}

#[test]
fn a_snapshot_names_the_place_and_the_token_it_could_not_duplicate() {
    let templates = queues();
    let mut b = NetBuilder::new();
    let ok = b.place_nested::<Bus>("Buses");
    let crates = b.place_nested::<Crate>("Crates");
    b.seed(ok, [bus(&templates, "Bus 1", &[])]);
    b.seed(
        crates,
        [Crate {
            cargo: templates.build("Queue", &Params::new()).unwrap(),
        }],
    );
    let net = b.build().unwrap();
    let (token, _) = net.tokens(crates.id()).next().unwrap();

    let error = net
        .snapshot()
        .expect_err("Crate keeps the default duplicate");
    let NetError::CannotDuplicate {
        place,
        name,
        token: which,
        source,
    } = &error
    else {
        panic!("{error:?}");
    };
    assert_eq!(
        (*place, name.as_str(), *which),
        (crates.id(), "Crates", token)
    );
    assert!(
        matches!(**source, NetError::NotDuplicable { type_name } if type_name.ends_with("Crate"))
    );
    assert_eq!(
        error.to_string(),
        format!(
            "place \"Crates\" ({:?}): token {token:?} cannot be duplicated: {} does not implement \
             Nested::duplicate, so it cannot be copied",
            crates.id(),
            std::any::type_name::<Crate>(),
        )
    );

    // A token whose inner net no template built cannot be duplicated either.
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Bus>("Yard");
    b.seed(
        yard,
        [Bus {
            name: "Bus 9".into(),
            cabin: NetBuilder::new().build().unwrap(),
        }],
    );
    let net = b.build().unwrap();
    assert!(matches!(
        net.snapshot(),
        Err(NetError::CannotDuplicate { source, .. }) if matches!(*source, NetError::NoTemplate)
    ));
}

/// A nested place records no cloner, and its arcs need none: a take moves
/// its token, and a read lends it where it lies.
#[test]
fn a_take_or_a_read_of_a_nested_place_builds() {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Bus>("Yard");
    b.transition(
        "Scrap",
        (TakeArc::new(yard).named("yard"),),
        (),
        |_bus: Lent<Bus>| {},
    );
    b.build()
        .expect("a take of a place of nets builds: the engine keeps the token, so needs no clone");

    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Bus>("Yard");
    let names = b.place::<String>("Names");
    b.transition(
        "Look",
        (petritype::ReadArc::new(yard).named("yard"),),
        (names.named("names"),),
        |bus: &Bus| (bus.name.clone(),),
    );
    b.build()
        .expect("a read of a place of nets builds: it lends the token where it lies");
}

#[test]
fn a_net_is_its_own_duplicate_as_a_nested_token() {
    let templates = queues();
    let mut b = NetBuilder::new();
    let shelf = b.place_nested::<Net>("Shelf");
    b.seed(shelf, [templates.build("Queue", &Params::new()).unwrap()]);
    let net = b.build().unwrap();
    let snapshot = net.snapshot().expect("Net::duplicate");
    let (token, _) = net.tokens(shelf.id()).next().unwrap();
    assert_eq!(snapshot.nested(shelf.id(), token).unwrap()[0].0, "");
}
